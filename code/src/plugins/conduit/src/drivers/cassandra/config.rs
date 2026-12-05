//! A connection URL as session settings:
//! `cassandra://user:pass@h1:9042,h2:9042/keyspace?consistency=local_quorum&local_dc=dc1`.

use std::time::Duration;

use crate::core::{ConnUrl, Error, Result};
use scylla::statement::Consistency;

/// The CQL native protocol's default port.
pub(crate) const DEFAULT_PORT: u16 = 9042;

/// How to reach the cluster and run statements on it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Config {
    /// Contact points (`host:port`).
    pub nodes: Vec<String>,
    pub credentials: Option<(String, String)>,
    /// The keyspace to start in.
    pub keyspace: Option<String>,
    pub consistency: Option<Consistency>,
    /// Prefer this datacenter's nodes.
    pub local_dc: Option<String>,
    pub tls: bool,
    /// Skip certificate verification (nodes are addressed by IP, so
    /// certificates without IP SANs need this).
    pub tls_insecure: bool,
    /// A PEM file of CA certificates to trust (instead of the web roots).
    pub ca: Option<String>,
    /// How long one request may take.
    pub timeout: Duration,
}

impl Config {
    pub(crate) fn from_url(url: &ConnUrl) -> Result<Self> {
        if url.hosts.is_empty() {
            return Err(Error::url("no host (e.g. cassandra://localhost:9042/my_keyspace)"));
        }
        let consistency = url.param("consistency").map(parse_consistency).transpose()?;
        let local_dc = url.param("local_dc").or(url.param("datacenter")).or(url.param("dc")).map(str::to_owned);
        let ca = url.param("ca").or(url.param("sslrootcert")).map(str::to_owned);
        let tls_insecure = url.param_bool("tls_insecure")?.unwrap_or(false);
        let tls = url.param_bool("tls")?.or(url.param_bool("ssl")?).unwrap_or(false) || tls_insecure || ca.is_some();
        Ok(Self {
            nodes: url.hosts.iter().map(|h| h.address(DEFAULT_PORT)).collect(),
            credentials: url.user.clone().map(|u| (u, url.password.clone().unwrap_or_default())),
            keyspace: url.database().map(str::to_owned),
            consistency,
            local_dc,
            tls,
            tls_insecure,
            ca,
            timeout: Duration::from_secs(url.param_parse::<u64>("timeout")?.unwrap_or(30)),
        })
    }
}

/// A consistency level by its CQL name (`local_quorum`, `ONE`).
pub(crate) fn parse_consistency(s: &str) -> Result<Consistency> {
    Ok(match s.to_ascii_lowercase().as_str() {
        "any" => Consistency::Any,
        "one" => Consistency::One,
        "two" => Consistency::Two,
        "three" => Consistency::Three,
        "quorum" => Consistency::Quorum,
        "all" => Consistency::All,
        "local_quorum" => Consistency::LocalQuorum,
        "each_quorum" => Consistency::EachQuorum,
        "local_one" => Consistency::LocalOne,
        "serial" => Consistency::Serial,
        "local_serial" => Consistency::LocalSerial,
        _ => {
            return Err(Error::url(format!(
                "consistency={s}: expected one of any, one, two, three, quorum, all, local_quorum, each_quorum, local_one"
            )));
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(url: &str) -> Result<Config> {
        Config::from_url(&ConnUrl::parse(url).unwrap())
    }

    #[test]
    fn full_url() {
        let c = config("cassandra://cass:pw@h1:9142,h2/shop?consistency=LOCAL_QUORUM&local_dc=dc1&timeout=5").unwrap();
        assert_eq!(c.nodes, ["h1:9142", "h2:9042"]);
        assert_eq!(c.credentials, Some(("cass".into(), "pw".into())));
        assert_eq!(c.keyspace.as_deref(), Some("shop"));
        assert_eq!(c.consistency, Some(Consistency::LocalQuorum));
        assert_eq!(c.local_dc.as_deref(), Some("dc1"));
        assert!(!c.tls);
        assert_eq!(c.timeout, Duration::from_secs(5));
    }

    #[test]
    fn minimal_and_tls() {
        let c = config("scylla://localhost").unwrap();
        assert_eq!(c.nodes, ["localhost:9042"]);
        assert_eq!((c.keyspace, c.credentials, c.consistency), (None, None, None));
        assert!(config("cassandra://h?tls=true").unwrap().tls);
        let c = config("cassandra://h?tls_insecure=1").unwrap();
        assert!(c.tls && c.tls_insecure);
        assert!(config("cassandra://h?ca=/etc/ca.pem").unwrap().tls);
        assert_eq!(config("cassandra://h?datacenter=eu").unwrap().local_dc.as_deref(), Some("eu"));
    }

    #[test]
    fn errors() {
        assert!(config("cassandra:///ks").is_err());
        assert!(config("cassandra://h?consistency=most").unwrap_err().to_string().contains("expected one of"));
        assert!(config("cassandra://h?tls=maybe").is_err());
    }
}
