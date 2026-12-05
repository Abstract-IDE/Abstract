//! `tiberius` errors as Conduit's.

use tiberius::error::{Error as TdsError, TokenError};

use crate::core::Error;

/// Severity from which the server closes the connection (fatal errors).
const FATAL_CLASS: u8 = 20;

/// An error from running a statement or reading metadata: the server's
/// errors as [`Error::Query`] (`Msg 208, Level 16, State 1, Line 1: …`, like
/// `sqlcmd`), a broken connection as [`Error::Connection`].
pub fn map(e: TdsError) -> Error {
    match e {
        TdsError::Server(t) if t.class() >= FATAL_CLASS => Error::Connection(server_message(&t)),
        TdsError::Server(t) => Error::Query(server_message(&t)),
        TdsError::Io { .. } | TdsError::Protocol(_) | TdsError::Tls(_) | TdsError::Routing { .. } => {
            Error::connection(e)
        },
        other => Error::query(other),
    }
}

/// An error from connecting: always [`Error::Connection`].
pub fn connect(e: TdsError) -> Error {
    match e {
        TdsError::Server(t) => Error::Connection(server_message(&t)),
        other => Error::connection(other),
    }
}

/// `Msg 208, Level 16, State 1, Procedure p, Line 1: Invalid object name 'x'.`
fn server_message(t: &TokenError) -> String {
    let procedure = if t.procedure().is_empty() { String::new() } else { format!(", Procedure {}", t.procedure()) };
    format!("Msg {}, Level {}, State {}{procedure}, Line {}: {}", t.code(), t.class(), t.state(), t.line(), t.message())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping() {
        let io = TdsError::Io { kind: std::io::ErrorKind::BrokenPipe, message: "gone".into() };
        assert!(map(io).is_connection());
        assert!(map(TdsError::Protocol("desync".into())).is_connection());
        assert!(!map(TdsError::Conversion("x".into())).is_connection());
    }
}
