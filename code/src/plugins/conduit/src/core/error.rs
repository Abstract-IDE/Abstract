//! What a driver reports when something fails.

/// `Result` with Conduit's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A driver's failure. The variant tells the plugin what to do next: a
/// [`Error::Connection`] drops the connection (the next run reconnects), the
/// others leave it open.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The connection URL is malformed or lacks something the driver needs.
    #[error("invalid URL: {0}")]
    Url(String),
    /// Connecting failed, or the connection broke (the plugin reconnects on
    /// the next run).
    #[error("connection: {0}")]
    Connection(String),
    /// The server refused the statement (syntax, permissions, constraint…);
    /// the connection is still usable.
    #[error("{0}")]
    Query(String),
    /// The input could not be understood before it reached the server (an
    /// unknown command, a missing argument).
    #[error("{0}")]
    Parse(String),
    /// Something this driver doesn't do.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// Anything else.
    #[error("{0}")]
    Other(String),
}

impl Error {
    /// [`Error::Url`] from anything printable.
    pub fn url(msg: impl std::fmt::Display) -> Self {
        Self::Url(msg.to_string())
    }

    /// [`Error::Connection`] from anything printable.
    pub fn connection(msg: impl std::fmt::Display) -> Self {
        Self::Connection(msg.to_string())
    }

    /// [`Error::Query`] from anything printable.
    pub fn query(msg: impl std::fmt::Display) -> Self {
        Self::Query(msg.to_string())
    }

    /// [`Error::Parse`] from anything printable.
    pub fn parse(msg: impl std::fmt::Display) -> Self {
        Self::Parse(msg.to_string())
    }

    /// [`Error::Unsupported`] from anything printable.
    pub fn unsupported(msg: impl std::fmt::Display) -> Self {
        Self::Unsupported(msg.to_string())
    }

    /// [`Error::Other`] from anything printable.
    pub fn other(msg: impl std::fmt::Display) -> Self {
        Self::Other(msg.to_string())
    }

    /// Whether the connection should be dropped (and reopened on the next
    /// run).
    pub fn is_connection(&self) -> bool {
        matches!(self, Self::Connection(_))
    }
}
