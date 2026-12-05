//! Connection URLs: `scheme://user:pass@host:port,host2:port/path?k=v`.

use std::fmt::Write as _;

use crate::core::{Error, Result};

/// A parsed connection URL.
///
/// Takes both forms drivers use:
///
/// - with an authority: `postgres://user:pass@db.local:5432/app?sslmode=require`,
///   several hosts for clusters (`redis+cluster://h1:7000,h2:7001`,
///   `kafka://b1:9092,b2:9092`), IPv6 in brackets (`[::1]:6379`);
/// - opaque, for files: `sqlite:app.db`, `sqlite:/abs/app.db`,
///   `sqlite::memory:`, `duckdb:data.duckdb` (and `sqlite:///abs/app.db`,
///   an authority form with no host).
///
/// User, password, hosts, path and parameters are percent-decoded.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnUrl {
    raw: String,
    /// Lowercase, `+variant` included (`"redis+cluster"`).
    pub scheme: String,
    pub user: Option<String>,
    pub password: Option<String>,
    /// Empty for opaque URLs and for `scheme:///path`.
    pub hosts: Vec<Host>,
    /// The path: `"/app"` for `postgres://h/app`, `"app.db"` for
    /// `sqlite:app.db`, `"/abs/app.db"` for `sqlite:///abs/app.db`. Empty when
    /// there is none.
    pub path: String,
    /// The query parameters, in order.
    pub params: Vec<(String, String)>,
    pub fragment: Option<String>,
    /// Whether it had `//` (an authority), even an empty one.
    pub has_authority: bool,
}

/// One host of a [`ConnUrl`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Host {
    /// The name or address, without brackets for IPv6.
    pub name: String,
    pub port: Option<u16>,
}

impl Host {
    /// `name:port`, or `name:default` without a port (IPv6 in brackets).
    pub fn address(&self, default_port: u16) -> String {
        let port = self.port.unwrap_or(default_port);
        if self.name.contains(':') { format!("[{}]:{port}", self.name) } else { format!("{}:{port}", self.name) }
    }
}

/// Parameters whose values [`ConnUrl::redacted`] hides.
const SECRET_PARAMS: &[&str] = &[
    "password",
    "pass",
    "pwd",
    "secret",
    "token",
    "apikey",
    "api_key",
    "sasl_password",
    "sentinel_password",
    "nkey",
    "access_key",
    "secret_key",
];

