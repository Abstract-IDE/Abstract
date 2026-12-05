//! The connection: a MongoDB client and the current database (`use`).

use std::{sync::Mutex, time::Duration};

use crate::core::{Completion, ConnUrl, ConnectFuture, Driver, Error, Exec, Node, Result, async_trait};
use mongodb::{Client, Database, bson::doc, error::ErrorKind, options::ClientOptions};

use crate::drivers::mongodb::{command, error};

/// The database a connection starts in when its URL names none (as mongosh).
const DEFAULT_DB: &str = "test";

/// A connection to a MongoDB deployment.
pub(crate) struct Mongo {
    pub(crate) client: Client,
    /// The current database, changed by `use`.
    current: Mutex<String>,
}

/// Connect to `url` (`mongodb://` or `mongodb+srv://`), checking the
/// deployment answers a `ping`.
pub(crate) fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move {
        let driver: Box<dyn Driver> = Box::new(Mongo::connect(&url).await?);
        Ok(driver)
    })
}

impl Mongo {
    async fn connect(url: &ConnUrl) -> Result<Self> {
        // The driver parses its own URL format (SRV, options, auth sources).
        let mut opts = ClientOptions::parse(url.as_str()).await.map_err(|e| match *e.kind {
            // `mongodb+srv` looks its hosts up in DNS.
            ErrorKind::DnsResolve { .. } | ErrorKind::Io(_) => Error::connection(e.kind),
            _ => Error::url(e.kind),
        })?;
        opts.app_name.get_or_insert_with(|| "conduit".to_owned());
        opts.server_selection_timeout.get_or_insert(Duration::from_secs(10));
        opts.connect_timeout.get_or_insert(Duration::from_secs(10));
        let current = opts.default_database.clone().unwrap_or_else(|| DEFAULT_DB.to_owned());
        let client = Client::with_options(opts).map_err(|e| Error::url(e.kind))?;
        client.database("admin").run_command(doc! { "ping": 1 }).await.map_err(|e| match error::mongo(e) {
            Error::Query(m) | Error::Other(m) => Error::Connection(m),
            other => other,
        })?;
        Ok(Self { client, current: Mutex::new(current) })
    }

    /// The current database's name.
    pub(crate) fn current(&self) -> String {
        self.current.lock().map(|c| c.clone()).unwrap_or_else(|p| p.into_inner().clone())
    }

    /// Make `name` the current database.
    pub(crate) fn set_current(&self, name: &str) {
        match self.current.lock() {
            Ok(mut c) => *c = name.to_owned(),
            Err(p) => *p.into_inner() = name.to_owned(),
        }
    }

    /// The database a command names, or the current one.
    pub(crate) fn db(&self, target: &command::Target) -> Database {
        match target {
            command::Target::Current => self.client.database(&self.current()),
            command::Target::Named(name) => self.client.database(name),
        }
    }
}

#[async_trait]
impl Driver for Mongo {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let commands = command::commands(statement)?;
        if commands.is_empty() {
            return Err(Error::parse("nothing to run"));
        }
        for cmd in commands {
            self.run(cmd, exec).await?;
        }
        Ok(())
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        self.tree(path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        self.complete().await
    }

    async fn close(&self) -> Result<()> {
        self.client.clone().shutdown().immediate(true).await;
        Ok(())
    }
}
