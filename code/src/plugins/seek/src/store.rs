//! What seek remembers between sessions, in Abstract's shared SQLite database:
//!
//! - **visits**: every file entered in Neovim, with a score that decays (a
//!   visit counts half as much after [`HALF_LIFE`]): frecency.
//! - **picks**: which file was opened for which query, per project root, so
//!   the same query (or the start of it) ranks that file first next time.
//! - **history**: the queries that led somewhere, per mode.
//! - **files**: each project's file list, so the next open shows results at
//!   once while a fresh walk runs.
//!
//! All of it is best effort: when the database can't be opened (or the editor
//! never set it up, as in tests) every call quietly does nothing.
//!
//! Decaying scores are stored as `Σ 2^((tᵢ - EPOCH) / HALF_LIFE)` over the
//! visit times `tᵢ`: a visit is a plain addition, and the score now is that
//! sum divided by `2^((now - EPOCH) / HALF_LIFE)`. Comparing scores needs no
//! division at all.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use wl_db::{Db, OptionalExtension, params};

use crate::config::Walk;
use crate::entry::Mode;

const NAMESPACE: &str = "seek";

/// Append only: see [`Db::migrate`].
const MIGRATIONS: &[&str] = &["
    CREATE TABLE seek_visits (
        path   TEXT PRIMARY KEY,
        weight REAL NOT NULL,
        last   INTEGER NOT NULL
    ) STRICT, WITHOUT ROWID;

    CREATE TABLE seek_picks (
        root   TEXT NOT NULL,
        query  TEXT NOT NULL,
        path   TEXT NOT NULL,
        weight REAL NOT NULL,
        last   INTEGER NOT NULL,
        PRIMARY KEY (root, query, path)
    ) STRICT, WITHOUT ROWID;

    CREATE TABLE seek_history (
        mode  TEXT NOT NULL,
        query TEXT NOT NULL,
        last  INTEGER NOT NULL,
        PRIMARY KEY (mode, query)
    ) STRICT, WITHOUT ROWID;
    CREATE INDEX seek_history_recent ON seek_history (mode, last);

    CREATE TABLE seek_files (
        root    TEXT NOT NULL,
        key     TEXT NOT NULL,
        paths   TEXT NOT NULL,
        updated INTEGER NOT NULL,
        PRIMARY KEY (root, key)
    ) STRICT;
"];

/// A visit's weight halves every two weeks.
const HALF_LIFE: f64 = 14.0 * 24.0 * 3600.0;
/// Scores are relative to this moment (2026-01-01 UTC). Stored sums double
/// every [`HALF_LIFE`], so `f64` (max ≈ 2^1023) has room for ~39 years past
/// it; moving `EPOCH` forward then means rescaling the stored weights.
const EPOCH: f64 = 1_767_225_600.0;
/// Visits and picks this old (≈ 1/400 of their weight left) are forgotten.
const FORGET_AFTER_SECS: i64 = 120 * 24 * 3600;
/// Queries kept per mode.
const HISTORY_SIZE: i64 = 200;
/// Project file lists kept.
const CACHED_ROOTS: i64 = 30;

/// The database, set up for seek; `None` when it is unavailable.
fn db() -> Option<&'static Db> {
    static READY: OnceLock<Option<&'static Db>> = OnceLock::new();
    *READY.get_or_init(|| {
        let db = wl_db::global().ok()?;
        db.migrate(NAMESPACE, MIGRATIONS).ok()?;
        Some(db)
    })
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// The weight of one event at `ms`, relative to [`EPOCH`].
fn weight_at(ms: i64) -> f64 {
    ((ms as f64 / 1000.0 - EPOCH) / HALF_LIFE).exp2()
}

/// `root` as stored: absolute, `/`-separated, no trailing `/`.
fn root_key(root: &Path) -> String {
    let s = root.to_string_lossy().replace('\\', "/");
    match s.trim_end_matches('/') {
        "" => "/".to_string(),
        t => t.to_string(),
    }
}

/// A query as remembered for picks: what it matches, ignoring case and spacing.
pub fn normalize_query(q: &str) -> String {
    q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Identifies the walk options a cached file list was made with.
fn walk_key(w: &Walk) -> String {
    format!("h{}f{}g{}:{}", w.hidden as u8, w.follow as u8, w.gitignore as u8, w.exclude.join("\u{1f}"))
}

// -----------------------------------------------------------------------------
// What the database knows, for ranking
// -----------------------------------------------------------------------------

/// What ranks one project's files: how often and recently each was used, and
/// which were picked for which queries. Scores are on the same (arbitrary)
/// scale, comparable only with each other.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    /// Path relative to the root → decayed visit score.
    pub frecency: HashMap<String, f64>,
    /// (normalized query, path relative to the root, decayed pick score).
    pub picks: Vec<(String, String, f64)>,
}

impl Memory {
    pub fn is_empty(&self) -> bool {
        self.frecency.is_empty() && self.picks.is_empty()
    }
}

// -----------------------------------------------------------------------------
// Public API: the shared database, best effort
// -----------------------------------------------------------------------------

/// Set up the database and drop what is too old to matter. Slow on first use
/// (creates the file): call it off the main thread.
pub fn warm_up() {
    if let Some(db) = db() {
        let _ = prune(db, now_ms());
    }
}

/// A file was entered.
pub fn record_visit(path: &str) {
    if let Some(db) = db() {
        let _ = visit(db, path, now_ms());
    }
}

/// `rel` (relative to `root`) was opened for `query`.
pub fn record_pick(root: &Path, query: &str, rel: &str) {
    if let Some(db) = db() {
        let _ = pick(db, root, query, rel, now_ms());
    }
}

/// `query` led somewhere in `mode`.
pub fn record_query(mode: Mode, query: &str) {
    if let Some(db) = db() {
        let _ = remember_query(db, mode, query, now_ms());
    }
}

/// Past queries for `mode`, newest first.
pub fn history(mode: Mode) -> Vec<String> {
    db().and_then(|db| queries(db, mode).ok()).unwrap_or_default()
}

/// Every file entered, most used (by frecency) first, as `(absolute path, score)`.
pub fn visits() -> Vec<(String, f64)> {
    db().and_then(|db| visited(db, now_ms()).ok()).unwrap_or_default()
}

/// What ranks `root`'s files.
pub fn memory(root: &Path, frecency: bool, learn: bool) -> Memory {
    db().and_then(|db| load_memory(db, root, frecency, learn, now_ms()).ok()).unwrap_or_default()
}

/// `root`'s file list from the last walk with the same options.
pub fn cached_files(root: &Path, walk: &Walk) -> Option<Vec<String>> {
    db().and_then(|db| load_files(db, root, walk).ok().flatten())
}

/// Remember `root`'s file list.
pub fn save_files(root: &Path, walk: &Walk, paths: &[String]) {
    if let Some(db) = db() {
        let _ = store_files(db, root, walk, paths, now_ms());
    }
}

// -----------------------------------------------------------------------------
// The queries, on any database (tests use an in-memory one)
// -----------------------------------------------------------------------------

fn visit(db: &Db, path: &str, now: i64) -> wl_db::Result<()> {
    db.with(|c| {
        c.prepare_cached(
            "INSERT INTO seek_visits (path, weight, last) VALUES (?1, ?2, ?3)
             ON CONFLICT (path) DO UPDATE SET weight = weight + excluded.weight, last = excluded.last",
        )?
        .execute(params![path, weight_at(now), now / 1000])
    })?;
    Ok(())
}

fn pick(db: &Db, root: &Path, query: &str, rel: &str, now: i64) -> wl_db::Result<()> {
    let query = normalize_query(query);
    if query.is_empty() {
        return Ok(());
    }
    db.with(|c| {
        c.prepare_cached(
            "INSERT INTO seek_picks (root, query, path, weight, last) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (root, query, path) DO UPDATE SET weight = weight + excluded.weight, last = excluded.last",
        )?
        .execute(params![root_key(root), query, rel, weight_at(now), now / 1000])
    })?;
    Ok(())
}

fn remember_query(db: &Db, mode: Mode, query: &str, now: i64) -> wl_db::Result<()> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(());
    }
    db.with(|c| {
        c.prepare_cached(
            "INSERT INTO seek_history (mode, query, last) VALUES (?1, ?2, ?3)
             ON CONFLICT (mode, query) DO UPDATE SET last = excluded.last",
        )?
        .execute(params![mode.name(), query, now])
    })?;
    Ok(())
}

