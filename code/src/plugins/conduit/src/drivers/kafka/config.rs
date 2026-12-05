//! A connection URL turned into what the client needs: brokers, TLS, SASL,
//! client id and timeout.

use std::time::Duration;

use crate::core::{ConnUrl, Error, Result};

use crate::drivers::kafka::time;

/// The port brokers listen on when the URL gives none.
pub const DEFAULT_PORT: u16 = 9092;

/// How long connecting and each request may take, unless `timeout=` says.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Schemes that turn TLS on.
const TLS_SCHEMES: &[&str] = &["kafkas", "kafka+ssl", "kafka+tls", "redpanda+ssl", "redpanda+tls"];

/// How to reach and talk to a cluster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Bootstrap brokers, `host:port`, tried in order.
    pub brokers: Vec<String>,
    /// TLS, when on.
    pub tls: Option<TlsOptions>,
    /// SASL authentication, when the URL has a user.
    pub sasl: Option<Sasl>,
    /// Sent with every request (shows in broker logs and quotas).
    pub client_id: String,
    /// For connecting and for each request.
    pub timeout: Duration,
}

/// TLS settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TlsOptions {
    /// Accept any server certificate (`tls_insecure`).
    pub insecure: bool,
    /// A PEM file of CA certificates to trust besides the public roots
    /// (`tls_ca`).
    pub ca_file: Option<String>,
    /// A PEM client certificate chain and its key, for mutual TLS
    /// (`tls_cert`, `tls_key`).
    pub client_cert: Option<(String, String)>,
}

/// A SASL mechanism.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mechanism {
    Plain,
    ScramSha256,
    ScramSha512,
}

impl Mechanism {
    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Plain => "PLAIN",
            Self::ScramSha256 => "SCRAM-SHA-256",
            Self::ScramSha512 => "SCRAM-SHA-512",
        }
    }
}

