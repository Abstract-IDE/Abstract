//! Connection settings as fields, DBeaver-style (host, port, database,
//! user, password, driver properties; a file path for file databases), and
//! the URL they make — both ways. Each driver's example URL tells its
//! scheme, its default port and whether it takes a host or a file. Pure: no
//! Neovim.

use crate::connections::encode;
use crate::core::{ConnUrl, DriverInfo};

/// What a driver's URLs look like, read from its example URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub scheme: String,
    /// The port its servers listen on by default.
    pub port: Option<u16>,
    /// It opens a file (SQLite, DuckDB), not a server.
    pub file: bool,
    /// The example's database (a placeholder for the field).
    pub database: String,
}

/// `info`'s URL shape.
pub fn template(info: &DriverInfo) -> Template {
    match ConnUrl::parse(info.example) {
        Ok(u) => Template {
            scheme: u.scheme.clone(),
            port: u.host().and_then(|h| h.port),
            file: u.hosts.is_empty(),
            database: if u.hosts.is_empty() { u.path.clone() } else { u.database().unwrap_or("").to_owned() },
        },
        Err(_) => Template {
            scheme: info.schemes.first().copied().unwrap_or("").to_owned(),
            port: None,
            file: false,
            database: String::new(),
        },
    }
}

/// The fields of the form's "by host" mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    /// One host, or several for a cluster (`h1:7000,h2:7001`).
    pub host: String,
    pub port: String,
    pub database: String,
    /// The file, for file databases.
    pub path: String,
    pub user: String,
    pub password: String,
    /// Driver properties: `key=value` pairs, separated by `&` or blanks.
    pub properties: String,
}

/// The URL `fields` make for a driver shaped like `t` (the password left out
/// unless `with_password`).
pub fn build(t: &Template, f: &Fields, with_password: bool) -> String {
    let props: Vec<&str> =
        f.properties.split(['&', ' ', '\t', '\n']).map(str::trim).filter(|p| !p.is_empty()).collect();
    let query = if props.is_empty() { String::new() } else { format!("?{}", props.join("&")) };
    if t.file {
        return format!("{}:{}{query}", t.scheme, f.path.trim());
    }
    let mut out = format!("{}://", t.scheme);
    let user = f.user.trim();
    let password = if with_password { f.password.as_str() } else { "" };
    if !user.is_empty() || !password.is_empty() {
        out.push_str(&encode(user));
        if !password.is_empty() {
            out.push(':');
            out.push_str(&encode(password));
        }
        out.push('@');
    }
    let host = f.host.trim();
    out.push_str(if host.is_empty() { "localhost" } else { host });
    // A port typed in the host (`h:7000`, a cluster's list) wins.
    let port = f.port.trim();
    if !port.is_empty() && !host.contains([':', ',', ']']) {
        out.push(':');
        out.push_str(port);
    }
    let db = f.database.trim().trim_start_matches('/');
    if !db.is_empty() {
        out.push('/');
        out.push_str(db);
    }
    out.push_str(&query);
    out
}

/// The fields an existing URL fills in (`None` when it can't be parsed).
pub fn split(url: &str) -> Option<Fields> {
    let u = ConnUrl::parse(url).ok()?;
    let mut f = Fields {
        user: u.user.clone().unwrap_or_default(),
        password: u.password.clone().unwrap_or_default(),
        properties: u
            .params
            .iter()
            .map(|(k, v)| if v.is_empty() { k.clone() } else { format!("{k}={v}") })
            .collect::<Vec<_>>()
            .join("&"),
        ..Fields::default()
    };
    if u.hosts.is_empty() {
        f.path = u.path.clone();
        return Some(f);
    }
    match u.hosts.as_slice() {
        [h] => {
            f.host = if h.name.contains(':') { format!("[{}]", h.name) } else { h.name.clone() };
            f.port = h.port.map(|p| p.to_string()).unwrap_or_default();
        },
        hosts => {
            f.host = hosts.iter().map(|h| h.address(0).trim_end_matches(":0").to_owned()).collect::<Vec<_>>().join(",");
        },
    }
    f.database = u.path.trim_start_matches('/').to_owned();
    Some(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pg() -> Template {
        Template { scheme: "postgres".into(), port: Some(5432), file: false, database: "app".into() }
    }

    #[test]
    fn fields_make_urls() {
        let f = Fields {
            host: "db.local".into(),
            port: "5433".into(),
            database: "app".into(),
            user: "al@x".into(),
            password: "p:w".into(),
            properties: "sslmode=require  application_name=nv".into(),
            ..Fields::default()
        };
        assert_eq!(
            build(&pg(), &f, true),
            "postgres://al%40x:p%3Aw@db.local:5433/app?sslmode=require&application_name=nv"
        );
        assert_eq!(build(&pg(), &f, false), "postgres://al%40x@db.local:5433/app?sslmode=require&application_name=nv");
        let cluster = Fields { host: "h1:7000,h2:7001".into(), port: "6379".into(), ..Fields::default() };
        let t = Template { scheme: "redis+cluster".into(), port: Some(6379), file: false, database: String::new() };
        assert_eq!(build(&t, &cluster, true), "redis+cluster://h1:7000,h2:7001");
        let file = Template { scheme: "sqlite".into(), port: None, file: true, database: String::new() };
        let f = Fields { path: "/tmp/a.db".into(), properties: "mode=rwc".into(), ..Fields::default() };
        assert_eq!(build(&file, &f, true), "sqlite:/tmp/a.db?mode=rwc");
    }

    #[test]
    fn urls_fill_fields_back() {
        let url = "postgres://al%40x:p%3Aw@db.local:5433/app?sslmode=require";
        let f = split(url).unwrap();
        assert_eq!((f.host.as_str(), f.port.as_str(), f.database.as_str()), ("db.local", "5433", "app"));
        assert_eq!((f.user.as_str(), f.password.as_str()), ("al@x", "p:w"));
        assert_eq!(build(&pg(), &f, true), url);
        let f = split("redis+cluster://:pw@h1:7000,h2/0").unwrap();
        assert_eq!(f.host, "h1:7000,h2");
        assert_eq!(f.database, "0");
        let f = split("sqlite:data/app.db?mode=ro").unwrap();
        assert_eq!((f.path.as_str(), f.properties.as_str()), ("data/app.db", "mode=ro"));
    }
}
