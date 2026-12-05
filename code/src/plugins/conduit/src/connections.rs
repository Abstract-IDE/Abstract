//! The connections Conduit knows: the config's, `g:dbs` (vim-dadbod-ui's
//! variable), the ones saved with `:Conduit add` (in Abstract's shared
//! SQLite file) and `$DATABASE_URL`; and what `:DB` and `b:db` name a
//! connection by (a name or a URL).

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;

use wl_nvim::Buffer;

pub use crate::config::ConnType;
use crate::drivers;
use crate::state::{invalid, with_config};

thread_local! {
    /// Passwords asked for this session (connections that don't save
    /// theirs), by connection name.
    static PASSWORDS: ManuallyDrop<RefCell<HashMap<String, String>>> = ManuallyDrop::new(RefCell::new(HashMap::new()));
}

/// Where a connection comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Config,
    /// `g:dbs`.
    Global,
    /// Saved with `:Conduit add` (deletable).
    Saved,
    /// `$DATABASE_URL`.
    Env,
    /// A URL used directly (`:DB postgres://…`), not a named connection.
    Url,
}

/// A connection: its name and URL as configured (`$VAR`s not expanded yet).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub name: String,
    pub url: String,
    pub origin: Origin,
    pub kind: ConnType,
    /// The password isn't saved: it is asked for on first use in a session.
    pub ask_password: bool,
}

impl Connection {
    /// A connection of no particular type that saves its password.
    pub fn new(name: impl Into<String>, url: impl Into<String>, origin: Origin) -> Self {
        Self { name: name.into(), url: url.into(), origin, kind: ConnType::None, ask_password: false }
    }

    fn from_config(c: crate::config::Connection, origin: Origin) -> Self {
        Self { name: c.name, url: c.url, origin, kind: c.kind, ask_password: c.ask_password }
    }

    /// The URL the driver gets: `$VAR`s expanded, and the password asked for
    /// (once a session) when the connection doesn't save it. Main loop only:
    /// it may prompt.
    pub fn resolved_url(&self) -> String {
        let url = expand_env(&self.url);
        if self.ask_password && !has_password(&url) && password_of(&self.name).is_none() {
            let prompt = format!("Password for {}: ", self.name);
            if let Ok(pw) = wl_nvim::vimscript::call::<String>("inputsecret", (prompt,))
                && !pw.is_empty()
            {
                PASSWORDS.with(|p| p.borrow_mut().insert(self.name.clone(), pw));
            }
        }
        self.url_now()
    }

    /// The URL as it stands, never asking: with the password given this
    /// session, if any (for showing it, and finding its open connection).
    pub fn url_now(&self) -> String {
        let url = expand_env(&self.url);
        match password_of(&self.name).filter(|_| self.ask_password && !has_password(&url)) {
            Some(pw) => with_password(&url, &pw),
            None => url,
        }
    }

    /// The URL with its password hidden.
    pub fn display_url(&self) -> String {
        crate::core::ConnUrl::parse(&self.url_now()).map_or_else(|_| self.url.clone(), |u| u.redacted())
    }

    /// The name of the driver for it, if any.
    pub fn driver_name(&self) -> Option<&'static str> {
        drivers::for_url(&self.url_now()).map(|(_, d)| d.name)
    }
}

/// The password given for connection `name` this session.
fn password_of(name: &str) -> Option<String> {
    PASSWORDS.with(|p| p.borrow().get(name).cloned())
}

/// Keep `password` for connection `name` this session (typed into the
/// settings form: not asked again).
pub fn remember_password(name: &str, password: &str) {
    PASSWORDS.with(|p| p.borrow_mut().insert(name.to_owned(), password.to_owned()));
}

/// Forget the password given for `name` (a wrong one: asked again).
pub fn forget_password(name: &str) {
    PASSWORDS.with(|p| p.borrow_mut().remove(name));
}

