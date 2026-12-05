//! The interface every driver implements, and how a driver describes itself.

use std::{future::Future, pin::Pin};

use async_trait::async_trait;

use crate::core::{Completion, ConnUrl, Node, Result, Sink};

/// An open connection to one server (or cluster).
///
/// The plugin calls it from a multi-threaded tokio runtime, possibly several
/// calls at once (a query while the sidebar lists tables): serialize inside
/// when the client needs it. A call may be cancelled by dropping its future
/// (the user stopped the run), so never leave the connection half-way
/// through a protocol exchange in a way the next call can't recover from.
#[async_trait]
pub trait Driver: Send + Sync {
    /// Run ONE statement or command (the plugin splits a buffer or selection
    /// with the driver's [`StatementStyle`] and calls this once per
    /// statement, in order). The text has no trailing `;` or blank lines.
    ///
    /// Send what it produces to `exec.sink`: usually one [`crate::core::Output`]; a
    /// live subscription (consume, subscribe, tail) emits
    /// [`crate::core::Output::Messages`] as they arrive and returns when
    /// [`Sink::emit`] returns `false` or the run is dropped. Return `Ok(())`
    /// when it is done, or the error that stopped it.
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()>;

    /// The children of the node at `path` (the `id`s from a root down),
    /// `&[]` for the roots: databases or schemas, then tables, then columns…;
    /// keys, topics, queues for brokers. Each expandable node is asked for
    /// when the user opens it, so fetch one level at a time.
    async fn children(&self, path: &[String]) -> Result<Vec<Node>>;

    /// Names to complete in query buffers (tables, columns, commands, keys…).
    /// Called once per connection and cached by the plugin until refreshed.
    async fn completions(&self) -> Result<Vec<Completion>> {
        Ok(Vec::new())
    }

    /// Close the connection gracefully (the plugin drops it afterwards).
    async fn close(&self) -> Result<()> {
        Ok(())
    }
}

/// How a statement runs.
#[derive(Clone, Debug)]
pub struct Exec {
    /// Where the outputs go.
    pub sink: Sink,
    /// The most rows (or messages, for a bounded read) a result keeps; past
    /// it, stop fetching and mark the table [`crate::core::Table::truncated`].
    pub max_rows: usize,
}

impl Exec {
    /// The default row limit.
    pub const MAX_ROWS: usize = 1000;

    /// Outputs to `sink`, at most [`Exec::MAX_ROWS`] rows.
    pub fn new(sink: Sink) -> Self {
        Self { sink, max_rows: Self::MAX_ROWS }
    }
}

/// What connecting returns.
pub type ConnectFuture = Pin<Box<dyn Future<Output = Result<Box<dyn Driver>>> + Send>>;

/// A driver's description: which URLs it takes, how its query buffers look,
/// and how to connect. Each driver module exports one as a
/// `const`.
#[derive(Clone, Copy)]
pub struct DriverInfo {
    /// The name shown to users (`"PostgreSQL"`).
    pub name: &'static str,
    /// The URL schemes it takes, lowercase, without `:` (`["postgres",
    /// "postgresql"]`). A `+variant` is part of the scheme
    /// (`"redis+cluster"`).
    pub schemes: &'static [&'static str],
    pub kind: Kind,
    /// The filetype of its query buffers (`"sql"`, `"redis"`, `"kafka"`).
    pub filetype: &'static str,
    pub statements: StatementStyle,
    /// An example URL, shown when adding a connection.
    pub example: &'static str,
    /// Its command reference (plain text, one command per line with its
    /// syntax), shown by `:DB help`. Empty for plain SQL.
    pub help: &'static str,
    /// Connect to `url` (its scheme is one of `schemes`).
    pub connect: fn(ConnUrl) -> ConnectFuture,
}

impl std::fmt::Debug for DriverInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriverInfo")
            .field("name", &self.name)
            .field("schemes", &self.schemes)
            .finish_non_exhaustive()
    }
}

/// What kind of server a driver talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A relational / SQL database.
    Sql,
    /// A key-value store (Redis).
    KeyValue,
    /// A document or search store (MongoDB, Elasticsearch).
    Document,
    /// A wide-column store (Cassandra).
    WideColumn,
    /// A message broker or streaming platform (Kafka, NATS, RabbitMQ, MQTT).
    Broker,
}

/// How a buffer of input splits into statements (for running the one under
/// the cursor, or each in a selection). See [`crate::core::split`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatementStyle {
    /// SQL: statements end at `;` outside quotes, comments and
    /// dollar-quoted bodies.
    Sql,
    /// One command per line (Redis, Kafka, NATS…). Blank lines and lines
    /// starting with `#` or `//` are skipped; a line ending in `\` continues
    /// on the next.
    Line,
    /// Statements are separated by blank lines (MongoDB shell calls,
    /// Elasticsearch requests with a JSON body).
    Paragraph,
}
