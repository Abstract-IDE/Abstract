//! The HTTP client: one POST per query, errors as Conduit's.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use reqwest::{Response, StatusCode};
use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer, pki_types::pem::PemObject};

use crate::core::{Error, Result};
use crate::drivers::clickhouse::options::Options;

/// The format rows are asked in: names, then types, then one JSON array per
/// row.
pub const FORMAT: &str = "JSONCompactEachRowWithNamesAndTypes";

/// The server error saying another request holds the session.
pub const SESSION_IS_LOCKED: u32 = 373;

/// A failed query, as the server reported it.
#[derive(Debug)]
pub struct ServerError {
    /// ClickHouse's error code (`60` for an unknown table), when known.
    pub code: Option<u32>,
    pub message: String,
}

/// How long (seconds) the server keeps an idle session, as asked.
const SESSION_TIMEOUT: &str = "600";
/// The server's default, when it refuses [`SESSION_TIMEOUT`].
const DEFAULT_SESSION_TIMEOUT: Duration = Duration::from_secs(60);

/// An HTTP client for one server.
pub struct Http {
    client: reqwest::Client,
    options: Options,
    /// The server refused [`SESSION_TIMEOUT`] (its `max_session_timeout` is
    /// lower): sessions use its default.
    short_sessions: AtomicBool,
}

impl Http {
    /// A client for `options` (TLS with rustls' `ring` provider, the Mozilla
    /// roots plus `ca`).
    pub fn new(options: Options) -> Result<Self> {
        // Always preconfigured, even for plain HTTP: reqwest would otherwise
        // build a config from the process-default provider (and panic
        // without one).
        let client = reqwest::Client::builder()
            .user_agent("conduit")
            .tls_backend_preconfigured(tls_config(&options)?)
            .build()
            .map_err(|e| Error::connection(chain(&e)))?;
        Ok(Self { client, options, short_sessions: AtomicBool::new(false) })
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    /// POST `sql`, in `session` when given, with query parameters `params`
    /// (`param_x` for `{x:String}` placeholders, settings). Returns the
    /// response once its status is OK; a server error otherwise.
    pub async fn send(
        &self,
        sql: &str,
        session: Option<&str>,
        params: &[(&str, &str)],
    ) -> Result<std::result::Result<Response, ServerError>> {
        let mut query: Vec<(&str, &str)> = vec![
            ("default_format", FORMAT),
            ("output_format_json_quote_64bit_integers", "1"),
            ("output_format_json_quote_decimals", "1"),
            ("output_format_json_validate_utf8", "1"),
        ];
        match session {
            // The session keeps its own current database (`USE`).
            Some(id) => {
                query.push(("session_id", id));
                if !self.short_sessions.load(Ordering::Relaxed) {
                    query.push(("session_timeout", SESSION_TIMEOUT));
                }
            },
            None => {
                if let Some(db) = &self.options.database {
                    query.push(("database", db));
                }
            },
        }
        query.extend(self.options.settings.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        query.extend_from_slice(params);
        let url = format!("{}?{}", self.options.endpoint, query_string(&query));
        let mut request = self.client.post(url).body(sql.to_owned());
        if let Some(user) = &self.options.user {
            request = request.header("X-ClickHouse-User", user);
        }
        if let Some(password) = &self.options.password {
            request = request.header("X-ClickHouse-Key", password);
        }
        let response = request.send().await.map_err(transport)?;
        if response.status() == StatusCode::OK {
            return Ok(Ok(response));
        }
        let header_code = response
            .headers()
            .get("X-ClickHouse-Exception-Code")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        let status = response.status();
        let body = response.text().await.map_err(transport)?;
        let message = if body.trim().is_empty() { format!("HTTP {status}") } else { body.trim().to_owned() };
        if session.is_some()
            && message.contains("max_session_timeout")
            && !self.short_sessions.swap(true, Ordering::Relaxed)
        {
            // The server allows shorter sessions: use its default.
            return Box::pin(self.send(sql, session, params)).await;
        }
        Ok(Err(ServerError { code: header_code.or_else(|| code_in(&message)), message }))
    }

    /// How long the server keeps an idle session.
    pub fn session_timeout(&self) -> Duration {
        if self.short_sessions.load(Ordering::Relaxed) {
            DEFAULT_SESSION_TIMEOUT
        } else {
            Duration::from_secs(SESSION_TIMEOUT.parse().unwrap_or(60))
        }
    }
}

/// `k=v&k2=v2`, percent-encoded.
fn query_string(params: &[(&str, &str)]) -> String {
    params.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&")
}

/// `s` with everything but unreserved characters percent-encoded.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A transport failure (refused, reset, timed out) as a connection error.
pub fn transport(e: reqwest::Error) -> Error {
    Error::connection(chain(&e))
}

/// An error and its causes on one line (reqwest's own message says little).
fn chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        out.push_str(": ");
        out.push_str(&s.to_string());
        source = s.source();
    }
    out
}

/// The code in `Code: 60. DB::Exception: …`.
pub fn code_in(message: &str) -> Option<u32> {
    let rest = message.trim_start().strip_prefix("Code: ")?;
    rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// The TLS configuration: rustls with the `ring` provider (not the process
/// default), the Mozilla roots and the URL's `ca`.
fn tls_config(options: &Options) -> Result<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(ca) = &options.ca {
        let certs = CertificateDer::pem_file_iter(ca).map_err(|e| Error::url(format!("ca={}: {e}", ca.display())))?;
        for cert in certs {
            let cert = cert.map_err(|e| Error::url(format!("ca={}: {e}", ca.display())))?;
            roots.add(cert).map_err(|e| Error::url(format!("ca={}: {e}", ca.display())))?;
        }
    }
    // Deprecated since rustls 0.23.48 for lacking post-quantum key exchange;
    // still the `ring` provider this project standardizes on.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::connection(format!("TLS: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(config)
}

#[cfg(test)]
mod tests {
    use crate::core::ConnUrl;

    use super::*;

    #[test]
    fn error_codes() {
        assert_eq!(code_in("Code: 60. DB::Exception: Table x does not exist"), Some(60));
        assert_eq!(code_in("nope"), None);
    }

    #[test]
    fn query_strings() {
        assert_eq!(query_string(&[("a", "x y"), ("param_t", "é&=")]), "a=x%20y&param_t=%C3%A9%26%3D");
    }

    #[test]
    fn builds_clients_without_a_default_provider() {
        for url in ["clickhouses://h", "clickhouse://h"] {
            let options = Options::parse(&ConnUrl::parse(url).unwrap()).unwrap();
            assert!(Http::new(options).is_ok());
        }
    }
}
