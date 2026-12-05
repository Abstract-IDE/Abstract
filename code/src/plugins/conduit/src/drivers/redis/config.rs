//! What a connection URL asks for: which servers (one, a cluster's seeds,
//! Sentinels), TLS, credentials, the database, timeouts.

use std::{path::PathBuf, time::Duration};

use crate::core::{ConnUrl, Error, Result};
use redis::{
    ClientTlsConfig, ConnectionAddr, ConnectionInfo, IntoConnectionInfo, ProtocolVersion, RedisConnectionInfo,
    TlsCertificates, TlsMode,
};

/// The port of a Redis server when the URL has none.
pub const REDIS_PORT: u16 = 6379;
/// The port of a Sentinel when the URL has none.
pub const SENTINEL_PORT: u16 = 26379;
/// How long connecting may take when the URL has no `timeout`.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Which servers to talk to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Topology {
    /// One server over TCP (switched to [`Topology::Cluster`] at connect
    /// time when it turns out to be a cluster node, unless `cluster=false`).
    Standalone { host: String, port: u16 },
    /// One server over a Unix socket.
    Unix(PathBuf),
    /// A Redis Cluster, from one or more seed nodes.
    Cluster(Vec<(String, u16)>),
    /// The master (or a replica, with `readonly`) that Sentinels name
    /// `service`.
    Sentinel { sentinels: Vec<(String, u16)>, service: String },
}

/// TLS settings (`rediss://` and friends).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tls {
    /// Skip certificate verification (`insecure`, `tls_insecure`).
    pub insecure: bool,
    /// A PEM file of CA certificates to trust instead of the system's.
    pub ca: Option<PathBuf>,
    /// A PEM client certificate and key, for mutual TLS.
    pub client: Option<(PathBuf, PathBuf)>,
}

/// A parsed connection URL.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    pub topology: Topology,
    pub tls: Option<Tls>,
    pub user: Option<String>,
    pub password: Option<String>,
    /// The database first selected (`/n` or `?db=n`).
    pub db: i64,
    /// How long connecting may take.
    pub timeout: Duration,
    /// Cluster: read from replicas. Sentinel: connect to a replica.
    pub readonly: bool,
    /// Speak RESP3 (`protocol=resp3`).
    pub resp3: bool,
    /// Switch a plain URL to cluster mode when the server is a cluster node.
    pub detect_cluster: bool,
    /// What separates the levels of the sidebar's key tree.
    pub delimiter: String,
    /// Credentials for the Sentinels themselves (`sentinel_user`,
    /// `sentinel_password`).
    pub sentinel_user: Option<String>,
    pub sentinel_password: Option<String>,
}

impl std::fmt::Debug for Config {
    /// Without passwords.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("topology", &self.topology)
            .field("tls", &self.tls)
            .field("user", &self.user)
            .field("db", &self.db)
            .field("timeout", &self.timeout)
            .field("readonly", &self.readonly)
            .field("resp3", &self.resp3)
            .finish_non_exhaustive()
    }
}

