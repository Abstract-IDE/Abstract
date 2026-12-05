//! From a connection URL to AMQP and management API settings.

use std::{sync::Arc, time::Duration};

use crate::core::{ConnUrl, Error, Result};
use lapin::uri::{AMQPAuthority, AMQPQueryString, AMQPScheme, AMQPUri, AMQPUserInfo};

use crate::drivers::broker::args::parse_duration;

/// The URL schemes taken.
pub const SCHEMES: &[&str] = &["amqp", "amqps"];

/// What a connection URL asks for.
#[derive(Clone, PartialEq, Eq)]
pub struct Settings {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// The virtual host (`/` when the URL has no path).
    pub vhost: String,
    pub heartbeat: Option<u16>,
    pub connect_timeout: Duration,
    /// The management API's base URL, `None` when turned off
    /// (`?management=off`).
    pub management: Option<String>,
}

impl std::fmt::Debug for Settings {
    /// Without the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("tls", &self.tls)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("vhost", &self.vhost)
            .field("management", &self.management)
            .finish_non_exhaustive()
    }
}

impl Settings {
    /// Read `url` (`amqp://user:pass@host:5672/vhost`; an empty path or
    /// `/` is the default vhost `/`, `/%2f` too).
    pub fn from_url(url: &ConnUrl) -> Result<Self> {
        let (tls, default_port) = match url.scheme.as_str() {
            "amqp" => (false, 5672),
            "amqps" => (true, 5671),
            other => return Err(Error::url(format!("unsupported scheme {other:?} (amqp, amqps)"))),
        };
        if url.hosts.len() > 1 {
            return Err(Error::url("AMQP takes one broker host"));
        }
        let host = url.host().map_or_else(|| "127.0.0.1".to_owned(), |h| h.name.clone());
        let port = url.host().and_then(|h| h.port).unwrap_or(default_port);
        // ConnUrl decodes the path: `/%2f` arrives as `//`.
        let vhost = match url.path.strip_prefix('/') {
            None | Some("") => "/".to_owned(),
            Some(v) => v.to_owned(),
        };
        let management = match url.param("management") {
            Some("off" | "false" | "no" | "0") => None,
            Some(m) if !m.is_empty() => Some(m.trim_end_matches('/').to_owned()),
            _ => {
                let h = if host.contains(':') { format!("[{host}]") } else { host.clone() };
                Some(format!("{}://{h}:{}", if tls { "https" } else { "http" }, if tls { 15671 } else { 15672 }))
            },
        };
        let connect_timeout = match url.param("connect_timeout").or_else(|| url.param("connection_timeout")) {
            None => Duration::from_secs(10),
            Some(v) => match v.parse::<u64>() {
                // lapin's own `connection_timeout` is in milliseconds.
                Ok(ms) => Duration::from_millis(ms),
                Err(_) => parse_duration(v).map_err(|e| Error::url(format!("connect_timeout={v}: {e}")))?,
            },
        };
        Ok(Self {
            tls,
            host,
            port,
            user: url.user.clone().unwrap_or_else(|| "guest".to_owned()),
            password: url.password.clone().unwrap_or_else(|| "guest".to_owned()),
            vhost,
            heartbeat: url.param_parse("heartbeat")?,
            connect_timeout,
            management,
        })
    }

    /// The URI lapin connects to.
    pub fn amqp_uri(&self) -> AMQPUri {
        AMQPUri {
            scheme: if self.tls { AMQPScheme::AMQPS } else { AMQPScheme::AMQP },
            authority: AMQPAuthority {
                userinfo: AMQPUserInfo { username: self.user.clone(), password: self.password.clone() },
                host: self.host.clone(),
                port: self.port,
            },
            vhost: self.vhost.clone(),
            query: AMQPQueryString {
                heartbeat: self.heartbeat,
                connection_timeout: Some(self.connect_timeout.as_millis() as u64),
                ..AMQPQueryString::default()
            },
        }
    }

    /// A rustls config on the ring provider with the system's roots, for
    /// the management API over HTTPS.
    pub fn http_tls_config() -> Result<rustls::ClientConfig> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        // Conduit standardizes on ring (rustls 0.23.48 deprecates its provider
        // only for lacking post-quantum key exchange).
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        Ok(rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|e| Error::connection(format!("TLS: {e}")))?
            .with_root_certificates(roots)
            .with_no_client_auth())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(url: &str) -> Settings {
        Settings::from_url(&ConnUrl::parse(url).unwrap()).unwrap()
    }

    #[test]
    fn urls() {
        let a = s("amqp://u:p@rabbit:5673/prod?heartbeat=30&management=http://rabbit:8080/");
        assert_eq!((a.host.as_str(), a.port, a.vhost.as_str()), ("rabbit", 5673, "prod"));
        assert_eq!((a.user.as_str(), a.password.as_str()), ("u", "p"));
        assert_eq!(a.heartbeat, Some(30));
        assert_eq!(a.management.as_deref(), Some("http://rabbit:8080"));
        let b = s("amqp://localhost");
        assert_eq!((b.vhost.as_str(), b.user.as_str(), b.port), ("/", "guest", 5672));
        assert_eq!(b.management.as_deref(), Some("http://localhost:15672"));
        assert_eq!(s("amqp://h/").vhost, "/");
        assert_eq!(s("amqp://h/%2f").vhost, "/");
        assert_eq!(s("amqp://h/a%20b").vhost, "a b");
        let t = s("amqps://h");
        assert_eq!((t.tls, t.port), (true, 5671));
        assert_eq!(t.management.as_deref(), Some("https://h:15671"));
        assert_eq!(s("amqp://h?management=off").management, None);
        assert_eq!(s("amqp://h?connect_timeout=2s").connect_timeout, Duration::from_secs(2));
        assert_eq!(s("amqp://h?connection_timeout=1500").connect_timeout, Duration::from_millis(1500));
        assert!(!format!("{:?}", s("amqp://u:secret@h")).contains("secret"));
    }

    #[test]
    fn bad_urls() {
        for url in ["mqtt://h", "amqp://a,b", "amqp://h?heartbeat=x", "amqp://h?connect_timeout=soon"] {
            assert!(Settings::from_url(&ConnUrl::parse(url).unwrap()).is_err(), "{url}");
        }
    }

    #[test]
    fn uri() {
        let u = s("amqps://u:p@h:1/v?heartbeat=5").amqp_uri();
        assert_eq!(u.scheme, AMQPScheme::AMQPS);
        assert_eq!((u.authority.host.as_str(), u.authority.port, u.vhost.as_str()), ("h", 1, "v"));
        assert_eq!(u.authority.userinfo.username, "u");
        assert_eq!(u.query.heartbeat, Some(5));
        assert!(Settings::http_tls_config().is_ok());
    }
}
