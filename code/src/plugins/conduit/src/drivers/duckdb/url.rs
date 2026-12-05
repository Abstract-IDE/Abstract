//! What a `duckdb:` URL asks for: which file, and how to open it.

use std::path::PathBuf;

use crate::core::{ConnUrl, Error, Result};

/// How to open the database, from a [`ConnUrl`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub target: Target,
    pub mode: Mode,
    /// `threads`: DuckDB's worker threads (its default: one per core).
    pub threads: Option<i64>,
    /// `memory_limit`: DuckDB's `max_memory` (`4GB`, `80%`).
    pub memory_limit: Option<String>,
}

/// Where the database lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Memory,
    File(PathBuf),
}

/// `mode=`, the same values as the SQLite driver's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Read only: other processes may open the file too.
    ReadOnly,
    /// The default: a missing file is an error, so a mistyped path doesn't
    /// silently create a new database.
    ReadWrite,
    /// Create the file when it is missing.
    Create,
}

const PARAMS: &[&str] = &["mode", "threads", "memory_limit"];

impl Config {
    /// Read `url`: `duckdb:data.duckdb`, `duckdb:/abs/data.duckdb`,
    /// `duckdb:///abs/data.duckdb`, `duckdb://rel/data.duckdb`,
    /// `duckdb:~/data.duckdb`, `duckdb::memory:`.
    pub fn from_url(url: &ConnUrl) -> Result<Self> {
        let path = match url.host() {
            Some(host) if url.has_authority => format!("{}{}", host.name, url.path),
            _ => url.path.clone(),
        };
        if path.is_empty() {
            return Err(Error::url("no database file (use duckdb::memory: for an in-memory database)"));
        }
        let mode = match url.param("mode").map(str::to_ascii_lowercase).as_deref() {
            None | Some("rw") => Mode::ReadWrite,
            Some("ro") => Mode::ReadOnly,
            Some("rwc") => Mode::Create,
            Some(m) => return Err(Error::url(format!("mode={m}: expected ro, rw or rwc"))),
        };
        if let Some((k, _)) = url.params.iter().find(|(k, _)| !PARAMS.contains(&k.to_ascii_lowercase().as_str())) {
            return Err(Error::url(format!("unknown parameter {k:?} (known: {})", PARAMS.join(", "))));
        }
        let target = if path == ":memory:" { Target::Memory } else { Target::File(expand_home(&path)) };
        Ok(Self {
            target,
            mode,
            threads: url.param_parse("threads")?,
            memory_limit: url.param("memory_limit").map(str::to_owned),
        })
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
        assert_eq!(cfg("duckdb:a.duckdb").unwrap().target, Target::File("a.duckdb".into()));
        assert_eq!(cfg("duckdb:///abs/a.duckdb").unwrap().target, Target::File("/abs/a.duckdb".into()));
        assert_eq!(cfg("duckdb://rel/a.duckdb").unwrap().target, Target::File("rel/a.duckdb".into()));
        assert_eq!(cfg("duckdb::memory:").unwrap().target, Target::Memory);
        assert!(cfg("duckdb:").is_err());
    }

    #[test]
    fn params() {
        let c = cfg("duckdb:a.duckdb?mode=ro&threads=2&memory_limit=1GB").unwrap();
        assert_eq!((c.mode, c.threads, c.memory_limit.as_deref()), (Mode::ReadOnly, Some(2), Some("1GB")));
        assert_eq!(cfg("duckdb:a.duckdb").unwrap().mode, Mode::ReadWrite);
        assert_eq!(cfg("duckdb:a.duckdb?mode=rwc").unwrap().mode, Mode::Create);
        assert!(cfg("duckdb:a.duckdb?mode=x").is_err());
        assert!(cfg("duckdb:a.duckdb?threads=many").is_err());
        assert!(cfg("duckdb:a.duckdb?foo=1").is_err());
    }
}