impl Config {
    /// Read `url` (its scheme is one of the driver's).
    pub fn from_url(url: &ConnUrl) -> Result<Self> {
        let base = url.base_scheme();
        let tls_scheme = match base {
            "redis" | "valkey" => false,
            "rediss" | "valkeys" => true,
            other => return Err(Error::url(format!("unknown scheme {other:?}"))),
        };
        let tls_param = url.param_bool("tls")?.or(url.param_bool("ssl")?).unwrap_or(false);
        let insecure = url.param_bool("insecure")?.or(url.param_bool("tls_insecure")?).unwrap_or(false)
            || url.fragment.as_deref() == Some("insecure");
        let tls = (tls_scheme || tls_param).then(|| -> Result<Tls> {
            let client = match (url.param("tls_cert"), url.param("tls_key")) {
                (Some(cert), Some(key)) => Some((PathBuf::from(cert), PathBuf::from(key))),
                (None, None) => None,
                _ => return Err(Error::url("tls_cert and tls_key go together")),
            };
            Ok(Tls { insecure, ca: url.param("tls_ca").map(PathBuf::from), client })
        });
        let tls = tls.transpose()?;

        let hosts = |default: u16| -> Vec<(String, u16)> {
            url.hosts.iter().map(|h| (h.name.clone(), h.port.unwrap_or(default))).collect()
        };
        let segments: Vec<&str> = url.path.split('/').filter(|s| !s.is_empty()).collect();
        let db_param = url.param_parse::<i64>("db")?;
        let parse_db = |s: Option<&str>| -> Result<i64> {
            match s {
                None => Ok(0),
                Some(s) => s.parse::<i64>().map_err(|_| Error::url(format!("database {s:?} is not a number"))),
            }
        };

        let (topology, db) = match url.variant() {
            None => {
                let mut hosts = hosts(REDIS_PORT);
                if hosts.len() > 1 {
                    return Err(Error::url("several hosts: use redis+cluster:// (or redis+sentinel://)"));
                }
                let (host, port) = hosts.pop().unwrap_or_else(|| ("127.0.0.1".to_owned(), REDIS_PORT));
                let db = match db_param {
                    Some(db) => db,
                    None => parse_db(segments.first().copied())?,
                };
                (Topology::Standalone { host, port }, db)
            },
            Some("unix" | "socket") => {
                if url.path.is_empty() {
                    return Err(Error::url("no socket path (redis+unix:///path/to/redis.sock)"));
                }
                (Topology::Unix(PathBuf::from(&url.path)), db_param.unwrap_or(0))
            },
            Some("cluster") => {
                let hosts = hosts(REDIS_PORT);
                if hosts.is_empty() {
                    return Err(Error::url("no cluster nodes (redis+cluster://h1:7000,h2:7001)"));
                }
                let db = match db_param {
                    Some(db) => db,
                    None => parse_db(segments.first().copied())?,
                };
                (Topology::Cluster(hosts), db)
            },
            Some("sentinel") => {
                let sentinels = hosts(SENTINEL_PORT);
                if sentinels.is_empty() {
                    return Err(Error::url("no sentinels (redis+sentinel://s1:26379,s2:26379/mymaster)"));
                }
                // `/service/db`, or `?service=…` with `/db` or `?db=`.
                let (service, db) = match url.param("service").or(url.param("master")) {
                    Some(service) => (service.to_owned(), segments.first().copied()),
                    None => match segments.first() {
                        Some(s) => ((*s).to_owned(), segments.get(1).copied()),
                        None => {
                            return Err(Error::url(
                                "no master name (redis+sentinel://s1:26379/mymaster, or ?service=mymaster)",
                            ));
                        },
                    },
                };
                let db = match db_param {
                    Some(db) => db,
                    None => parse_db(db)?,
                };
                (Topology::Sentinel { sentinels, service }, db)
            },
            Some(other) => return Err(Error::url(format!("unknown variant +{other}"))),
        };
        if db < 0 {
            return Err(Error::url("the database can't be negative"));
        }

        let protocol = match url.param("protocol").map(str::to_ascii_lowercase).as_deref() {
            None | Some("resp2" | "2") => false,
            Some("resp3" | "3") => true,
            Some(other) => return Err(Error::url(format!("protocol={other}: expected resp2 or resp3"))),
        };
        let password = url.password.clone().filter(|p| !p.is_empty());
        Ok(Self {
            topology,
            tls,
            // A user without a password has nothing to AUTH with.
            user: url.user.clone().filter(|_| password.is_some()),
            password,
            db,
            timeout: match url.param("timeout") {
                Some(t) => parse_duration(t)?,
                None => DEFAULT_TIMEOUT,
            },
            readonly: url.param_bool("readonly")?.unwrap_or(false),
            resp3: protocol,
            detect_cluster: url.param_bool("cluster")?.unwrap_or(true),
            delimiter: url.param("delimiter").filter(|d| !d.is_empty()).unwrap_or(":").to_owned(),
            sentinel_user: url.param("sentinel_user").map(str::to_owned),
            sentinel_password: url.param("sentinel_password").map(str::to_owned),
        })
    }

