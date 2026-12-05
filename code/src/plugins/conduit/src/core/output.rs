//! What running a statement produces.

use crate::core::Value;

/// One piece of what a statement produced. A statement may produce several
/// (a procedure's result sets, a status after rows); a live subscription
/// keeps producing [`Output::Messages`] until it is stopped.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// Rows: a query's result set, a Redis list or hash, a topic listing.
    Table(Table),
    /// A statement that returned no rows: `"INSERT 3"`, `"OK"`, `"3 rows
    /// affected"`.
    Status(String),
    /// Text to show as is (`INFO`, `EXPLAIN`, a JSON document), with the
    /// filetype that highlights it, if any (`"json"`, `"yaml"`).
    Text { text: String, filetype: Option<String> },
    /// Messages from a broker or a pub/sub channel, shown as they come
    /// (consecutive batches append to the same listing).
    Messages(Vec<Message>),
    /// A server notice or warning that came with the result.
    Notice(String),
}

impl Output {
    /// [`Output::Status`] from anything printable.
    pub fn status(msg: impl Into<String>) -> Self {
        Self::Status(msg.into())
    }

    /// [`Output::Text`] without highlighting.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into(), filetype: None }
    }

    /// [`Output::Text`] highlighted as `filetype`.
    pub fn text_as(text: impl Into<String>, filetype: &str) -> Self {
        Self::Text { text: text.into(), filetype: Some(filetype.to_owned()) }
    }

    /// [`Output::Notice`] from anything printable.
    pub fn notice(msg: impl Into<String>) -> Self {
        Self::Notice(msg.into())
    }
}

impl From<Table> for Output {
    fn from(t: Table) -> Self {
        Self::Table(t)
    }
}

/// A column's name and, when the server says, its type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// The server's name for the type (`"int4"`, `"VARCHAR(20)"`).
    pub type_name: Option<String>,
}

impl Column {
    /// A column with a type.
    pub fn typed(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self { name: name.into(), type_name: Some(type_name.into()) }
    }
}

impl From<&str> for Column {
    fn from(name: &str) -> Self {
        Self { name: name.to_owned(), type_name: None }
    }
}

impl From<String> for Column {
    fn from(name: String) -> Self {
        Self { name, type_name: None }
    }
}

/// Rows of values under named columns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<Column>,
    /// Each as long as `columns`.
    pub rows: Vec<Vec<Value>>,
    /// More rows existed than were fetched ([`crate::core::Exec::max_rows`]).
    pub truncated: bool,
    /// What the table is, when a statement produces several (`"keys"`,
    /// `"partitions"`).
    pub title: Option<String>,
}

impl Table {
    /// An empty table with these columns.
    pub fn new<C: Into<Column>>(columns: impl IntoIterator<Item = C>) -> Self {
        Self { columns: columns.into_iter().map(Into::into).collect(), ..Self::default() }
    }

    /// Titled `title`.
    pub fn titled(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Add a row (padded with nulls or cut to the column count).
    pub fn push(&mut self, mut row: Vec<Value>) {
        row.resize(self.columns.len(), Value::Null);
        self.rows.push(row);
    }

    /// Add a row from anything that converts to values.
    pub fn push_row<V: Into<Value>>(&mut self, row: impl IntoIterator<Item = V>) {
        self.push(row.into_iter().map(Into::into).collect());
    }
}

/// A message read from a broker (a Kafka record, a NATS or MQTT message, a
/// Redis pub/sub message, an AMQP delivery).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    /// Where it came from: topic, channel, subject, queue.
    pub source: String,
    pub partition: Option<i32>,
    pub offset: Option<i64>,
    pub key: Option<Value>,
    pub headers: Vec<(String, Value)>,
    /// Milliseconds since the Unix epoch.
    pub timestamp: Option<i64>,
    pub payload: Value,
}

impl Message {
    /// A message from `source` with `payload` (bytes as text when UTF-8).
    pub fn new(source: impl Into<String>, payload: Vec<u8>) -> Self {
        Self { source: source.into(), payload: Value::from_bytes(payload), ..Self::default() }
    }
}
