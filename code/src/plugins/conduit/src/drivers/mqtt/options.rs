//! From a connection URL to MQTT client settings.

use std::{path::PathBuf, sync::Arc, time::Duration};

use crate::core::{ConnUrl, Error, Result};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _},
};

use crate::drivers::broker::args::parse_duration;

/// The URL schemes taken.
pub const SCHEMES: &[&str] = &["mqtt", "mqtts"];

/// The MQTT protocol version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// MQTT 3.1.1.
    V4,
    /// MQTT 5.
    V5,
}

/// What a connection URL asks for.
#[derive(Clone, PartialEq, Eq)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub protocol: Protocol,
    /// The client id to use for every connection; `None`: a fresh
    /// `conduit-<random>` each time.
    pub client_id: Option<String>,
    pub credentials: Option<(String, String)>,
    pub tls: bool,
    /// Extra trusted roots, PEM (`?tls_ca=`).
    pub tls_ca: Option<PathBuf>,
    /// Client certificate and key, PEM (`?tls_cert=&tls_key=`).
    pub tls_cert: Option<(PathBuf, PathBuf)>,
    pub keep_alive: Duration,
    pub connect_timeout: Duration,
}

impl std::fmt::Debug for Settings {
    /// Without the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("protocol", &self.protocol)
            .field("client_id", &self.client_id)
            .field("user", &self.credentials.as_ref().map(|(u, _)| u))
            .field("tls", &self.tls)
            .finish_non_exhaustive()
    }
}

impl Settings {
    /// Read `url`.
    pub fn from_url(url: &ConnUrl) -> Result<Self> {
        let (tls, default_port) = match url.scheme.as_str() {
            "mqtt" => (false, 1883),
            "mqtts" => (true, 8883),
            other => return Err(Error::url(format!("unsupported scheme {other:?} (mqtt, mqtts)"))),
        };
        if url.hosts.len() > 1 {
            return Err(Error::url("MQTT takes one broker host"));
        }
        let host = url.host().map_or_else(|| "127.0.0.1".to_owned(), |h| h.name.clone());
        let port = url.host().and_then(|h| h.port).unwrap_or(default_port);
        let protocol = match url.param("protocol").or_else(|| url.param("version")) {
            None | Some("3" | "3.1.1" | "4" | "v3" | "v4") => Protocol::V4,
            Some("5" | "5.0" | "v5") => Protocol::V5,
            Some(other) => return Err(Error::url(format!("protocol={other}: expected 3.1.1 or 5"))),
        };
        let credentials = match (&url.user, &url.password) {
            (Some(u), p) => Some((u.clone(), p.clone().unwrap_or_default())),
            (None, Some(p)) => Some((String::new(), p.clone())),
            (None, None) => None,
        };
        let path = |key: &str| url.param(key).filter(|v| !v.is_empty()).map(expand_home);
        let tls_cert = match (path("tls_cert"), path("tls_key")) {
            (Some(c), Some(k)) => Some((c, k)),
            (None, None) => None,
            _ => return Err(Error::url("tls_cert and tls_key go together")),
        };
        let duration = |key: &str, default: Duration| -> Result<Duration> {
            url.param(key)
                .map(|v| parse_duration(v).map_err(|e| Error::url(format!("{key}={v}: {e}"))))
                .transpose()
                .map(|d| d.unwrap_or(default))
        };
        Ok(Self {
            host,
            port,
            protocol,
            client_id: url.param("client_id").filter(|v| !v.is_empty()).map(str::to_owned),
            credentials,
            tls: tls || url.param_bool("tls")?.unwrap_or(false),
            tls_ca: path("tls_ca"),
            tls_cert,
            keep_alive: duration("keep_alive", Duration::from_secs(30))?,
            connect_timeout: duration("connect_timeout", Duration::from_secs(10))?,
        })
    }