    /// Whether connections use TLS.
    pub fn is_tls(&self) -> bool {
        self.tls.is_some()
    }

    /// The TLS mode for clients that take one (cluster, Sentinel).
    pub fn tls_mode(&self) -> Option<TlsMode> {
        self.tls.as_ref().map(|t| if t.insecure { TlsMode::Insecure } else { TlsMode::Secure })
    }

    /// The address of `host:port`, with this URL's TLS settings.
    pub fn addr(&self, host: &str, port: u16) -> ConnectionAddr {
        match &self.tls {
            Some(tls) => {
                ConnectionAddr::TcpTls { host: host.to_owned(), port, insecure: tls.insecure, tls_params: None }
            },
            None => ConnectionAddr::Tcp(host.to_owned(), port),
        }
    }

    /// The handshake settings: credentials, database, protocol.
    pub fn redis_info(&self, db: i64) -> RedisConnectionInfo {
        let mut info = RedisConnectionInfo::default().set_db(db);
        if let Some(password) = &self.password {
            info = info.set_password(password);
            if let Some(user) = &self.user {
                info = info.set_username(user);
            }
        }
        if self.resp3 {
            info = info.set_protocol(ProtocolVersion::RESP3);
        }
        info
    }

    /// Everything to connect to `addr` and select `db`.
    pub fn connection_info(&self, addr: ConnectionAddr, db: i64) -> Result<ConnectionInfo> {
        Ok(addr.into_connection_info().map_err(Error::url)?.set_redis_settings(self.redis_info(db)))
    }

    /// The CA and client certificates the URL names, read from their files.
    pub fn certificates(&self) -> Result<Option<TlsCertificates>> {
        let Some(tls) = &self.tls else { return Ok(None) };
        if tls.ca.is_none() && tls.client.is_none() {
            return Ok(None);
        }
        let read = |p: &PathBuf| std::fs::read(p).map_err(|e| Error::url(format!("{}: {e}", p.display())));
        let root_cert = tls.ca.as_ref().map(read).transpose()?;
        let client_tls = match &tls.client {
            Some((cert, key)) => Some(ClientTlsConfig { client_cert: read(cert)?, client_key: read(key)? }),
            None => None,
        };
        Ok(Some(TlsCertificates { client_tls, root_cert }))
    }
}