impl ConnUrl {
    /// Parse `input` (surrounding whitespace ignored).
    pub fn parse(input: &str) -> Result<Self> {
        let raw = input.trim();
        let colon = raw.find(':').ok_or_else(|| Error::url(format!("no scheme in {raw:?}")))?;
        let scheme = &raw[..colon];
        let valid = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | '_'));
        if !valid {
            return Err(Error::url(format!("bad scheme {scheme:?}")));
        }
        let rest = &raw[colon + 1..];
        let (rest, fragment) = match rest.split_once('#') {
            Some((r, f)) => (r, Some(decode(f)?)),
            None => (rest, None),
        };
        let (rest, query) = match rest.split_once('?') {
            Some((r, q)) => (r, Some(q)),
            None => (rest, None),
        };
        let params = match query {
            Some(q) => parse_params(q)?,
            None => Vec::new(),
        };
        let mut url = Self {
            raw: raw.to_owned(),
            scheme: scheme.to_ascii_lowercase(),
            user: None,
            password: None,
            hosts: Vec::new(),
            path: String::new(),
            params,
            fragment,
            has_authority: false,
        };
        let Some(after) = rest.strip_prefix("//") else {
            url.path = decode(rest)?;
            return Ok(url);
        };
        url.has_authority = true;
        let (authority, path) = match after.find('/') {
            Some(i) => (&after[..i], &after[i..]),
            None => (after, ""),
        };
        url.path = decode(path)?;
        // The last `@`: an unencoded `@` in a password still parses.
        let hostlist = match authority.rfind('@') {
            Some(at) => {
                let userinfo = &authority[..at];
                let (user, password) = match userinfo.split_once(':') {
                    Some((u, p)) => (u, Some(p)),
                    None => (userinfo, None),
                };
                url.user = (!user.is_empty()).then(|| decode(user)).transpose()?;
                url.password = password.map(decode).transpose()?;
                &authority[at + 1..]
            },
            None => authority,
        };
        for host in hostlist.split(',').filter(|h| !h.is_empty()) {
            url.hosts.push(parse_host(host)?);
        }
        Ok(url)
    }

    /// The URL as given.
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// The scheme before any `+variant` (`"redis"` for `redis+cluster`).
    pub fn base_scheme(&self) -> &str {
        self.scheme.split('+').next().unwrap_or(&self.scheme)
    }

    /// The `+variant` of the scheme (`"cluster"` for `redis+cluster`).
    pub fn variant(&self) -> Option<&str> {
        self.scheme.split_once('+').map(|(_, v)| v)
    }

    /// The first host (most drivers take one).
    pub fn host(&self) -> Option<&Host> {
        self.hosts.first()
    }

    /// The database: the path's first segment without its `/` (`"app"` for
    /// `postgres://h/app`, `"2"` for `redis://h/2`).
    pub fn database(&self) -> Option<&str> {
        self.path.trim_start_matches('/').split('/').next().filter(|s| !s.is_empty())
    }

    /// The last value of parameter `key` (case-insensitive name).
    pub fn param(&self, key: &str) -> Option<&str> {
        self.params.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    }

    /// Parameter `key` as a boolean (`1`, `true`, `yes`, `on` or present
    /// without a value; `0`, `false`, `no`, `off`).
    pub fn param_bool(&self, key: &str) -> Result<Option<bool>> {
        match self.param(key) {
            None => Ok(None),
            Some(v) => match v.to_ascii_lowercase().as_str() {
                "" | "1" | "true" | "yes" | "on" => Ok(Some(true)),
                "0" | "false" | "no" | "off" => Ok(Some(false)),
                _ => Err(Error::url(format!("{key}={v}: expected true or false"))),
            },
        }
    }

    /// Parameter `key` parsed as `T` (a number, usually).
    pub fn param_parse<T: std::str::FromStr>(&self, key: &str) -> Result<Option<T>> {
        self.param(key)
            .map(|v| v.parse::<T>().map_err(|_| Error::url(format!("{key}={v}: not a valid value"))))
            .transpose()
    }

    /// The URL with its password and secret parameters replaced by `***`,
    /// safe to show and log.
    pub fn redacted(&self) -> String {
        let mut out = format!("{}:", self.scheme);
        if self.has_authority {
            out.push_str("//");
            if let Some(user) = &self.user {
                out.push_str(user);
            }
            if self.password.is_some() {
                out.push_str(":***");
            }
            if self.user.is_some() || self.password.is_some() {
                out.push('@');
            }
            let hosts: Vec<String> = self
                .hosts
                .iter()
                .map(|h| {
                    let name = if h.name.contains(':') { format!("[{}]", h.name) } else { h.name.clone() };
                    match h.port {
                        Some(p) => format!("{name}:{p}"),
                        None => name,
                    }
                })
                .collect();
            out.push_str(&hosts.join(","));
        }
        out.push_str(&self.path);
        for (i, (k, v)) in self.params.iter().enumerate() {
            out.push(if i == 0 { '?' } else { '&' });
            let secret = SECRET_PARAMS.iter().any(|s| k.eq_ignore_ascii_case(s));
            let _ = write!(out, "{k}={}", if secret { "***" } else { v });
        }
        out
    }
}

impl std::fmt::Debug for ConnUrl {
    /// Redacted: passwords never reach logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ConnUrl({})", self.redacted())
    }
}