    /// A rustls config on the ring provider (not the process default): the
    /// system's roots plus `tls_ca`, and the client certificate if given.
    pub fn tls_config(&self) -> Result<Arc<ClientConfig>> {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if let Some(ca) = &self.tls_ca {
            let certs = CertificateDer::pem_file_iter(ca)
                .and_then(|it| it.collect::<std::result::Result<Vec<_>, _>>())
                .map_err(|e| Error::url(format!("tls_ca {}: {e}", ca.display())))?;
            for cert in certs {
                roots.add(cert).map_err(|e| Error::url(format!("tls_ca {}: {e}", ca.display())))?;
            }
        }
        // Conduit standardizes on ring (rustls 0.23.48 deprecates its provider
        // only for lacking post-quantum key exchange).
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let builder = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|e| Error::connection(format!("TLS: {e}")))?
            .with_root_certificates(roots);
        let config = match &self.tls_cert {
            None => builder.with_no_client_auth(),
            Some((cert, key)) => {
                let chain = CertificateDer::pem_file_iter(cert)
                    .and_then(|it| it.collect::<std::result::Result<Vec<_>, _>>())
                    .map_err(|e| Error::url(format!("tls_cert {}: {e}", cert.display())))?;
                let key = PrivateKeyDer::from_pem_file(key)
                    .map_err(|e| Error::url(format!("tls_key {}: {e}", key.display())))?;
                builder
                    .with_client_auth_cert(chain, key)
                    .map_err(|e| Error::url(format!("client certificate: {e}")))?
            },
        };
        Ok(Arc::new(config))
    }

    /// The client id for a new connection.
    pub fn next_client_id(&self) -> String {
        self.client_id.clone().unwrap_or_else(|| format!("conduit-{}", unique()))
    }
}

/// A short random id.
pub fn unique() -> String {
    use std::{
        hash::{BuildHasher as _, Hasher as _},
        sync::atomic::{AtomicU64, Ordering},
    };
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    format!("{:016x}", h.finish())
}

/// `~/x` → `$HOME/x`.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(url: &str) -> Settings {
        Settings::from_url(&ConnUrl::parse(url).unwrap()).unwrap()
    }

    fn bad(url: &str) -> bool {
        Settings::from_url(&ConnUrl::parse(url).unwrap()).is_err()
    }

    #[test]
    fn urls() {
        let a = s("mqtt://u:p@broker:1884?client_id=me&protocol=5&keep_alive=10s");
        assert_eq!((a.host.as_str(), a.port, a.protocol), ("broker", 1884, Protocol::V5));
        assert_eq!(a.client_id.as_deref(), Some("me"));
        assert_eq!(a.next_client_id(), "me");
        assert_eq!(a.credentials, Some(("u".into(), "p".into())));
        assert_eq!(a.keep_alive, Duration::from_secs(10));
        assert!(!a.tls);
        let b = s("mqtts://broker");
        assert_eq!((b.port, b.tls, b.protocol), (8883, true, Protocol::V4));
        assert!(b.next_client_id().starts_with("conduit-"));
        assert_ne!(b.next_client_id(), b.next_client_id());
        assert_eq!(s("mqtt://").host, "127.0.0.1");
        assert_eq!(s("mqtt://h?version=3.1.1").protocol, Protocol::V4);
        assert_eq!(s("mqtt://onlyuser@h").credentials, Some(("onlyuser".into(), String::new())));
        assert!(s("mqtt://h?tls=1").tls);
        let t = s("mqtt://h?tls_ca=/ca&tls_cert=/c&tls_key=/k&connect_timeout=2s");
        assert_eq!(t.tls_cert, Some(("/c".into(), "/k".into())));
        assert_eq!(t.connect_timeout, Duration::from_secs(2));
        assert!(!format!("{:?}", s("mqtt://u:secret@h")).contains("secret"));
    }

    #[test]
    fn bad_urls() {
        assert!(bad("amqp://h"));
        assert!(bad("mqtt://h1,h2"));
        assert!(bad("mqtt://h?protocol=7"));
        assert!(bad("mqtt://h?tls_key=/k"));
        assert!(bad("mqtt://h?keep_alive=never"));
    }

    #[test]
    fn tls_config() {
        assert!(s("mqtts://h").tls_config().is_ok());
        assert!(matches!(s("mqtts://h?tls_ca=/nonexistent.pem").tls_config(), Err(Error::Url(_))));
    }
}
