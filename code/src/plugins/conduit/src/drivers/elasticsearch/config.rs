//! A connection URL as client settings.
//!
//! `elasticsearch://user:pass@host:9200` (also `es://`, `opensearch://`)
//! speaks plain HTTP unless `?tls=true`; the `+https` variants
//! (`es+https://…`) always use TLS and `+http` never does.

use std::time::Duration;

use crate::core::{ConnUrl, Error, Result};

/// Elasticsearch's default HTTP port.
pub(crate) const DEFAULT_PORT: u16 = 9200;
/// How long one request may take, unless `?timeout=<seconds>`.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// How to reach the cluster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Config {
    /// Base URLs (`https://h:9200/prefix`), one per host, tried in order when
    /// connecting.
    pub bases: Vec<String>,
    /// Basic auth (user, password).
    pub basic: Option<(String, String)>,
    /// The `Authorization: ApiKey …` value (base64 of `id:key`).
    pub api_key: Option<String>,
    /// Skip certificate verification.
    pub tls_insecure: bool,
    /// A PEM file of CA certificates to trust (instead of the web roots).
    pub ca: Option<String>,
    pub timeout: Duration,
}

impl Config {
    pub(crate) fn from_url(url: &ConnUrl) -> Result<Self> {
        let tls = match url.variant() {
            Some("https") => true,
            Some("http") => false,
            Some(other) => return Err(Error::url(format!("unknown scheme variant +{other} (use +http or +https)"))),
            None => url.param_bool("tls")?.or(url.param_bool("ssl")?).unwrap_or(false),
        };
        if url.hosts.is_empty() {
            return Err(Error::url("no host (e.g. elasticsearch://localhost:9200)"));
        }
        let prefix = url.path.trim_end_matches('/');
        let scheme = if tls { "https" } else { "http" };
        let bases = url.hosts.iter().map(|h| format!("{scheme}://{}{prefix}", h.address(DEFAULT_PORT))).collect();
        let basic = url.user.clone().map(|u| (u, url.password.clone().unwrap_or_default()));
        let api_key = url.param("api_key").or(url.param("apikey")).map(|k| {
            // `id:key` as given by the create-API-key response; the encoded
            // form as Kibana shows it.
            if k.contains(':') { base64(k.as_bytes()) } else { k.to_owned() }
        });
        let timeout = url.param_parse::<u64>("timeout")?.map_or(DEFAULT_TIMEOUT, Duration::from_secs);
        Ok(Self {
            bases,
            basic,
            api_key,
            tls_insecure: url.param_bool("tls_insecure")?.unwrap_or(false),
            ca: url.param("ca").map(str::to_owned),
            timeout,
        })
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |acc, (i, &b)| acc | (u32::from(b) << (16 - 8 * i)));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(url: &str) -> Result<Config> {
        Config::from_url(&ConnUrl::parse(url).unwrap())
    }

    #[test]
    fn plain_and_tls() {
        let c = config("elasticsearch://elastic:s3cret@localhost").unwrap();
        assert_eq!(c.bases, ["http://localhost:9200"]);
        assert_eq!(c.basic, Some(("elastic".into(), "s3cret".into())));
        assert!(!c.tls_insecure);
        assert_eq!(config("es://h:9201?tls=true").unwrap().bases, ["https://h:9201"]);
        assert_eq!(config("es+https://h").unwrap().bases, ["https://h:9200"]);
        assert_eq!(config("opensearch+http://h?tls=true").unwrap().bases, ["http://h:9200"]);
        assert!(config("es+ftp://h").is_err());
        assert!(config("es:///nohost").is_err());
    }

    #[test]
    fn hosts_prefix_and_params() {
        let c = config("es+https://a:1,b:2/proxy/es/?api_key=id:key&tls_insecure=1&timeout=5").unwrap();
        assert_eq!(c.bases, ["https://a:1/proxy/es", "https://b:2/proxy/es"]);
        assert_eq!(c.api_key.as_deref(), Some("aWQ6a2V5"));
        assert!(c.tls_insecure);
        assert_eq!(c.timeout, Duration::from_secs(5));
        assert_eq!(config("es://h?api_key=aWQ6a2V5").unwrap().api_key.as_deref(), Some("aWQ6a2V5"));
        assert!(config("es://h?timeout=soon").is_err());
    }
}
