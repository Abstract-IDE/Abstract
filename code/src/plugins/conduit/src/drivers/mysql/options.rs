//! A connection URL turned into `mysql_async` options.
//!
//! `mysql://user:pass@host:3306/db?ssl-mode=required&ssl-ca=/path/ca.pem`,
//! or a Unix socket with `?socket=/run/mysqld/mysqld.sock`.

use std::path::PathBuf;

use mysql_async::{Opts, OptsBuilder, PoolConstraints, PoolOpts, SslOpts};

use crate::core::{ConnUrl, Error, Result};

/// The default port.
pub const PORT: u16 = 3306;

/// How the connection uses TLS (MySQL's `--ssl-mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SslMode {
    /// Plain text.
    Disabled,
    /// TLS when the server offers it (certificate not checked), plain text
    /// otherwise. The default, like the `mysql` client.
    Preferred,
    /// TLS, certificate not checked.
    Required,
    /// TLS, certificate checked against the trusted roots, any host name.
    VerifyCa,
    /// TLS, certificate and host name checked.
    VerifyIdentity,
}

impl SslMode {
    /// From `ssl-mode` (MySQL's names) or `sslmode` (libpq's names).
    fn parse(value: &str) -> Result<Self> {
        Ok(match value.to_ascii_lowercase().replace('-', "_").as_str() {
            "disabled" | "disable" | "false" | "0" | "off" => Self::Disabled,
            "preferred" | "prefer" => Self::Preferred,
            "required" | "require" | "true" | "1" | "on" => Self::Required,
            "verify_ca" => Self::VerifyCa,
            "verify_identity" | "verify_full" => Self::VerifyIdentity,
            _ => {
                return Err(Error::url(format!(
                    "ssl-mode={value}: expected disabled, preferred, required, verify_ca or verify_identity"
                )));
            },
        })
    }
}

/// What connecting needs: the options without TLS, and how to add it.
#[derive(Clone, Debug)]
pub struct Options {
    base: OptsBuilder,
    pub ssl: SslMode,
    /// Extra trusted root certificate (`ssl-ca`).
    ca: Option<PathBuf>,
}

impl Options {
    /// Read `url`.
    pub fn parse(url: &ConnUrl) -> Result<Self> {
        let host = url.host();
        // The metadata pool idles at zero connections.
        let pool = PoolOpts::default().with_constraints(PoolConstraints::new(0, 4).expect("0 <= 4"));
        let mut base = OptsBuilder::default()
            .ip_or_hostname(host.map_or("localhost", |h| h.name.as_str()))
            .tcp_port(host.and_then(|h| h.port).unwrap_or(PORT))
            .user(url.user.clone())
            .pass(url.password.clone())
            .db_name(url.database().or_else(|| url.param("database")).map(str::to_owned))
            .prefer_socket(false)
            .pool_opts(pool);
        let socket = url.param("socket");
        if let Some(socket) = socket {
            base = base.socket(Some(socket)).prefer_socket(true);
        }
        let mode = ["ssl-mode", "ssl_mode", "sslmode"].iter().find_map(|k| url.param(k));
        let ssl = match mode {
            Some(m) => SslMode::parse(m)?,
            // TLS means nothing over a socket.
            None if socket.is_some() => SslMode::Disabled,
            None => SslMode::Preferred,
        };
        let ca = ["ssl-ca", "ssl_ca", "sslrootcert"].iter().find_map(|k| url.param(k)).map(PathBuf::from);
        Ok(Self { base, ssl, ca })
    }

    /// The options, with TLS (as the mode says) or without.
    pub fn opts(&self, tls: bool) -> Opts {
        if !tls || self.ssl == SslMode::Disabled {
            return self.base.clone().into();
        }
        let check_cert = matches!(self.ssl, SslMode::VerifyCa | SslMode::VerifyIdentity);
        let mut ssl = SslOpts::default()
            .with_danger_accept_invalid_certs(!check_cert)
            .with_danger_skip_domain_validation(self.ssl != SslMode::VerifyIdentity);
        if let Some(ca) = &self.ca {
            ssl = ssl.with_root_certs(vec![ca.clone().into()]);
        }
        self.base.clone().ssl_opts(Some(ssl)).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(url: &str) -> Options {
        Options::parse(&ConnUrl::parse(url).unwrap()).unwrap()
    }

    #[test]
    fn plain_url() {
        let o = parse("mysql://al:s%40cret@db.local:3307/app");
        assert_eq!(o.ssl, SslMode::Preferred);
        let opts = o.opts(false);
        assert_eq!(opts.ip_or_hostname(), "db.local");
        assert_eq!(opts.tcp_port(), 3307);
        assert_eq!(opts.user(), Some("al"));
        assert_eq!(opts.pass(), Some("s@cret"));
        assert_eq!(opts.db_name(), Some("app"));
        assert!(opts.ssl_opts().is_none());
        assert_eq!(opts.pool_opts().constraints().min(), 0);
    }

    #[test]
    fn defaults() {
        let opts = parse("mariadb://localhost").opts(false);
        assert_eq!(opts.tcp_port(), PORT);
        assert_eq!(opts.db_name(), None);
        assert_eq!(parse("mysql://h?database=x").opts(false).db_name(), Some("x"));
    }

    #[test]
    fn ssl_modes() {
        assert_eq!(parse("mysql://h?ssl-mode=DISABLED").ssl, SslMode::Disabled);
        assert_eq!(parse("mysql://h?sslmode=require").ssl, SslMode::Required);
        assert_eq!(parse("mysql://h?ssl-mode=verify-ca").ssl, SslMode::VerifyCa);
        assert_eq!(parse("mysql://h?sslmode=verify-full").ssl, SslMode::VerifyIdentity);
        assert!(Options::parse(&ConnUrl::parse("mysql://h?ssl-mode=maybe").unwrap()).is_err());

        let o = parse("mysql://h?ssl-mode=required");
        let ssl = o.opts(true).ssl_opts().cloned().unwrap();
        assert!(ssl.accept_invalid_certs() && ssl.skip_domain_validation());
        let o = parse("mysql://h?ssl-mode=verify_identity&ssl-ca=/ca.pem");
        let ssl = o.opts(true).ssl_opts().cloned().unwrap();
        assert!(!ssl.accept_invalid_certs() && !ssl.skip_domain_validation());
        assert_eq!(ssl.root_certs().len(), 1);
        assert!(parse("mysql://h?ssl-mode=disabled").opts(true).ssl_opts().is_none());
    }

    #[test]
    fn socket() {
        let o = parse("mysql://root@localhost?socket=/run/mysqld/mysqld.sock");
        assert_eq!(o.ssl, SslMode::Disabled);
        let opts = o.opts(true);
        assert_eq!(opts.socket(), Some("/run/mysqld/mysqld.sock"));
        assert!(opts.prefer_socket());
    }
}
