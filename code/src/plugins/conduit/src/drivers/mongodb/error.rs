//! MongoDB errors as Conduit [`Error`]s: server errors with their code
//! name and number, network and selection failures as connection errors.

use crate::core::Error;
use mongodb::error::{ErrorKind, WriteFailure};

/// `e` as a Conduit error.
pub(crate) fn mongo(e: mongodb::error::Error) -> Error {
    match &*e.kind {
        ErrorKind::Command(c) => Error::query(format!("{} ({}): {}", c.code_name, c.code, c.message)),
        ErrorKind::Write(WriteFailure::WriteError(w)) => {
            Error::query(coded(w.code_name.as_deref(), w.code, &w.message))
        },
        ErrorKind::Write(WriteFailure::WriteConcernError(w)) => {
            Error::query(format!("write concern: {} ({}): {}", w.code_name, w.code, w.message))
        },
        ErrorKind::InsertMany(m) => match m.write_errors.as_ref().and_then(|es| es.first()) {
            Some(w) => {
                Error::query(format!("document {}: {}", w.index, coded(w.code_name.as_deref(), w.code, &w.message)))
            },
            None => Error::query(e.kind),
        },
        ErrorKind::Io(_)
        | ErrorKind::ConnectionPoolCleared { .. }
        | ErrorKind::ServerSelection { .. }
        | ErrorKind::DnsResolve { .. }
        | ErrorKind::Authentication { .. }
        | ErrorKind::InvalidTlsConfig { .. }
        | ErrorKind::Shutdown => Error::connection(e.kind),
        ErrorKind::InvalidArgument { message, .. } => Error::parse(message),
        _ => Error::query(e.kind),
    }
}

/// `Name (code): message`, or `message (code n)` when the server sent no
/// code name (write errors usually don't).
fn coded(name: Option<&str>, code: i32, message: &str) -> String {
    match name {
        Some(n) if !n.is_empty() => format!("{n} ({code}): {message}"),
        _ => format!("{message} (code {code})"),
    }
}
