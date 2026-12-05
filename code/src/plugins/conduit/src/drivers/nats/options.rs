//! From a connection URL to async-nats connect options.

use std::{path::PathBuf, sync::Arc, time::Duration};

use crate::core::{ConnUrl, Error, Result};
use async_nats::{ConnectOptions, ServerAddr};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _},
};

use crate::drivers::broker::args::parse_duration;

/// How the client authenticates.
#[derive(Clone, PartialEq, Eq)]
pub enum Auth {
    None,
    UserPassword(String, String),
    Token(String),
    /// A `.creds` file (JWT and NKey seed).
    Creds(PathBuf),
    /// An NKey seed (`SU…`).
    NKey(String),
    /// A file holding an NKey seed.
    NKeyFile(PathBuf),
}

impl std::fmt::Debug for Auth {
    /// Without secrets.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::UserPassword(u, _) => write!(f, "UserPassword({u}, ***)"),
            Self::Token(_) => f.write_str("Token(***)"),
            Self::Creds(p) => write!(f, "Creds({})", p.display()),
            Self::NKey(_) => f.write_str("NKey(***)"),
            Self::NKeyFile(p) => write!(f, "NKeyFile({})", p.display()),
        }
    }
}

/// What a connection URL asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Server URLs as async-nats takes them (`nats://h:4222`, `tls://…`,
    /// `ws://…`).
    pub servers: Vec<String>,
    pub auth: Auth,
    /// TLS is required (`tls://`, `wss://`, `nats+tls://`, `?tls=true`).
    pub tls_required: bool,
    /// TLS before the server's INFO (`?tls_first=true`).
    pub tls_first: bool,
    /// Extra trusted roots, PEM (`?tls_ca=`).
    pub tls_ca: Option<PathBuf>,
    /// Client certificate and key, PEM (`?tls_cert=&tls_key=`).
    pub tls_cert: Option<(PathBuf, PathBuf)>,
    /// The connection name the server shows (`?name=`).
    pub name: String,
    pub connect_timeout: Duration,
    /// The default for `req` and JetStream API calls (`?timeout=`).
    pub request_timeout: Duration,
}

/// The URL schemes taken.
pub const SCHEMES: &[&str] = &["nats", "tls", "nats+tls", "ws", "wss"];

impl Settings {
    /// Read `url`.
    pub fn from_url(url: &ConnUrl) -> Result<Self> {
        let (scheme, default_port, tls_scheme) = match url.scheme.as_str() {
            "nats" => ("nats", 4222, false),
            "tls" | "nats+tls" => ("tls", 4222, true),
            "ws" => ("ws", 80, false),
            "wss" => ("wss", 443, true),
            other => return Err(Error::url(format!("unsupported scheme {other:?} (nats, tls, nats+tls, ws, wss)"))),
        };
        let servers: Vec<String> = if url.hosts.is_empty() {
            vec![format!("{scheme}://127.0.0.1:{default_port}")]
        } else {
            url.hosts.iter().map(|h| format!("{scheme}://{}", h.address(default_port))).collect()
        };
        let path = |key: &str| url.param(key).filter(|v| !v.is_empty()).map(expand_home);
        let auth = if let Some(creds) = path("creds") {
            Auth::Creds(creds)
        } else if let Some(nkey) = url.param("nkey").filter(|v| !v.is_empty()) {
            if nkey.starts_with("SU") && !nkey.contains(['/', '.']) {
                Auth::NKey(nkey.to_owned())
            } else {
                Auth::NKeyFile(expand_home(nkey))
            }
        } else if let Some(token) = url.param("token").filter(|v| !v.is_empty()) {
            Auth::Token(token.to_owned())
        } else {
            match (&url.user, &url.password) {
                (Some(u), Some(p)) => Auth::UserPassword(u.clone(), p.clone()),
                // `nats://token@host`: NATS's convention for a token.
                (Some(t), None) => Auth::Token(t.clone()),
                (None, Some(p)) => Auth::Token(p.clone()),
                (None, None) => Auth::None,
            }
        };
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
        let tls_first = url.param_bool("tls_first")?.unwrap_or(false);
        Ok(Self {
            servers,
            auth,
            tls_required: tls_scheme || tls_first || url.param_bool("tls")?.unwrap_or(false),
            tls_first,
            tls_ca: path("tls_ca"),
            tls_cert,
            name: url.param("name").unwrap_or("conduit").to_owned(),
            connect_timeout: duration("connect_timeout", Duration::from_secs(10))?,
            request_timeout: duration("timeout", Duration::from_secs(10))?,
        })
    }

