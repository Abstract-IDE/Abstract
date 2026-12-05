//! What a `sqlite:` URL asks for: which file, and how to open it.

use std::{path::PathBuf, time::Duration};

use crate::core::{ConnUrl, Error, Result};

/// How to open the database, from a [`ConnUrl`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub target: Target,
    pub mode: Mode,
    /// How long a statement waits for another process's lock before failing
    /// with "database is locked".
    pub busy_timeout: Duration,
    /// `PRAGMA foreign_keys`, when the URL sets it (SQLite's default is off).
    pub foreign_keys: Option<bool>,
}

/// Where the database lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Memory,
    File(PathBuf),
}

/// `mode=`: like SQLite's own URI parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    ReadOnly,
    /// The default: a missing file is an error, so a mistyped path doesn't
    /// silently open a new empty database.
    ReadWrite,
    /// Create the file when it is missing.
    Create,
}

const PARAMS: &str = "mode, busy_timeout, foreign_keys";

impl Config {
    /// Read `url`: `sqlite:app.db`, `sqlite:/abs/app.db`,
    /// `sqlite:///abs/app.db`, `sqlite://rel/app.db`, `sqlite:~/app.db`,
    /// `sqlite::memory:`.
    pub fn from_url(url: &ConnUrl) -> Result<Self> {
        let path = match url.host() {
            // `sqlite://data/app.db`: the "host" is the path's first segment.
            Some(host) if url.has_authority => format!("{}{}", host.name, url.path),
            _ => url.path.clone(),
        };
        let mut mode = Mode::ReadWrite;
        let mut memory = path.is_empty() || path == ":memory:";
        if let Some(m) = url.param("mode") {
            mode = match m.to_ascii_lowercase().as_str() {
                "ro" => Mode::ReadOnly,
                "rw" => Mode::ReadWrite,
                "rwc" => Mode::Create,
                "memory" => {
                    memory = true;
                    Mode::ReadWrite
                },
                _ => return Err(Error::url(format!("mode={m}: expected ro, rw, rwc or memory"))),
            };
        }
        if path.is_empty() && url.param("mode").is_none() {
            return Err(Error::url("no database file (use sqlite::memory: for an in-memory database)"));
        }
        let busy_timeout = Duration::from_millis(url.param_parse::<u64>("busy_timeout")?.unwrap_or(5000));
        let foreign_keys = url.param_bool("foreign_keys")?;
        if let Some((k, _)) = url
            .params
            .iter()
            .find(|(k, _)| !["mode", "busy_timeout", "foreign_keys"].contains(&k.to_ascii_lowercase().as_str()))
        {
            return Err(Error::url(format!("unknown parameter {k:?} (known: {PARAMS})")));
        }
        let target = if memory { Target::Memory } else { Target::File(expand_home(&path)) };
        Ok(Self { target, mode, busy_timeout, foreign_keys })
    }
}

/// `~/x` under `$HOME`; anything else as is (relative paths stay relative to
/// the process's working directory).
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/").or(if path == "~" { Some("") } else { None }), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(url: &str) -> Result<Config> {
        Config::from_url(&ConnUrl::parse(url).unwrap())
    }

    #[test]
    fn paths() {
        assert_eq!(cfg("sqlite:app.db").unwrap().target, Target::File("app.db".into()));
        assert_eq!(cfg("sqlite:/abs/app.db").unwrap().target, Target::File("/abs/app.db".into()));
        assert_eq!(cfg("sqlite:///abs/app.db").unwrap().target, Target::File("/abs/app.db".into()));
        assert_eq!(cfg("sqlite://data/app.db").unwrap().target, Target::File("data/app.db".into()));
        assert_eq!(cfg("sqlite::memory:").unwrap().target, Target::Memory);
        assert_eq!(cfg("sqlite:x.db?mode=memory").unwrap().target, Target::Memory);
        let home = std::env::var("HOME").unwrap();
        assert_eq!(cfg("sqlite:~/a.db").unwrap().target, Target::File(PathBuf::from(home).join("a.db")));
        assert!(cfg("sqlite:").is_err());
    }

    #[test]
    fn params() {
        let c = cfg("sqlite:a.db").unwrap();
        assert_eq!((c.mode, c.busy_timeout, c.foreign_keys), (Mode::ReadWrite, Duration::from_secs(5), None));
        let c = cfg("sqlite:a.db?mode=ro&busy_timeout=100&foreign_keys=on").unwrap();
        assert_eq!((c.mode, c.busy_timeout, c.foreign_keys), (Mode::ReadOnly, Duration::from_millis(100), Some(true)));
        assert_eq!(cfg("sqlite:a.db?mode=rwc").unwrap().mode, Mode::Create);
        assert!(cfg("sqlite:a.db?mode=x").is_err());
        assert!(cfg("sqlite:a.db?busy_timeout=soon").is_err());
        assert!(cfg("sqlite:a.db?cache=shared").is_err());
    }
}
