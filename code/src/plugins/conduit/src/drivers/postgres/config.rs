//! What a `postgres://` URL asks for, with libpq's `PG*` variables filling
//! what it leaves out.

use std::{path::PathBuf, time::Duration};

use crate::core::{ConnUrl, Error, Result};

/// How to connect, from a [`ConnUrl`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Host names, or socket directories (starting with `/`).
    pub hosts: Vec<String>,
    /// One per host.
    pub ports: Vec<u16>,
    pub user: String,
    pub password: Option<String>,
    pub dbname: Option<String>,
    pub ssl: SslMode,
    /// `sslrootcert`: the CA certificates (PEM) the server's must chain to.
    pub root_cert: Option<PathBuf>,
    pub application_name: String,
    pub connect_timeout: Duration,
    /// `options`: command-line options for the server (`-c search_path=x`).
    pub options: Option<String>,
}

/// libpq's `sslmode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SslMode {
    Disable,
    /// TLS when the server offers it (libpq's default; `allow` too).
    Prefer,
    /// TLS, without checking the certificate (unless `sslrootcert` is given,
    /// like libpq: then as `verify-ca`).
    Require,
    /// The certificate must chain to a trusted CA.
    VerifyCa,
    /// And name the host.
    VerifyFull,
}

/// The defaults that differ by server.
struct Flavor {
    port: u16,
    user: Option<&'static str>,
}

fn flavor(scheme: &str) -> Flavor {
    match scheme {
        "cockroach" | "cockroachdb" => Flavor { port: 26257, user: Some("root") },
        "redshift" => Flavor { port: 5439, user: None },
        _ => Flavor { port: 5432, user: None },
    }
}

impl Settings {
    /// Read `url`; `env` looks up `PGHOST`, `PGPASSWORD`… (the process
    /// environment, or a map in tests).
    pub fn from_url(url: &ConnUrl, env: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let flavor = flavor(&url.scheme);
        let param = |k: &str, var: &str| url.param(k).map(str::to_owned).or_else(|| env(var)).filter(|v| !v.is_empty());

        let port: u16 = match param("port", "PGPORT") {
            Some(p) => p.parse().map_err(|_| Error::url(format!("port {p:?} is not a number")))?,
            None => flavor.port,
        };
        let (hosts, ports): (Vec<String>, Vec<u16>) = if url.hosts.iter().any(|h| !h.name.is_empty()) {
            url.hosts.iter().map(|h| (h.name.clone(), h.port.unwrap_or(port))).unzip()
        } else {
            let hosts = param("host", "PGHOST").unwrap_or_else(|| "localhost".to_owned());
            hosts.split(',').map(|h| (h.to_owned(), port)).unzip()
        };
        let user = url
            .user
            .clone()
            .or_else(|| param("user", "PGUSER"))
            .or_else(|| flavor.user.map(str::to_owned))
            .or_else(|| env("USER"))
            .ok_or_else(|| Error::url("no user (add one to the URL: postgres://user@host/db)"))?;
        let password = url.password.clone().or_else(|| param("password", "PGPASSWORD"));
        let dbname = url.database().map(str::to_owned).or_else(|| param("dbname", "PGDATABASE"));
        let ssl = match param("sslmode", "PGSSLMODE").as_deref() {
            None | Some("prefer" | "allow") => SslMode::Prefer,
            Some("disable") => SslMode::Disable,
            Some("require") => SslMode::Require,
            Some("verify-ca") => SslMode::VerifyCa,
            Some("verify-full") => SslMode::VerifyFull,
            Some(other) => {
                return Err(Error::url(format!(
                    "sslmode={other}: expected disable, allow, prefer, require, verify-ca or verify-full"
                )));
            },
        };
        let root_cert = param("sslrootcert", "PGSSLROOTCERT").map(PathBuf::from);
        let ssl = if ssl == SslMode::Require && root_cert.is_some() { SslMode::VerifyCa } else { ssl };
        let connect_timeout = match param("connect_timeout", "PGCONNECT_TIMEOUT") {
            Some(s) => Duration::from_secs(
                s.parse().map_err(|_| Error::url(format!("connect_timeout={s}: expected seconds")))?,
            ),
            None => Duration::from_secs(10),
        };
        Ok(Self {
            hosts,
            ports,
            user,
            password,
            dbname,
            ssl,
            root_cert,
            application_name: param("application_name", "PGAPPNAME").unwrap_or_else(|| "conduit".to_owned()),
            connect_timeout,
            options: param("options", "PGOPTIONS"),
        })
    }

