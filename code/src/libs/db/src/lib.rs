//! SQLite storage shared by Abstract's plugins.
//!
//! Every plugin shares one database file, `abstract.db`, in the directory the
//! editor sets with [`init`]. Nothing touches the disk until a plugin first
//! calls [`global`], so plugins that don't store anything cost nothing.
//!
//! Each plugin owns its tables and versions them on its own with
//! [`Db::migrate`], under a namespace (its name). Prefix table names with that
//! namespace (`seek_history`, not `history`) so plugins never collide.
//!
//! ```ignore
//! let db = wl_db::global()?;
//! db.migrate("seek", &["CREATE TABLE seek_history (query TEXT PRIMARY KEY, used INTEGER NOT NULL)"])?;
//! db.with(|c| c.execute("INSERT OR REPLACE INTO seek_history VALUES (?1, unixepoch())", ["main"]))?;
//! ```
//!
//! The connection is tuned for speed: WAL journaling (readers never wait on a
//! writer), `synchronous = NORMAL` (a crash can lose the last commits, never
//! corrupt the file), temp tables in memory, a 16 MiB page cache and memory
//! mapped reads. Wrap bulk writes in [`Db::transaction`]: one commit instead of
//! one per statement is the biggest speed win SQLite has. Use
//! [`Connection::prepare_cached`] for statements that run often.
//!
//! [`global`] is one connection behind a mutex, which suits the short reads and
//! writes plugins make. A background job that reads a lot can [`Db::open`] its
//! own connection to [`global_path`]: in WAL mode it reads alongside the shared
//! one without blocking it.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

use parking_lot::{Mutex, MutexGuard};
pub use rusqlite::{self, Connection, OptionalExtension, Transaction, params};

/// The file every plugin shares, inside the directory given to [`init`].
pub const FILE_NAME: &str = "abstract.db";

/// How long a statement waits for another connection's write lock before it
/// fails with `SQLITE_BUSY`.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Set once per connection, before anything else runs on it.
const PRAGMAS: &str = "
    PRAGMA journal_mode = WAL;
    PRAGMA synchronous  = NORMAL;
    PRAGMA foreign_keys = ON;
    PRAGMA temp_store   = MEMORY;
    PRAGMA cache_size   = -16384;
    PRAGMA mmap_size    = 268435456;
";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("could not create the database directory {path}: {source}")]
    CreateDir { path: PathBuf, source: std::io::Error },
    #[error("the database is not set up: abstract_db::init was never called")]
    NotInitialized,
    #[error(
        "the database has {namespace} schema version {stored}, but this build only knows {known}: it was written by a newer Abstract"
    )]
    SchemaTooNew { namespace: String, stored: usize, known: usize },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A SQLite connection, safe to share between threads.
pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    /// Open (or create) the database at `path`, creating its directory if needed.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|source| Error::CreateDir { path: dir.to_path_buf(), source })?;
        }
        Self::configure(Connection::open(path)?)
    }

    /// A private database that lives only as long as this value (for tests and scratch work).
    pub fn open_in_memory() -> Result<Self> {
        Self::configure(Connection::open_in_memory()?)
    }

    fn configure(conn: Connection) -> Result<Self> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.execute_batch(PRAGMAS)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS _migrations (
                namespace TEXT PRIMARY KEY,
                version   INTEGER NOT NULL
            ) STRICT",
        )?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Bring `namespace`'s tables up to date. `steps[i]` is the SQL that takes
    /// the schema from version `i` to `i + 1`; only the steps not yet applied
    /// run, all in one transaction. Only ever append to `steps`: editing or
    /// removing a step that already shipped leaves existing databases behind.
    pub fn migrate(&self, namespace: &str, steps: &[&str]) -> Result<()> {
        self.transaction(|tx| {
            let stored = tx
                .query_row("SELECT version FROM _migrations WHERE namespace = ?1", [namespace], |r| r.get::<_, i64>(0))
                .optional()?
                .map_or(0, |v| usize::try_from(v).unwrap_or(0));
            if stored > steps.len() {
                return Err(Error::SchemaTooNew { namespace: namespace.to_string(), stored, known: steps.len() });
            }
            if stored == steps.len() {
                return Ok(());
            }
            for step in &steps[stored..] {
                tx.execute_batch(step)?;
            }
            tx.execute(
                "INSERT INTO _migrations (namespace, version) VALUES (?1, ?2)
                 ON CONFLICT (namespace) DO UPDATE SET version = excluded.version",
                params![namespace, steps.len() as i64],
            )?;
            Ok(())
        })
    }

    /// Run `f` with the connection.
    pub fn with<T, E>(&self, f: impl FnOnce(&Connection) -> Result<T, E>) -> Result<T>
    where
        Error: From<E>,
    {
        Ok(f(&self.conn.lock())?)
    }

    /// Run `f` in a transaction: committed if it returns `Ok`, rolled back otherwise.
    ///
    /// It takes the write lock up front (`BEGIN IMMEDIATE`). A transaction
    /// that reads and only then writes could otherwise fail at the write when
    /// another process (another Neovim) wrote in between, and waiting would
    /// not help it.
    pub fn transaction<T, E>(&self, f: impl FnOnce(&Transaction) -> Result<T, E>) -> Result<T>
    where
        Error: From<E>,
    {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Hold the connection directly, for code that needs more than [`Db::with`] gives.
    /// Other threads wait for it until the guard drops, so keep it short.
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock()
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        // Let SQLite refresh the query planner's statistics, as it recommends before closing.
        let _ = self.conn.get_mut().execute_batch("PRAGMA optimize");
    }
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
static GLOBAL: OnceLock<Db> = OnceLock::new();

