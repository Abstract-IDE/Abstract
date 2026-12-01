//! The one error type.

/// What went wrong calling into Neovim.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Neovim rejected the call (its own message: "Invalid buffer id", ...).
    #[error("{0}")]
    Api(String),

    /// A value was not of the type asked for (an option read as a number
    /// that is a string, ...).
    #[error("expected {expected}, got {got}")]
    Type { expected: &'static str, got: &'static str },

    /// The Lua fallback failed.
    #[error("lua: {0}")]
    Lua(#[from] mlua::Error),

    /// A call made with arguments that can't work (an unknown mode, ...).
    #[error("{0}")]
    Invalid(String),
}

impl Error {
    pub fn invalid(msg: impl Into<String>) -> Self {
        Error::Invalid(msg.into())
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