fn has_password(url: &str) -> bool {
    crate::core::ConnUrl::parse(url).is_ok_and(|u| u.password.is_some())
}

/// `url` with `password` in its user info (percent-encoded).
pub fn with_password(url: &str, password: &str) -> String {
    let Some(i) = url.find("://") else { return url.to_owned() };
    let (head, rest) = url.split_at(i + 3);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let pw = encode(password);
    let authority = match authority.rfind('@') {
        Some(at) => {
            let user = authority[..at].split(':').next().unwrap_or("");
            format!("{user}:{pw}{}", &authority[at..])
        },
        None => format!(":{pw}@{authority}"),
    };
    format!("{head}{authority}{tail}")
}

/// Percent-encode what can't stand in a URL's user info.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Every known connection, in order: the config's, `g:dbs`, saved,
/// `$DATABASE_URL`. A name met again later is skipped.
pub fn all() -> Vec<Connection> {
    let mut out: Vec<Connection> =
        with_config(|c| c.connections.iter().cloned().map(|c| Connection::from_config(c, Origin::Config)).collect());
    out.extend(global());
    out.extend(saved().unwrap_or_default());
    if with_config(|c| c.database_url_env)
        && let Ok(url) = std::env::var("DATABASE_URL")
        && !url.is_empty()
    {
        out.push(Connection::new("DATABASE_URL", "$DATABASE_URL", Origin::Env));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|c| seen.insert(c.name.clone()));
    out
}

/// The connection named `name`.
pub fn find(name: &str) -> Option<Connection> {
    all().into_iter().find(|c| c.name == name)
}

/// What `spec` names: a connection's name, a URL (`postgres://…`), or
/// `$VAR` holding one.
pub fn resolve(spec: &str) -> Option<Connection> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    if let Some(c) = find(spec) {
        return Some(c);
    }
    let expanded = expand_env(spec);
    drivers::is_url(&expanded).then(|| Connection::new(short_name(&expanded), spec, Origin::Url))
}

/// The connection a buffer runs against: `b:db`, else `t:db`, else `g:db`
/// (vim-dadbod's variables; each a name or a URL).
pub fn of_buffer(buf: Buffer) -> Option<Connection> {
    let spec = buf
        .var::<String>("db")
        .ok()
        .or_else(|| wl_nvim::vimscript::eval::<String>("get(t:, 'db', '')").ok().filter(|s| !s.is_empty()))
        .or_else(|| wl_nvim::editor::var::<String>("db").ok())?;
    resolve(&spec)
}

/// A short name for a URL used directly: its host and database.
fn short_name(url: &str) -> String {
    match crate::core::ConnUrl::parse(url) {
        Ok(u) => {
            let host = u.host().map(|h| h.name.clone());
            let db = u.database().map(str::to_owned).or_else(|| (!u.path.is_empty()).then(|| u.path.clone()));
            match (host, db) {
                (Some(h), Some(d)) => format!("{h}/{d}"),
                (Some(h), None) => h,
                (None, Some(d)) => d,
                (None, None) => u.scheme.clone(),
            }
        },
        Err(_) => url.to_owned(),
    }
}

/// `g:dbs`: `{ name = url }` or `{ { name = .., url = .. } }`.
fn global() -> Vec<Connection> {
    let Ok(lua) = wp_ui::lua::lua() else { return Vec::new() };
    let Ok(dbs) = lua.load("return vim.g.dbs").eval::<Option<mlua::Table>>() else { return Vec::new() };
    let Some(dbs) = dbs else { return Vec::new() };
    crate::config::parse_connections(&dbs)
        .into_iter()
        .map(|c| Connection::from_config(c, Origin::Global))
        .collect()
}

const MIGRATIONS: &[&str] = &[
    "CREATE TABLE conduit_connections (
        name    TEXT PRIMARY KEY,
        url     TEXT NOT NULL,
        created INTEGER NOT NULL DEFAULT (unixepoch())
    )",
    "ALTER TABLE conduit_connections ADD COLUMN kind TEXT NOT NULL DEFAULT '';
     ALTER TABLE conduit_connections ADD COLUMN ask_password INTEGER NOT NULL DEFAULT 0;",
];