/// SASL credentials.
#[derive(Clone, PartialEq, Eq)]
pub struct Sasl {
    pub mechanism: Mechanism,
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for Sasl {
    /// Without the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sasl")
            .field("mechanism", &self.mechanism)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

impl Config {
    /// Read `url`: hosts (default port 9092), a TLS scheme or `tls=true`,
    /// user and password for SASL (`sasl_mechanism`, default PLAIN),
    /// `tls_insecure`, `tls_ca`, `tls_cert` + `tls_key`, `client_id`,
    /// `timeout`.
    pub fn from_url(url: &ConnUrl) -> Result<Self> {
        if url.hosts.is_empty() {
            return Err(Error::url("no broker: expected kafka://host:port[,host:port…]"));
        }
        let brokers = url.hosts.iter().map(|h| h.address(DEFAULT_PORT)).collect();

        let tls_on = TLS_SCHEMES.contains(&url.scheme.as_str()) || url.param_bool("tls")?.unwrap_or(false);
        let insecure = url.param_bool("tls_insecure")?.unwrap_or(false);
        let ca_file = url.param("tls_ca").map(str::to_owned);
        let client_cert = match (url.param("tls_cert"), url.param("tls_key")) {
            (Some(c), Some(k)) => Some((c.to_owned(), k.to_owned())),
            (None, None) => None,
            _ => return Err(Error::url("tls_cert and tls_key go together")),
        };
        let tls = if tls_on {
            Some(TlsOptions { insecure, ca_file, client_cert })
        } else if insecure || ca_file.is_some() || client_cert.is_some() {
            return Err(Error::url("tls_* parameters need TLS: use kafka+ssl:// (or kafkas://) or tls=true"));
        } else {
            None
        };

        let mechanism = match url.param("sasl_mechanism").map(str::to_ascii_uppercase).as_deref() {
            None | Some("PLAIN") => Mechanism::Plain,
            Some("SCRAM-SHA-256") => Mechanism::ScramSha256,
            Some("SCRAM-SHA-512") => Mechanism::ScramSha512,
            Some(other) => {
                return Err(Error::url(format!(
                    "sasl_mechanism={other}: expected PLAIN, SCRAM-SHA-256 or SCRAM-SHA-512"
                )));
            },
        };
        let sasl = match &url.user {
            Some(user) => {
                Some(Sasl { mechanism, user: user.clone(), password: url.password.clone().unwrap_or_default() })
            },
            None if url.param("sasl_mechanism").is_some() => {
                return Err(Error::url("sasl_mechanism needs a user: kafka://user:password@host:9092"));
            },
            None => None,
        };

        let client_id = url.param("client_id").filter(|s| !s.is_empty()).unwrap_or("conduit").to_owned();
        let timeout = match url.param("timeout") {
            None => DEFAULT_TIMEOUT,
            Some(t) => time::parse_duration(t, true)
                .filter(|d| !d.is_zero())
                .ok_or_else(|| Error::url(format!("timeout={t}: expected seconds or a duration (10s, 500ms)")))?,
        };
        Ok(Self { brokers, tls, sasl, client_id, timeout })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(url: &str) -> Result<Config> {
        Config::from_url(&ConnUrl::parse(url).unwrap())
    }

    #[test]
    fn plaintext_cluster() {
        let c = cfg("kafka://b1:9093,b2,[::1]:9094").unwrap();
        assert_eq!(c.brokers, ["b1:9093", "b2:9092", "[::1]:9094"]);
        assert_eq!(c.tls, None);
        assert_eq!(c.sasl, None);
        assert_eq!(c.client_id, "conduit");
        assert_eq!(c.timeout, DEFAULT_TIMEOUT);
        assert_eq!(cfg("redpanda://localhost").unwrap().brokers, ["localhost:9092"]);
    }

    #[test]
    fn tls_schemes_and_params() {
        for scheme in ["kafkas", "kafka+ssl", "kafka+tls", "redpanda+ssl"] {
            assert_eq!(cfg(&format!("{scheme}://h")).unwrap().tls, Some(TlsOptions::default()), "{scheme}");
        }
        let c = cfg("kafka://h?tls=true&tls_insecure&tls_ca=/ca.pem&tls_cert=/c.pem&tls_key=/k.pem").unwrap();
        let tls = c.tls.unwrap();
        assert!(tls.insecure);
        assert_eq!(tls.ca_file.as_deref(), Some("/ca.pem"));
        assert_eq!(tls.client_cert, Some(("/c.pem".into(), "/k.pem".into())));
        assert!(matches!(cfg("kafka://h?tls_insecure=true"), Err(Error::Url(_))));
        assert!(matches!(cfg("kafka+ssl://h?tls_cert=/c.pem"), Err(Error::Url(_))));
        assert!(matches!(cfg("kafka+ssl://h?tls_insecure=maybe"), Err(Error::Url(_))));
    }

    #[test]
    fn sasl() {
        let c = cfg("kafka://al%40ice:s%3Acret@h").unwrap();
        let s = c.sasl.unwrap();
        assert_eq!((s.mechanism, s.user.as_str(), s.password.as_str()), (Mechanism::Plain, "al@ice", "s:cret"));
        let c = cfg("kafka+ssl://u:p@h?sasl_mechanism=scram-sha-512").unwrap();
        assert_eq!(c.sasl.unwrap().mechanism, Mechanism::ScramSha512);
        assert_eq!(
            cfg("kafka://u:p@h?sasl_mechanism=SCRAM-SHA-256").unwrap().sasl.unwrap().mechanism,
            Mechanism::ScramSha256
        );
        assert_eq!(cfg("kafka://u@h").unwrap().sasl.unwrap().password, "");
        assert!(matches!(cfg("kafka://u:p@h?sasl_mechanism=GSSAPI"), Err(Error::Url(_))));
        assert!(matches!(cfg("kafka://h?sasl_mechanism=PLAIN"), Err(Error::Url(_))));
        assert!(!format!("{:?}", cfg("kafka://u:hunter2@h").unwrap()).contains("hunter2"));
    }

    #[test]
    fn client_id_and_timeout() {
        let c = cfg("kafka://h?client_id=me&timeout=5").unwrap();
        assert_eq!((c.client_id.as_str(), c.timeout), ("me", Duration::from_secs(5)));
        assert_eq!(cfg("kafka://h?timeout=1500ms").unwrap().timeout, Duration::from_millis(1500));
        assert!(matches!(cfg("kafka://h?timeout=0"), Err(Error::Url(_))));
        assert!(matches!(cfg("kafka://h?timeout=soon"), Err(Error::Url(_))));
    }

    #[test]
    fn needs_a_host() {
        assert!(matches!(cfg("kafka://"), Err(Error::Url(_))));
        assert!(matches!(cfg("kafka:"), Err(Error::Url(_))));
    }
}
