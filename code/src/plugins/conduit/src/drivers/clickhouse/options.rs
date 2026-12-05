//! A connection URL turned into what the HTTP client needs.
//!
//! `clickhouse://user:pass@host:8123/db?max_execution_time=30`; HTTPS on
//! 8443 with `clickhouses://`, `clickhouse+https://` or `?secure=true`.
//! Parameters the driver does not know are sent with every query, as
//! ClickHouse settings.

use std::path::PathBuf;

use crate::core::{ConnUrl, Error, Result};

/// The default HTTP port.
pub const HTTP_PORT: u16 = 8123;
/// The default HTTPS port.
pub const HTTPS_PORT: u16 = 8443;

/// The URL parameters the driver reads itself (the rest are settings).
const OWN_PARAMS: &[&str] = &["secure", "ssl", "database", "user", "password", "ca", "sslrootcert"];

/// Everything the URL says about connecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// `http://host:8123/` or `https://host:8443/`.
    pub endpoint: String,
    pub secure: bool,
    pub database: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
    /// Extra trusted root certificates (PEM file).
    pub ca: Option<PathBuf>,
    /// ClickHouse settings sent with every query.
    pub settings: Vec<(String, String)>,
}

impl Options {
    /// Read `url`.
    pub fn parse(url: &ConnUrl) -> Result<Self> {
        let scheme_secure = matches!(url.scheme.as_str(), "clickhouses" | "clickhouse+https");
        let secure = match (url.param_bool("secure")?, url.param_bool("ssl")?) {
            (Some(s), _) | (None, Some(s)) => s,
            (None, None) => scheme_secure,
        };
        let host = url.host().ok_or_else(|| Error::url("ClickHouse needs a host (clickhouse://host:8123)"))?;
        let address = host.address(if secure { HTTPS_PORT } else { HTTP_PORT });
        let endpoint = format!("{}://{address}/", if secure { "https" } else { "http" });
        let settings = url
            .params
            .iter()
            .filter(|(k, _)| !OWN_PARAMS.iter().any(|own| own.eq_ignore_ascii_case(k)))
            .cloned()
            .collect();
        Ok(Self {
            endpoint,
            secure,
            database: url.database().or_else(|| url.param("database")).map(str::to_owned),
            user: url.user.clone().or_else(|| url.param("user").map(str::to_owned)),
            password: url.password.clone().or_else(|| url.param("password").map(str::to_owned)),
            ca: url.param("ca").or_else(|| url.param("sslrootcert")).map(PathBuf::from),
            settings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(url: &str) -> Options {
        Options::parse(&ConnUrl::parse(url).unwrap()).unwrap()
    }

    #[test]
    fn http() {
        let o = parse("clickhouse://al:pw@ch.local/analytics?max_execution_time=30");
        assert_eq!(o.endpoint, "http://ch.local:8123/");
        assert!(!o.secure);
        assert_eq!(o.database.as_deref(), Some("analytics"));
        assert_eq!((o.user.as_deref(), o.password.as_deref()), (Some("al"), Some("pw")));
        assert_eq!(o.settings, vec![("max_execution_time".to_owned(), "30".to_owned())]);
    }

    #[test]
    fn https() {
        assert_eq!(parse("clickhouses://h").endpoint, "https://h:8443/");
        assert_eq!(parse("clickhouse+https://h:9443").endpoint, "https://h:9443/");
        let o = parse("clickhouse://h?secure=true&database=x&ca=/ca.pem");
        assert_eq!(o.endpoint, "https://h:8443/");
        assert_eq!(o.database.as_deref(), Some("x"));
        assert_eq!(o.ca, Some(PathBuf::from("/ca.pem")));
        assert!(o.settings.is_empty());
        assert_eq!(parse("clickhouses://h?secure=false").endpoint, "http://h:8123/");
        assert_eq!(parse("clickhouse://[::1]").endpoint, "http://[::1]:8123/");
    }

    #[test]
    fn needs_a_host() {
        assert!(Options::parse(&ConnUrl::parse("clickhouse:///db").unwrap()).is_err());
    }
}
