//! The DuckDB [`Driver`]: opening the database, and the calls the plugin
//! makes.

use crate::core::{
    Completion, ConnUrl, ConnectFuture, Driver, DriverInfo, Error, Exec, Kind, Node, Result, StatementStyle,
    async_trait,
};
use duckdb::{AccessMode, Config as DbConfig, Connection};

use crate::drivers::duckdb::{
    exec,
    runner::Runner,
    schema,
    url::{Config, Mode, Target},
};

/// DuckDB: `duckdb:data.duckdb`, `duckdb::memory:`.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "DuckDB",
    schemes: &["duckdb"],
    kind: Kind::Sql,
    filetype: "sql",
    statements: StatementStyle::Sql,
    example: "duckdb:path/to/data.duckdb",
    help: "",
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move {
        let config = Config::from_url(&url)?;
        let conn = tokio::task::spawn_blocking(move || open(&config))
            .await
            .map_err(|e| Error::connection(format!("opening the database failed: {e}")))??;
        Ok(Box::new(DuckDb { runner: Runner::new(conn) }) as Box<dyn Driver>)
    })
}

/// Open the database `config` names.
pub fn open(config: &Config) -> Result<Connection> {
    let fail = |e: duckdb::Error| Error::connection(exec::message(&e));
    let mut db = DbConfig::default()
        .access_mode(if config.mode == Mode::ReadOnly { AccessMode::ReadOnly } else { AccessMode::ReadWrite })
        .map_err(fail)?;
    if let Some(n) = config.threads {
        db = db.threads(n).map_err(fail)?;
    }
    if let Some(limit) = &config.memory_limit {
        db = db.max_memory(limit).map_err(fail)?;
    }
    match &config.target {
        Target::Memory => Connection::open_in_memory_with_flags(db).map_err(fail),
        Target::File(path) => {
            if config.mode != Mode::Create && !path.exists() {
                return Err(Error::connection(format!(
                    "{}: no such file (add ?mode=rwc to the URL to create it)",
                    path.display()
                )));
            }
            Connection::open_with_flags(path, db).map_err(fail)
        },
    }
}

/// An open DuckDB database.
pub struct DuckDb {
    runner: Runner,
}

#[async_trait]
impl Driver for DuckDb {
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