    /// The `tokio-postgres` configuration (TLS aside: see [`crate::drivers::postgres::tls`]).
    pub fn client_config(&self) -> tokio_postgres::Config {
        use tokio_postgres::config::SslMode as Pg;
        let mut c = tokio_postgres::Config::new();
        for (host, port) in self.hosts.iter().zip(&self.ports) {
            if host.starts_with('/') {
                c.host_path(host);
            } else {
                c.host(host);
            }
            c.port(*port);
        }
        c.user(&self.user);
        if let Some(p) = &self.password {
            c.password(p);
        }
        if let Some(db) = &self.dbname {
            c.dbname(db);
        }
        if let Some(o) = &self.options {
            c.options(o);
        }
        c.application_name(&self.application_name);
        c.connect_timeout(self.connect_timeout);
        c.ssl_mode(match self.ssl {
            SslMode::Disable => Pg::Disable,
            SslMode::Prefer => Pg::Prefer,
            SslMode::Require | SslMode::VerifyCa | SslMode::VerifyFull => Pg::Require,
        });
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(url: &str, env: &[(&str, &str)]) -> Result<Settings> {
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Settings::from_url(&ConnUrl::parse(url).unwrap(), |k| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()))
    }

    #[test]
    fn full_url() {
        let s = settings(
            "postgres://al:pw@db.local:5433/app?sslmode=verify-full&application_name=x&connect_timeout=3&options=-c%20a%3Db",
            &[],
        )
        .unwrap();
        assert_eq!(s.hosts, vec!["db.local"]);
        assert_eq!(s.ports, vec![5433]);
        assert_eq!((s.user.as_str(), s.password.as_deref(), s.dbname.as_deref()), ("al", Some("pw"), Some("app")));
        assert_eq!(s.ssl, SslMode::VerifyFull);
        assert_eq!(s.application_name, "x");
        assert_eq!(s.connect_timeout, Duration::from_secs(3));
        assert_eq!(s.options.as_deref(), Some("-c a=b"));
    }

    #[test]
    fn defaults_and_env() {
        let s = settings("postgresql:///", &[("USER", "me")]).unwrap();
        assert_eq!(
            (s.hosts, s.ports, s.user, s.dbname),
            (vec!["localhost".to_owned()], vec![5432], "me".to_owned(), None)
        );
        assert_eq!((s.ssl, s.application_name.as_str()), (SslMode::Prefer, "conduit"));
        let s = settings(
            "postgres://",
            &[
                ("PGHOST", "/run/postgresql"),
                ("PGUSER", "u"),
                ("PGPASSWORD", "p"),
                ("PGDATABASE", "d"),
                ("PGPORT", "6000"),
            ],
        )
        .unwrap();
        assert_eq!((s.hosts[0].as_str(), s.ports[0], s.user.as_str()), ("/run/postgresql", 6000, "u"));
        assert_eq!((s.password.as_deref(), s.dbname.as_deref()), (Some("p"), Some("d")));
        // The URL wins over the environment.
        let s = settings("postgres://a:b@h/x", &[("PGUSER", "u"), ("PGPASSWORD", "p")]).unwrap();
        assert_eq!((s.user.as_str(), s.password.as_deref()), ("a", Some("b")));
    }

    #[test]
    fn flavors_and_hosts() {
        let s = settings("cockroach://h1,h2:26000/defaultdb", &[]).unwrap();
        assert_eq!((s.ports, s.user.as_str()), (vec![26257, 26000], "root"));
        assert_eq!(settings("redshift://u@cluster/dev", &[]).unwrap().ports, vec![5439]);
        let s = settings("postgres://u@/db?host=/tmp&port=55432", &[]).unwrap();
        assert_eq!((s.hosts[0].as_str(), s.ports[0]), ("/tmp", 55432));
    }

    #[test]
    fn ssl_modes() {
        assert_eq!(settings("postgres://u@h?sslmode=disable", &[]).unwrap().ssl, SslMode::Disable);
        assert_eq!(settings("postgres://u@h?sslmode=require", &[]).unwrap().ssl, SslMode::Require);
        assert_eq!(settings("postgres://u@h?sslmode=require&sslrootcert=/ca.pem", &[]).unwrap().ssl, SslMode::VerifyCa);
        assert!(settings("postgres://u@h?sslmode=bogus", &[]).is_err());
        assert!(settings("postgres://u@h?connect_timeout=soon", &[]).is_err());
    }
}
