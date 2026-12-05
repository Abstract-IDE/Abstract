//! The SQLite [`Driver`]: opening the file, and the calls the plugin makes.

use crate::core::{
    Completion, ConnUrl, ConnectFuture, Driver, DriverInfo, Error, Exec, Kind, Node, Result, StatementStyle,
    async_trait,
};
use rusqlite::{Connection, OpenFlags};

use crate::drivers::sqlite::{
    exec,
    runner::Runner,
    schema,
    url::{Config, Mode, Target},
};

/// SQLite: `sqlite:path.db`, `sqlite::memory:`.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "SQLite",
    schemes: &["sqlite", "sqlite3"],
    kind: Kind::Sql,
    filetype: "sql",
    statements: StatementStyle::Sql,
    example: "sqlite:path/to/app.db",
    help: "",
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move {
        let config = Config::from_url(&url)?;
        let conn = tokio::task::spawn_blocking(move || open(&config))
            .await
            .map_err(|e| Error::connection(format!("opening the database failed: {e}")))??;
        Ok(Box::new(Sqlite { runner: Runner::new(conn) }) as Box<dyn Driver>)
    })
}

/// Open the database `config` names, and apply its settings.
pub fn open(config: &Config) -> Result<Connection> {
    let mut flags = OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_EXRESCODE;
    flags |= match config.mode {
        Mode::ReadOnly => OpenFlags::SQLITE_OPEN_READ_ONLY,
        Mode::ReadWrite => OpenFlags::SQLITE_OPEN_READ_WRITE,
        Mode::Create => OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    };
    let conn = match &config.target {
        Target::Memory => Connection::open_in_memory_with_flags(flags | OpenFlags::SQLITE_OPEN_CREATE),
        Target::File(path) => {
            if config.mode != Mode::Create && !path.exists() {
                return Err(Error::connection(format!(
                    "{}: no such file (add ?mode=rwc to the URL to create it)",
                    path.display()
                )));
            }
            Connection::open_with_flags(path, flags)
        },
    }
    .map_err(|e| Error::connection(exec::message(&e)))?;
    conn.busy_timeout(config.busy_timeout).map_err(exec::error)?;
    if let Some(on) = config.foreign_keys {
        conn.pragma_update(None, "foreign_keys", on).map_err(exec::error)?;
    }
    // Reading the schema here turns "file is not a database" into a
    // connection error now, not on the first query.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(|e| Error::connection(exec::message(&e)))?;
    Ok(conn)
}

/// An open SQLite database.
pub struct Sqlite {
    runner: Runner,
}

#[async_trait]
impl Driver for Sqlite {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let (sql, max_rows) = (statement.to_owned(), exec.max_rows);
        let output = self.runner.run(move |conn, cancelled| exec::run(conn, &sql, max_rows, cancelled)).await?;
        exec.sink.emit(output);
        Ok(())
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        let path = path.to_vec();
        self.runner.run(move |conn, _| schema::children(conn, &path)).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        self.runner.run(|conn, _| schema::completions(conn)).await
    }
}
