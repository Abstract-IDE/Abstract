//! Kafka error codes as Conduit errors, named the way Kafka names them
//! (`UNKNOWN_TOPIC_OR_PARTITION`).

use crate::core::Error;
use kafka_protocol::{ResponseError, protocol::StrBytes};

pub(crate) const OFFSET_OUT_OF_RANGE: i16 = 1;
pub(crate) const LEADER_NOT_AVAILABLE: i16 = 5;
pub(crate) const NOT_LEADER_OR_FOLLOWER: i16 = 6;
pub(crate) const COORDINATOR_LOAD_IN_PROGRESS: i16 = 14;
pub(crate) const COORDINATOR_NOT_AVAILABLE: i16 = 15;
pub(crate) const NOT_COORDINATOR: i16 = 16;
pub(crate) const UNSUPPORTED_VERSION: i16 = 35;
pub(crate) const GROUP_ID_NOT_FOUND: i16 = 69;
pub(crate) const FENCED_LEADER_EPOCH: i16 = 74;
pub(crate) const UNKNOWN_LEADER_EPOCH: i16 = 75;

/// Whether `code` means the partition's leader moved (refresh metadata and
/// retry).
pub(crate) fn leader_moved(code: i16) -> bool {
    matches!(code, LEADER_NOT_AVAILABLE | NOT_LEADER_OR_FOLLOWER | FENCED_LEADER_EPOCH | UNKNOWN_LEADER_EPOCH)
}

/// Whether `code` means the group coordinator moved or is starting (find it
/// again and retry).
pub(crate) fn coordinator_busy(code: i16) -> bool {
    matches!(code, COORDINATOR_LOAD_IN_PROGRESS | COORDINATOR_NOT_AVAILABLE | NOT_COORDINATOR)
}

/// `UNKNOWN_TOPIC_OR_PARTITION` for code 3; `ERROR_<code>` for codes this
/// protocol version doesn't know.
pub(crate) fn name(code: i16) -> String {
    match ResponseError::try_from_code(code) {
        None => "NONE".to_owned(),
        Some(ResponseError::Unknown(c)) => format!("ERROR_{c}"),
        Some(e) => screaming_snake(&format!("{e:?}")),
    }
}

/// [`Error::Query`] for `code` about `what` (`topic "orders"`), with the
/// broker's message when it sent one: `topic "orders":
/// UNKNOWN_TOPIC_OR_PARTITION (3)`.
pub(crate) fn error(code: i16, message: Option<&StrBytes>, what: impl std::fmt::Display) -> Error {
    let mut msg = format!("{what}: {} ({code})", name(code));
    if let Some(m) = message.map(|m| m.as_str()).filter(|m| !m.is_empty()) {
        msg.push_str(": ");
        msg.push_str(m);
    }
    Error::Query(msg)
}

/// `Ok` for code 0, else [`error`].
pub(crate) fn check(code: i16, message: Option<&StrBytes>, what: impl std::fmt::Display) -> crate::core::Result<()> {
    if code == 0 { Ok(()) } else { Err(error(code, message, what)) }
}

/// `UnknownTopicOrPartition` → `UNKNOWN_TOPIC_OR_PARTITION`.
fn screaming_snake(camel: &str) -> String {
    let mut out = String::with_capacity(camel.len() + 8);
    for (i, c) in camel.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_like_kafka() {
        assert_eq!(name(3), "UNKNOWN_TOPIC_OR_PARTITION");
        assert_eq!(name(OFFSET_OUT_OF_RANGE), "OFFSET_OUT_OF_RANGE");
        assert_eq!(name(GROUP_ID_NOT_FOUND), "GROUP_ID_NOT_FOUND");
        assert_eq!(name(36), "TOPIC_ALREADY_EXISTS");
        assert_eq!(name(-1), "UNKNOWN_SERVER_ERROR");
        assert_eq!(name(9999), "ERROR_9999");
    }

    #[test]
    fn errors_are_query_errors() {
        let e = error(3, Some(&StrBytes::from_static_str("gone")), "topic \"t\"");
        assert!(matches!(&e, Error::Query(m) if m == "topic \"t\": UNKNOWN_TOPIC_OR_PARTITION (3): gone"));
        assert!(check(0, None, "x").is_ok());
        assert!(leader_moved(NOT_LEADER_OR_FOLLOWER) && !leader_moved(OFFSET_OUT_OF_RANGE));
        assert!(coordinator_busy(NOT_COORDINATOR));
    }
}