fn db() -> wp_ui::Result<&'static wl_db::Db> {
    let db = wl_db::global().map_err(invalid)?;
    db.migrate("conduit", MIGRATIONS).map_err(invalid)?;
    Ok(db)
}

/// The saved connections, by name.
pub fn saved() -> wp_ui::Result<Vec<Connection>> {
    db()?
        .with(|c| {
            let mut stmt =
                c.prepare_cached("SELECT name, url, kind, ask_password FROM conduit_connections ORDER BY name")?;
            let rows = stmt.query_map([], |r| {
                Ok(Connection {
                    name: r.get(0)?,
                    url: r.get(1)?,
                    origin: Origin::Saved,
                    kind: ConnType::parse(&r.get::<_, String>(2)?),
                    ask_password: r.get(3)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
        .map_err(invalid)
}

/// Save `url` as `name` (replacing a saved one of that name), of type
/// `kind`; `ask_password`: its password isn't saved (the URL should hold
/// none).
pub fn save(name: &str, url: &str, kind: ConnType, ask_password: bool) -> wp_ui::Result<()> {
    if name.trim().is_empty() {
        return Err(invalid("a connection needs a name"));
    }
    if !drivers::is_url(&expand_env(url)) {
        return Err(invalid(format!("\"{url}\" is not a URL Conduit has a driver for")));
    }
    db()?
        .with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO conduit_connections (name, url, kind, ask_password) VALUES (?1, ?2, ?3, ?4)",
                wl_db::params![name.trim(), url.trim(), kind.as_str(), ask_password],
            )
        })
        .map_err(invalid)?;
    Ok(())
}

/// Delete the saved connection `name`; `false` when there was none.
pub fn delete(name: &str) -> wp_ui::Result<bool> {
    let n = db()?
        .with(|c| c.execute("DELETE FROM conduit_connections WHERE name = ?1", [name]))
        .map_err(invalid)?;
    Ok(n > 0)
}

/// `s` with `$VAR` and `${VAR}` replaced by the environment's values (unset
/// ones stay as written).
pub fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let (name, len) = if let Some(braced) = after.strip_prefix('{') {
            match braced.find('}') {
                Some(end) => (&braced[..end], end + 2),
                None => ("", 0),
            }
        } else {
            let end = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len());
            (&after[..end], end)
        };
        let valid = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
        match std::env::var(name).ok().filter(|_| valid) {
            Some(v) => {
                out.push_str(&v);
                rest = &after[len..];
            },
            None => {
                out.push('$');
                rest = after;
            },
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_expansion() {
        // SAFETY: tests in this module don't read the environment concurrently.
        unsafe { std::env::set_var("CONDUIT_T_HOST", "db.local") };
        assert_eq!(expand_env("pg://$CONDUIT_T_HOST/x"), "pg://db.local/x");
        assert_eq!(expand_env("pg://${CONDUIT_T_HOST}:5432"), "pg://db.local:5432");
        assert_eq!(expand_env("pa$$word $CONDUIT_T_UNSET ${x"), "pa$$word $CONDUIT_T_UNSET ${x");
        assert_eq!(expand_env("$1 cost"), "$1 cost");
    }

    #[test]
    fn passwords_go_in_the_user_info() {
        assert_eq!(with_password("pg://al@h:5432/db", "p@s s"), "pg://al:p%40s%20s@h:5432/db");
        assert_eq!(with_password("pg://al:old@h/db?x=1", "new"), "pg://al:new@h/db?x=1");
        assert_eq!(with_password("redis://h:6379/0", "pw"), "redis://:pw@h:6379/0");
        assert_eq!(with_password("sqlite:a.db", "pw"), "sqlite:a.db");
    }
}