fn queries(db: &Db, mode: Mode) -> wl_db::Result<Vec<String>> {
    db.with(|c| {
        c.prepare_cached("SELECT query FROM seek_history WHERE mode = ?1 ORDER BY last DESC LIMIT ?2")?
            .query_map(params![mode.name(), HISTORY_SIZE], |r| r.get(0))?
            .collect()
    })
}

fn visited(db: &Db, now: i64) -> wl_db::Result<Vec<(String, f64)>> {
    let decay = weight_at(now);
    db.with(|c| {
        c.prepare_cached("SELECT path, weight FROM seek_visits ORDER BY weight DESC")?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)? / decay)))?
            .collect()
    })
}

fn load_memory(db: &Db, root: &Path, frecency: bool, learn: bool, now: i64) -> wl_db::Result<Memory> {
    let root = root_key(root);
    let decay = weight_at(now);
    let mut memory = Memory::default();
    db.with(|c| {
        if frecency {
            // Every path under `root/`: a range on the primary key.
            let prefix = if root.ends_with('/') { root.clone() } else { format!("{root}/") };
            let mut upper = prefix.clone();
            upper.pop();
            upper.push('0'); // the character after '/'
            let mut stmt = c.prepare_cached("SELECT path, weight FROM seek_visits WHERE path >= ?1 AND path < ?2")?;
            let rows = stmt.query_map(params![prefix, upper], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))?;
            for row in rows {
                let (path, weight) = row?;
                memory.frecency.insert(path[prefix.len()..].to_string(), weight / decay);
            }
        }
        if learn {
            let mut stmt = c.prepare_cached("SELECT query, path, weight FROM seek_picks WHERE root = ?1")?;
            let rows = stmt.query_map([&root], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, f64>(2)? / decay)))?;
            for row in rows {
                memory.picks.push(row?);
            }
        }
        Ok::<_, wl_db::rusqlite::Error>(())
    })?;
    Ok(memory)
}