    /// The async-nats options and server addresses; `on_error` gets each
    /// error the server reports asynchronously (permission violations).
    pub async fn connect_options(
        &self,
        on_error: impl Fn(String) + Send + Sync + 'static,
    ) -> Result<(ConnectOptions, Vec<ServerAddr>)> {
        let mut opts = match &self.auth {
            Auth::None => ConnectOptions::new(),
            Auth::UserPassword(u, p) => ConnectOptions::with_user_and_password(u.clone(), p.clone()),
            Auth::Token(t) => ConnectOptions::with_token(t.clone()),
            Auth::Creds(path) => ConnectOptions::with_credentials_file(path)
                .await
                .map_err(|e| Error::url(format!("creds file {}: {e}", path.display())))?,
            Auth::NKey(seed) => ConnectOptions::with_nkey(seed.clone()),
            Auth::NKeyFile(path) => {
                let seed = tokio::fs::read_to_string(path)
                    .await
                    .map_err(|e| Error::url(format!("nkey file {}: {e}", path.display())))?;
                let seed = seed
                    .lines()
                    .map(str::trim)
                    .find(|l| l.starts_with("SU"))
                    .ok_or_else(|| Error::url(format!("nkey file {}: no user seed (SU…) in it", path.display())))?;
                ConnectOptions::with_nkey(seed.to_owned())
            },
        };
        let on_error = Arc::new(on_error);
        opts = opts
            .name(&self.name)
            .connection_timeout(self.connect_timeout)
            .request_timeout(Some(self.request_timeout))
            .tls_client_config(self.tls_config()?)
            .require_tls(self.tls_required)
            .event_callback(move |event| {
                let on_error = on_error.clone();
                async move {
                    if let async_nats::Event::ServerError(e) = event {
                        on_error(e.to_string());
                    }
                }
            });
        if self.tls_first {
            opts = opts.tls_first();
        } else if !self.tls_required {
            // The TLS config is always given (so a server that demands TLS
            // gets ring, not the process default); without this, giving it
            // would demand TLS of every server.
            opts = opts.tls_optional();
        }
        let servers = self
            .servers
            .iter()
            .map(|s| s.parse::<ServerAddr>().map_err(|e| Error::url(format!("{s}: {e}"))))
            .collect::<Result<_>>()?;
        Ok((opts, servers))
    }

    /// A rustls config on the ring provider (not the process default, which
    /// another driver may have set or left ambiguous): the system's roots
    /// plus `tls_ca`, and the client certificate if given.
    fn tls_config(&self) -> Result<ClientConfig> {
        let mut roots = RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        roots.add_parsable_certificates(native.certs);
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
        match &self.tls_cert {
            None => Ok(builder.with_no_client_auth()),
            Some((cert, key)) => {
                let chain = CertificateDer::pem_file_iter(cert)
                    .and_then(|it| it.collect::<std::result::Result<Vec<_>, _>>())
                    .map_err(|e| Error::url(format!("tls_cert {}: {e}", cert.display())))?;
                let key = PrivateKeyDer::from_pem_file(key)
                    .map_err(|e| Error::url(format!("tls_key {}: {e}", key.display())))?;
                builder
                    .with_client_auth_cert(chain, key)
                    .map_err(|e| Error::url(format!("client certificate: {e}")))
            },
        }
    }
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

    #[test]
    fn servers_and_schemes() {
        assert_eq!(s("nats://localhost").servers, ["nats://localhost:4222"]);
        assert_eq!(s("nats://h1:4222,h2:5222").servers, ["nats://h1:4222", "nats://h2:5222"]);
        assert_eq!(s("nats://").servers, ["nats://127.0.0.1:4222"]);
        let t = s("nats+tls://h");
        assert_eq!(t.servers, ["tls://h:4222"]);
        assert!(t.tls_required);
        assert!(s("tls://h").tls_required);
        assert_eq!(s("wss://h").servers, ["wss://h:443"]);
        assert_eq!(s("ws://h:8080").servers, ["ws://h:8080"]);
        assert!(!s("nats://h").tls_required);
        assert!(s("nats://h?tls=true").tls_required);
        let f = s("nats://h?tls_first=1");
        assert!(f.tls_first && f.tls_required);
        assert!(Settings::from_url(&ConnUrl::parse("amqp://h").unwrap()).is_err());
    }

    #[test]
    fn auth() {
        assert_eq!(s("nats://u:p@h").auth, Auth::UserPassword("u".into(), "p".into()));
        assert_eq!(s("nats://tok@h").auth, Auth::Token("tok".into()));
        assert_eq!(s("nats://h?token=t").auth, Auth::Token("t".into()));
        assert_eq!(s("nats://h?creds=/x/a.creds").auth, Auth::Creds("/x/a.creds".into()));
        assert_eq!(s("nats://h?nkey=SUABC").auth, Auth::NKey("SUABC".into()));
        assert_eq!(s("nats://h?nkey=/k/seed.nk").auth, Auth::NKeyFile("/k/seed.nk".into()));
        assert_eq!(s("nats://h").auth, Auth::None);
        assert!(!format!("{:?}", s("nats://u:secret@h").auth).contains("secret"));
    }

    #[test]
    fn tls_and_timeouts() {
        let t = s("nats://h?tls_ca=/ca.pem&tls_cert=/c.pem&tls_key=/k.pem&timeout=3s&connect_timeout=500ms&name=me");
        assert_eq!(t.tls_ca, Some("/ca.pem".into()));
        assert_eq!(t.tls_cert, Some(("/c.pem".into(), "/k.pem".into())));
        assert_eq!(t.request_timeout, Duration::from_secs(3));
        assert_eq!(t.connect_timeout, Duration::from_millis(500));
        assert_eq!(t.name, "me");
        assert!(Settings::from_url(&ConnUrl::parse("nats://h?tls_cert=/c.pem").unwrap()).is_err());
        assert!(Settings::from_url(&ConnUrl::parse("nats://h?timeout=soon").unwrap()).is_err());
        assert!(Settings::from_url(&ConnUrl::parse("nats://h?tls=maybe").unwrap()).is_err());
    }

    #[test]
    fn tls_config_builds_without_a_process_provider() {
        assert!(s("tls://h").tls_config().is_ok());
        let missing = Settings { tls_ca: Some("/nonexistent/ca.pem".into()), ..s("tls://h") };
        assert!(matches!(missing.tls_config(), Err(Error::Url(_))));
    }
}
