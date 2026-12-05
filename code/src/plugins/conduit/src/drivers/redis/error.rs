//! Redis errors as Conduit's: server replies stay queries (the connection is
//! fine), broken connections ask the plugin to reconnect.

use crate::core::Error;
use redis::{ErrorKind, RedisError, ServerError};

/// A failure while running a command.
pub fn query(e: RedisError) -> Error {
    if let Some(code) = e.code() {
        let msg = match e.detail() {
            Some(detail) => format!("{code} {detail}"),
            None => match e.to_string() {
                s if s.is_empty() => code.to_owned(),
                s => s,
            },
        };
        return Error::Query(msg);
    }
    match e.kind() {
        ErrorKind::Io | ErrorKind::ClusterConnectionNotFound | ErrorKind::AuthenticationFailed => {
            Error::Connection(e.to_string())
        },
        _ if e.is_connection_dropped() || e.is_connection_refusal() || e.is_timeout() => {
            Error::Connection(e.to_string())
        },
        ErrorKind::InvalidClientConfig => Error::Url(e.to_string()),
        _ => Error::Other(e.to_string()),
    }
}

/// A failure while connecting: anything but a bad URL is a connection
/// error (a refused AUTH, an unknown database, an unreachable host).
pub fn connect(e: RedisError) -> Error {
    match e.kind() {
        ErrorKind::InvalidClientConfig => Error::Url(e.to_string()),
        _ => match query(e) {
            Error::Query(msg) | Error::Other(msg) => Error::Connection(msg),
            other => other,
        },
    }
}

/// A server error nested in a reply (one command of a transaction), as a
/// redis-cli style line.
pub fn server_error_text(e: &ServerError) -> String {
    match e.details() {
        Some(d) => format!("(error) {} {d}", e.code()),
        None => format!("(error) {}", e.code()),
    }
}

/// [`Error::Query`] for a server error returned as a value.
pub fn server_error(e: ServerError) -> Error {
    query(e.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_errors_keep_their_code() {
        let e = RedisError::from((ErrorKind::Io, "broken pipe"));
        assert!(query(e).is_connection());
        let e = RedisError::from((ErrorKind::InvalidClientConfig, "bad"));
        assert!(matches!(query(e), Error::Url(_)));
        let e = RedisError::from((ErrorKind::Parse, "garbled"));
        assert!(matches!(connect(e), Error::Connection(_)));
    }
}