/// `5` (seconds), `2.5s`, `500ms`, `1m`.
fn parse_duration(s: &str) -> Result<Duration> {
    let bad = || Error::url(format!("timeout={s}: expected seconds, or a number with ms, s or m"));
    let s = s.trim();
    let (num, scale) = if let Some(n) = s.strip_suffix("ms") {
        (n, 0.001)
    } else if let Some(n) = s.strip_suffix('s') {
        (n, 1.0)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60.0)
    } else {
        (s, 1.0)
    };
    let n: f64 = num.trim().parse().map_err(|_| bad())?;
    if !n.is_finite() || n <= 0.0 {
        return Err(bad());
    }
    Ok(Duration::from_secs_f64(n * scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(url: &str) -> Result<Config> {
        Config::from_url(&ConnUrl::parse(url).unwrap())
    }

    #[test]
    fn standalone() {
        let c = config("redis://alice:s3cret@cache.local:6380/2?timeout=500ms").unwrap();
        assert_eq!(c.topology, Topology::Standalone { host: "cache.local".into(), port: 6380 });
        assert_eq!((c.user.as_deref(), c.password.as_deref(), c.db), (Some("alice"), Some("s3cret"), 2));
        assert_eq!(c.timeout, Duration::from_millis(500));
        assert!(!c.is_tls() && c.detect_cluster && !c.resp3);
        assert_eq!(c.delimiter, ":");
        let info = c.redis_info(c.db);
        assert_eq!((info.db(), info.username(), info.password()), (2, Some("alice"), Some("s3cret")));

        let c = config("redis://").unwrap();
        assert_eq!(c.topology, Topology::Standalone { host: "127.0.0.1".into(), port: REDIS_PORT });
        assert_eq!(c.db, 0);
        assert_eq!(config("valkey://h?db=3&protocol=resp3&cluster=false").unwrap().db, 3);
        assert!(config("valkey://h?protocol=3").unwrap().resp3);
        assert!(!config("redis://h?cluster=no").unwrap().detect_cluster);
        // A user alone has no password to AUTH with.
        assert_eq!(config("redis://bob@h").unwrap().user, None);
    }

    #[test]
    fn tls() {
        let c = config("rediss://h").unwrap();
        assert_eq!(c.tls, Some(Tls::default()));
        assert!(matches!(c.addr("h", 1), ConnectionAddr::TcpTls { insecure: false, .. }));
        assert_eq!(c.tls_mode(), Some(TlsMode::Secure));
        let c = config("redis://h?tls=true&insecure").unwrap();
        assert!(c.tls.as_ref().is_some_and(|t| t.insecure));
        assert!(matches!(c.addr("h", 1), ConnectionAddr::TcpTls { insecure: true, .. }));
        assert_eq!(c.tls_mode(), Some(TlsMode::Insecure));
        assert!(config("rediss://h#insecure").unwrap().tls.unwrap().insecure);
        let c = config("valkeys://h?tls_ca=/ca.pem&tls_cert=/c.pem&tls_key=/k.pem").unwrap();
        let tls = c.tls.unwrap();
        assert_eq!(tls.ca, Some(PathBuf::from("/ca.pem")));
        assert_eq!(tls.client, Some((PathBuf::from("/c.pem"), PathBuf::from("/k.pem"))));
        assert!(config("rediss://h?tls_cert=/c.pem").is_err());
        assert!(matches!(config("redis://h").unwrap().addr("h", 1), ConnectionAddr::Tcp(..)));
    }

    #[test]
    fn cluster() {
        let c = config("redis+cluster://:pw@h1:7000,h2:7001,h3?readonly").unwrap();
        assert_eq!(
            c.topology,
            Topology::Cluster(vec![("h1".into(), 7000), ("h2".into(), 7001), ("h3".into(), REDIS_PORT)])
        );
        assert!(c.readonly);
        assert_eq!(c.password.as_deref(), Some("pw"));
        assert!(config("rediss+cluster://h1").unwrap().is_tls());
        assert!(config("redis+cluster:///0").is_err());
        assert!(config("redis://h1,h2").is_err());
    }

    #[test]
    fn sentinel() {
        let c = config("redis+sentinel://:pw@s1,s2:26380/mymaster/3").unwrap();
        assert_eq!(
            c.topology,
            Topology::Sentinel {
                sentinels: vec![("s1".into(), SENTINEL_PORT), ("s2".into(), 26380)],
                service: "mymaster".into()
            }
        );
        assert_eq!(c.db, 3);
        let c = config("redis+sentinel://s1?service=other&db=1&sentinel_password=x").unwrap();
        assert!(matches!(&c.topology, Topology::Sentinel { service, .. } if service == "other"));
        assert_eq!((c.db, c.sentinel_password.as_deref()), (1, Some("x")));
        let c = config("rediss+sentinel://s1/2?service=m").unwrap();
        assert_eq!(c.db, 2);
        assert!(c.is_tls());
        assert!(config("redis+sentinel://s1").is_err());
    }

    #[test]
    fn unix() {
        let c = config("redis+unix:///run/redis.sock?db=4").unwrap();
        assert_eq!(c.topology, Topology::Unix(PathBuf::from("/run/redis.sock")));
        assert_eq!(c.db, 4);
        assert!(config("redis+unix://").is_err());
    }

    #[test]
    fn bad_values() {
        assert!(config("redis://h/x").is_err());
        assert!(config("redis://h?timeout=soon").is_err());
        assert!(config("redis://h?timeout=0").is_err());
        assert!(config("redis://h?protocol=resp9").is_err());
        assert!(config("redis+mesh://h").is_err());
        assert_eq!(config("redis://h?timeout=2").unwrap().timeout, Duration::from_secs(2));
        assert_eq!(config("redis://h?timeout=1m").unwrap().timeout, Duration::from_secs(60));
    }
}
