//! `mysql_async` errors as Conduit's.

use mysql_async::{DriverError, Error as MyError};

use crate::core::Error;

/// Server errors that mean the session is gone: shutdown in progress, the
/// connection was killed, closed for inactivity.
const DEAD_SESSION: &[u16] = &[1053, 1927, 4031];

/// An error from running a statement or reading metadata: the server's
/// errors as [`Error::Query`] (`ERROR 1146 (42S02): …`, like the `mysql`
/// client), a broken connection as [`Error::Connection`].
pub fn map(e: MyError) -> Error {
    match e {
        MyError::Server(s) if DEAD_SESSION.contains(&s.code) => Error::connection(s.message),
        MyError::Server(s) => Error::Query(format!("ERROR {} ({}): {}", s.code, s.state, s.message)),
        MyError::Io(e) => Error::connection(e),
        MyError::Driver(
            d @ (DriverError::ConnectionClosed
            | DriverError::PacketOutOfOrder
            | DriverError::UnexpectedPacket { .. }
            | DriverError::PoolDisconnected
            | DriverError::PacketTooLarge
            | DriverError::BadCompressedPacketHeader),
        ) => Error::connection(d),
        MyError::Driver(d) => Error::query(d),
        MyError::Url(e) => Error::url(e),
        MyError::Other(e) => Error::other(e),
    }
}

/// An error from connecting: always [`Error::Connection`] (with the server's
/// code for refusals such as a bad password).
pub fn connect(e: MyError) -> Error {
    match e {
        MyError::Server(s) => Error::Connection(format!("ERROR {} ({}): {}", s.code, s.state, s.message)),
        MyError::Url(e) => Error::url(e),
        other => Error::connection(other),
    }
}

#[cfg(test)]
mod tests {
    use mysql_async::ServerError;

    use super::*;

    fn server(code: u16) -> MyError {
        MyError::Server(ServerError { code, message: "boom".into(), state: "42S02".into() })
    }

    #[test]
    fn mapping() {
        assert_eq!(map(server(1146)).to_string(), "ERROR 1146 (42S02): boom");
        assert!(!map(server(1146)).is_connection());
        assert!(map(server(1927)).is_connection());
        assert!(map(MyError::Driver(DriverError::ConnectionClosed)).is_connection());
        assert!(!map(MyError::Driver(DriverError::MixedParams)).is_connection());
        assert!(connect(server(1045)).is_connection());
    }
}
