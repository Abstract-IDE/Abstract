//! The schema tree (what the sidebar shows) and completion items.

/// One entry in a connection's tree: a database, a table, a column, a key,
/// a topic… The plugin asks for a node's children with the `id`s of the
/// nodes above it (see [`crate::core::Driver::children`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// What identifies it among its siblings; passed back in the path to
    /// [`crate::core::Driver::children`]. Usually its name.
    pub id: String,
    /// What the tree shows.
    pub label: String,
    pub kind: NodeKind,
    /// Shown dimmed after the label: a column's type, a row or partition
    /// count, a key's type.
    pub detail: Option<String>,
    /// Whether it has children to ask for.
    pub expandable: bool,
    /// What `<CR>` on it runs (`SELECT * FROM t LIMIT 100`, `HGETALL k`,
    /// `consume orders --limit 50`).
    pub query: Option<String>,
    /// More queries, offered in a menu (count, describe, indexes, drop…).
    pub actions: Vec<Action>,
}

impl Node {
    /// A node with no children.
    pub fn leaf(id: impl Into<String>, kind: NodeKind) -> Self {
        let id = id.into();
        Self { label: id.clone(), id, kind, detail: None, expandable: false, query: None, actions: Vec::new() }
    }

    /// A node with children.
    pub fn branch(id: impl Into<String>, kind: NodeKind) -> Self {
        Self { expandable: true, ..Self::leaf(id, kind) }
    }

    /// Shown as `label` (when it differs from the id).
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// With `detail` after the label.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// `<CR>` runs `query`.
    pub fn query(mut self, query: impl Into<String>) -> Self {
        self.query = Some(query.into());
        self
    }

    /// With an action named `label` running `query`.
    pub fn action(mut self, label: impl Into<String>, query: impl Into<String>) -> Self {
        self.actions.push(Action { label: label.into(), query: query.into() });
        self
    }
}

/// A named query offered on a [`Node`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub label: String,
    pub query: String,
}

/// What a [`Node`] is (it picks the node's icon and highlight).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// A group of other nodes ("Tables", "Views", "Consumer groups").
    Folder,
    Database,
    Schema,
    Table,
    View,
    Column,
    Index,
    Constraint,
    Function,
    Procedure,
    Sequence,
    Trigger,
    /// A key in a key-value store.
    Key,
    /// A document collection (MongoDB), an index (Elasticsearch).
    Collection,
    Keyspace,
    Topic,
    Partition,
    ConsumerGroup,
    Queue,
    Exchange,
    /// A stream (Redis, NATS JetStream).
    Stream,
    /// A NATS subject, an MQTT topic filter.
    Subject,
    /// A key-value or object bucket.
    Bucket,
    /// A cluster node, a broker.
    Server,
    /// A fact shown as a node (a version, a setting).
    Info,
}

/// A name the driver offers for completion in query buffers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    /// What is inserted.
    pub label: String,
    pub kind: CompletionKind,
    /// Shown beside it (a column's table and type, a command's syntax).
    pub detail: Option<String>,
}

impl Completion {
    /// A completion without detail.
    pub fn new(label: impl Into<String>, kind: CompletionKind) -> Self {
        Self { label: label.into(), kind, detail: None }
    }

    /// With `detail` beside it.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

/// What a [`Completion`] names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompletionKind {
    Keyword,
    Command,
    Database,
    Schema,
    Table,
    View,
    Column,
    Function,
    Key,
    Collection,
    Topic,
    Queue,
}