fn load_files(db: &Db, root: &Path, walk: &Walk) -> wl_db::Result<Option<Vec<String>>> {
    let paths: Option<String> = db.with(|c| {
        c.prepare_cached("SELECT paths FROM seek_files WHERE root = ?1 AND key = ?2")?
            .query_row(params![root_key(root), walk_key(walk)], |r| r.get(0))
            .optional()
    })?;
    Ok(paths.map(|p| if p.is_empty() { Vec::new() } else { p.split('\n').map(str::to_string).collect() }))
}

fn store_files(db: &Db, root: &Path, walk: &Walk, paths: &[String], now: i64) -> wl_db::Result<()> {
    let joined = paths.join("\n");
    db.with(|c| {
        c.prepare_cached(
            "INSERT INTO seek_files (root, key, paths, updated) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (root, key) DO UPDATE SET paths = excluded.paths, updated = excluded.updated",
        )?
        .execute(params![root_key(root), walk_key(walk), joined, now])
    })?;
    Ok(())
}

fn prune(db: &Db, now: i64) -> wl_db::Result<()> {
    let old = now / 1000 - FORGET_AFTER_SECS;
    db.transaction(|tx| {
        tx.execute("DELETE FROM seek_visits WHERE last < ?1", [old])?;
        tx.execute("DELETE FROM seek_picks WHERE last < ?1", [old])?;
        for mode in Mode::ALL {
            tx.execute(
                "DELETE FROM seek_history WHERE mode = ?1 AND last <
                    (SELECT last FROM seek_history WHERE mode = ?1 ORDER BY last DESC LIMIT 1 OFFSET ?2)",
                params![mode.name(), HISTORY_SIZE - 1],
            )?;
        }
        tx.execute(
            "DELETE FROM seek_files WHERE updated <
                (SELECT updated FROM seek_files ORDER BY updated DESC LIMIT 1 OFFSET ?1)",
            [CACHED_ROOTS - 1],
        )?;
        Ok::<_, wl_db::rusqlite::Error>(())
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const DAY_MS: i64 = 24 * 3600 * 1000;
    const T: i64 = 1_780_000_000_000;

    fn db() -> Db {
        let db = Db::open_in_memory().unwrap();
        db.migrate(NAMESPACE, MIGRATIONS).unwrap();
        db
    }

    #[test]
    fn visited_ranks_by_frecency() {
        let db = db();
        visit(&db, "/p/a", T).unwrap();
        visit(&db, "/p/b", T).unwrap();
        visit(&db, "/p/b", T + 1).unwrap();
        let v = visited(&db, T + 2).unwrap();
        assert_eq!(v.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), vec!["/p/b", "/p/a"]);
        assert!(v[0].1 > v[1].1);
    }

    #[test]
    fn frecency_favours_frequent_and_recent_files_under_the_root() {
        let db = db();
        visit(&db, "/p/a.rs", T).unwrap();
        visit(&db, "/p/a.rs", T + 1).unwrap();
        visit(&db, "/p/src/b.rs", T + 2).unwrap();
        // An old visit counts less than a new one.
        visit(&db, "/p/old.rs", T - 60 * DAY_MS).unwrap();
        // Not under /p (only shares the prefix).
        visit(&db, "/pq/c.rs", T).unwrap();

        let m = load_memory(&db, &PathBuf::from("/p/"), true, true, T).unwrap();
        assert_eq!(m.frecency.len(), 3);
        assert!((m.frecency["a.rs"] - 2.0 * m.frecency["src/b.rs"]).abs() < 1e-6);
        assert!((m.frecency["src/b.rs"] - 1.0).abs() < 1e-3, "one visit now scores 1");
        assert!(m.frecency["old.rs"] < 0.1);
        // Two weeks later everything is worth half.
        let later = load_memory(&db, &PathBuf::from("/p"), true, false, T + 14 * DAY_MS).unwrap();
        assert!((later.frecency["src/b.rs"] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn picks_are_per_root_and_normalized() {
        let db = db();
        let root = PathBuf::from("/p");
        pick(&db, &root, "  Main  RS ", "src/main.rs", T).unwrap();
        pick(&db, &root, "main rs", "src/main.rs", T).unwrap();
        pick(&db, &root, "   ", "ignored.rs", T).unwrap();
        pick(&db, &PathBuf::from("/q"), "main", "other.rs", T).unwrap();
        let m = load_memory(&db, &root, false, true, T).unwrap();
        assert!(m.frecency.is_empty());
        assert_eq!(m.picks.len(), 1);
        let (q, p, s) = &m.picks[0];
        assert_eq!((q.as_str(), p.as_str()), ("main rs", "src/main.rs"));
        assert!((s - 2.0).abs() < 1e-3);
    }

    #[test]
    fn history_is_per_mode_newest_first_without_duplicates() {
        let db = db();
        remember_query(&db, Mode::Grep, "foo", T).unwrap();
        remember_query(&db, Mode::Grep, "bar", T + 1).unwrap();
        remember_query(&db, Mode::Grep, " foo ", T + 2).unwrap();
        remember_query(&db, Mode::Files, "main", T).unwrap();
        remember_query(&db, Mode::Files, "", T).unwrap();
        assert_eq!(queries(&db, Mode::Grep).unwrap(), vec!["foo", "bar"]);
        assert_eq!(queries(&db, Mode::Files).unwrap(), vec!["main"]);
    }

    #[test]
    fn file_lists_are_cached_per_root_and_walk_options() {
        let db = db();
        let root = PathBuf::from("/p");
        let walk = Walk::default();
        let hidden = Walk { hidden: true, ..Walk::default() };
        assert_eq!(load_files(&db, &root, &walk).unwrap(), None);
        store_files(&db, &root, &walk, &["a".into(), "b/c".into()], T).unwrap();
        store_files(&db, &root, &hidden, &[], T).unwrap();
        assert_eq!(load_files(&db, &root, &walk).unwrap(), Some(vec!["a".to_string(), "b/c".to_string()]));
        assert_eq!(load_files(&db, &root, &hidden).unwrap(), Some(vec![]));
        assert_eq!(load_files(&db, &PathBuf::from("/q"), &walk).unwrap(), None);
    }

    #[test]
    fn pruning_forgets_old_entries_and_caps_history() {
        let db = db();
        visit(&db, "/p/old", T - 200 * DAY_MS).unwrap();
        visit(&db, "/p/new", T).unwrap();
        for i in 0..HISTORY_SIZE + 5 {
            remember_query(&db, Mode::Files, &format!("q{i}"), T + i).unwrap();
        }
        for i in 0..CACHED_ROOTS + 2 {
            store_files(&db, &PathBuf::from(format!("/r{i}")), &Walk::default(), &[], T + i).unwrap();
        }
        prune(&db, T).unwrap();
        let m = load_memory(&db, &PathBuf::from("/p"), true, false, T).unwrap();
        assert_eq!(m.frecency.keys().collect::<Vec<_>>(), vec!["new"]);
        let h = queries(&db, Mode::Files).unwrap();
        assert_eq!(h.len() as i64, HISTORY_SIZE);
        assert_eq!(h[0], format!("q{}", HISTORY_SIZE + 4));
        let roots: i64 = db.with(|c| c.query_row("SELECT count(*) FROM seek_files", [], |r| r.get(0))).unwrap();
        assert_eq!(roots, CACHED_ROOTS);
        assert!(load_files(&db, &PathBuf::from("/r0"), &Walk::default()).unwrap().is_none());
    }
}