impl std::str::FromStr for ConnUrl {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

fn parse_host(host: &str) -> Result<Host> {
    let (name, port) = if let Some(v6) = host.strip_prefix('[') {
        let (name, after) = v6.split_once(']').ok_or_else(|| Error::url(format!("unclosed [ in host {host:?}")))?;
        let port = match after {
            "" => None,
            p => Some(p.strip_prefix(':').ok_or_else(|| Error::url(format!("bad host {host:?}")))?),
        };
        (name, port)
    } else {
        match host.rsplit_once(':') {
            Some((n, p)) => (n, Some(p)),
            None => (host, None),
        }
    };
    let port = match port {
        None | Some("") => None,
        Some(p) => Some(p.parse::<u16>().map_err(|_| Error::url(format!("bad port {p:?}")))?),
    };
    Ok(Host { name: decode(name)?, port })
}

fn parse_params(query: &str) -> Result<Vec<(String, String)>> {
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            Ok((decode(k)?, decode(v)?))
        })
        .collect()
}

/// Percent-decode `s` (`+` stays `+`: it is common in passwords).
fn decode(s: &str) -> Result<String> {
    if !s.contains('%') {
        return Ok(s.to_owned());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3).ok_or_else(|| Error::url(format!("bad escape in {s:?}")))?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| Error::url(format!("bad escape %{hex}")))?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::url(format!("{s:?} is not UTF-8 once decoded")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_url() {
        let u = ConnUrl::parse("postgres://al%40x:p%3Ass@db.local:5433/app?sslmode=require&x=1").unwrap();
        assert_eq!(u.scheme, "postgres");
        assert_eq!(u.user.as_deref(), Some("al@x"));
        assert_eq!(u.password.as_deref(), Some("p:ss"));
        assert_eq!(u.hosts, vec![Host { name: "db.local".into(), port: Some(5433) }]);
        assert_eq!(u.database(), Some("app"));
        assert_eq!(u.param("SSLMODE"), Some("require"));
        assert_eq!(u.param_parse::<u32>("x").unwrap(), Some(1));
        assert_eq!(u.redacted(), "postgres://al@x:***@db.local:5433/app?sslmode=require&x=1");
    }

    #[test]
    fn clusters_and_ipv6() {
        let u = ConnUrl::parse("redis+cluster://:secret@h1:7000,h2,[::1]:7002/0").unwrap();
        assert_eq!(u.base_scheme(), "redis");
        assert_eq!(u.variant(), Some("cluster"));
        assert_eq!(u.user, None);
        assert_eq!(u.password.as_deref(), Some("secret"));
        assert_eq!(u.hosts.len(), 3);
        assert_eq!(u.hosts[1], Host { name: "h2".into(), port: None });
        assert_eq!(u.hosts[2].address(6379), "[::1]:7002");
        assert_eq!(u.hosts[1].address(6379), "h2:6379");
        assert_eq!(u.redacted(), "redis+cluster://:***@h1:7000,h2,[::1]:7002/0");
    }

    #[test]
    fn files() {
        let u = ConnUrl::parse("sqlite:data/app.db").unwrap();
        assert!(!u.has_authority);
        assert_eq!(u.path, "data/app.db");
        assert_eq!(ConnUrl::parse("sqlite::memory:").unwrap().path, ":memory:");
        let u = ConnUrl::parse("sqlite:///tmp/a b.db?mode=ro").unwrap();
        assert!(u.has_authority && u.hosts.is_empty());
        assert_eq!(u.path, "/tmp/a b.db");
        assert!(u.param_bool("mode").is_err());
    }

    #[test]
    fn password_with_at() {
        let u = ConnUrl::parse("mysql://root:p@ss@localhost/db").unwrap();
        assert_eq!(u.password.as_deref(), Some("p@ss"));
        assert_eq!(u.host().unwrap().name, "localhost");
    }

    #[test]
    fn errors() {
        assert!(ConnUrl::parse("nocolon").is_err());
        assert!(ConnUrl::parse("1x://h").is_err());
        assert!(ConnUrl::parse("pg://h:99999").is_err());
        assert!(ConnUrl::parse("pg://h/%zz").is_err());
    }
}