/// Set the directory that holds the shared database. Called once by the
/// editor at startup; later calls are ignored. Opens nothing.
pub fn init(dir: impl Into<PathBuf>) {
    let _ = DIR.set(dir.into());
}

/// Where the shared database lives, once [`init`] has run.
pub fn global_path() -> Option<PathBuf> {
    DIR.get().map(|dir| dir.join(FILE_NAME))
}

/// The shared database, opened on first use. A failed open is not
/// remembered: the next call tries again.
pub fn global() -> Result<&'static Db> {
    if let Some(db) = GLOBAL.get() {
        return Ok(db);
    }
    let db = Db::open(global_path().ok_or(Error::NotInitialized)?)?;
    // If another thread opened it first, theirs wins and ours closes.
    Ok(GLOBAL.get_or_init(|| db))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS: &[&str] = &[
        "CREATE TABLE t_items (name TEXT PRIMARY KEY)",
        "ALTER TABLE t_items ADD COLUMN hits INTEGER NOT NULL DEFAULT 0",
    ];

    fn version(db: &Db, namespace: &str) -> i64 {
        db.with(|c| c.query_row("SELECT version FROM _migrations WHERE namespace = ?1", [namespace], |r| r.get(0)))
            .unwrap()
    }

    #[test]
    fn migrations_apply_once_and_resume_from_the_stored_version() {
        let db = Db::open_in_memory().unwrap();
        db.migrate("t", &STEPS[..1]).unwrap();
        assert_eq!(version(&db, "t"), 1);

        // Running again with a new step applies only the new one.
        db.migrate("t", STEPS).unwrap();
        db.migrate("t", STEPS).unwrap();
        assert_eq!(version(&db, "t"), 2);
        db.with(|c| c.execute("INSERT INTO t_items (name, hits) VALUES ('a', 3)", [])).unwrap();
    }

    #[test]
    fn namespaces_are_versioned_separately() {
        let db = Db::open_in_memory().unwrap();
        db.migrate("t", STEPS).unwrap();
        db.migrate("u", &["CREATE TABLE u_items (id INTEGER PRIMARY KEY)"]).unwrap();
        assert_eq!(version(&db, "t"), 2);
        assert_eq!(version(&db, "u"), 1);
    }

    #[test]
    fn a_schema_from_a_newer_build_is_refused() {
        let db = Db::open_in_memory().unwrap();
        db.migrate("t", STEPS).unwrap();
        let err = db.migrate("t", &STEPS[..1]).unwrap_err();
        assert!(matches!(err, Error::SchemaTooNew { stored: 2, known: 1, .. }), "{err}");
    }

    #[test]
    fn a_failed_migration_changes_nothing() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.migrate("t", &[STEPS[0], "NOT SQL"]).is_err());
        let tables: i64 = db
            .with(|c| c.query_row("SELECT count(*) FROM sqlite_master WHERE name = 't_items'", [], |r| r.get(0)))
            .unwrap();
        assert_eq!(tables, 0);
        assert!(db.with(|c| c.query_row("SELECT 1 FROM _migrations", [], |r| r.get::<_, i64>(0))).is_err());
    }

    #[test]
    fn transactions_roll_back_on_error() {
        let db = Db::open_in_memory().unwrap();
        db.migrate("t", STEPS).unwrap();
        let res: Result<()> = db.transaction(|tx| {
            tx.execute("INSERT INTO t_items (name) VALUES ('a')", [])?;
            tx.execute("INSERT INTO t_items (name) VALUES ('a')", [])?; // duplicate key
            Ok::<_, Error>(())
        });
        assert!(res.is_err());
        let n: i64 = db.with(|c| c.query_row("SELECT count(*) FROM t_items", [], |r| r.get(0))).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn files_open_in_wal_mode_and_keep_their_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/abstract.db");
        {
            let db = Db::open(&path).unwrap();
            let mode: String = db.with(|c| c.query_row("PRAGMA journal_mode", [], |r| r.get(0))).unwrap();
            assert_eq!(mode, "wal");
            db.migrate("t", STEPS).unwrap();
            db.with(|c| c.execute("INSERT INTO t_items (name) VALUES ('kept')", [])).unwrap();
        }
        let db = Db::open(&path).unwrap();
        db.migrate("t", STEPS).unwrap();
        let name: String = db.with(|c| c.query_row("SELECT name FROM t_items", [], |r| r.get(0))).unwrap();
        assert_eq!(name, "kept");
    }

    #[test]
    fn a_second_connection_reads_while_the_first_holds_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let writer = Db::open(&path).unwrap();
        writer.migrate("t", STEPS).unwrap();
        let reader = Db::open(&path).unwrap();

        let guard = writer.lock();
        guard.execute_batch("BEGIN IMMEDIATE; INSERT INTO t_items (name) VALUES ('pending')").unwrap();
        let n: i64 = reader.with(|c| c.query_row("SELECT count(*) FROM t_items", [], |r| r.get(0))).unwrap();
        assert_eq!(n, 0, "the reader sees the last commit, without waiting");
        guard.execute_batch("COMMIT").unwrap();
    }
}
