//! NATS messages as Conduit [`Message`]s.

use crate::core::{Error, Message, Result, Value};
use async_nats::{HeaderMap, HeaderName, HeaderValue};
use base64::Engine as _;

use crate::drivers::nats::{args::payload_value, time::rfc3339_millis};

/// A core NATS message read from `subject`.
pub fn from_nats(msg: &async_nats::Message) -> Message {
    let mut out = Message {
        source: msg.subject.to_string(),
        headers: msg.headers.as_ref().map(headers).unwrap_or_default(),
        payload: payload_value(&msg.payload),
        ..Message::default()
    };
    if let Some(reply) = &msg.reply {
        out.headers.push(("reply".into(), Value::text(reply.as_str())));
    }
    out
}

/// A message read by a JetStream consumer: its stream sequence as the
/// offset and its stored time as the timestamp (both from the ack subject).
pub fn from_jetstream(msg: &async_nats::Message) -> Message {
    let mut out = Message {
        source: msg.subject.to_string(),
        headers: msg.headers.as_ref().map(headers).unwrap_or_default(),
        payload: payload_value(&msg.payload),
        ..Message::default()
    };
    if let Some((seq, ms)) = msg.reply.as_ref().and_then(|r| ack_info(r.as_str())) {
        out.offset = i64::try_from(seq).ok();
        out.timestamp = Some(ms);
    }
    out
}

/// The stream sequence and stored time (ms) in a JetStream ack subject:
/// `$JS.ACK.<stream>.<consumer>.<delivered>.<sseq>.<cseq>.<ns>.<pending>`,
/// or the form with domain and account hash after `$JS.ACK`.
pub fn ack_info(reply: &str) -> Option<(u64, i64)> {
    let tokens: Vec<&str> = reply.split('.').collect();
    if tokens.len() < 9 || tokens[0] != "$JS" || tokens[1] != "ACK" {
        return None;
    }
    let base = if tokens.len() >= 12 { 4 } else { 2 };
    let seq = tokens.get(base + 3)?.parse().ok()?;
    let ns: i64 = tokens.get(base + 5)?.parse().ok()?;
    Some((seq, ns / 1_000_000))
}

/// A message as the JetStream `STREAM.MSG.GET` API returns it
/// (`{"subject", "seq", "hdrs", "data", "time"}`, the bodies base64).
pub fn from_stored(json: &serde_json::Value) -> Result<Message> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let decode = |key: &str| -> Result<Vec<u8>> {
        match json.get(key).and_then(|v| v.as_str()) {
            None => Ok(Vec::new()),
            Some(s) => b64.decode(s).map_err(|e| Error::other(format!("bad {key} in stored message: {e}"))),
        }
    };
    let data = decode("data")?;
    let hdrs = decode("hdrs")?;
    Ok(Message {
        source: json.get("subject").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
        offset: json.get("seq").and_then(serde_json::Value::as_i64),
        timestamp: json.get("time").and_then(|v| v.as_str()).and_then(rfc3339_millis),
        headers: parse_header_block(&hdrs),
        payload: payload_value(&data),
        ..Message::default()
    })
}

/// A NATS header block (`NATS/1.0\r\nKey: value\r\n\r\n`) as pairs; a
/// status line's code and description become `status`.
pub fn parse_header_block(block: &[u8]) -> Vec<(String, Value)> {
    let text = String::from_utf8_lossy(block);
    let mut lines = text.split("\r\n");
    let mut out = Vec::new();
    if let Some(status) = lines.next().and_then(|l| l.strip_prefix("NATS/1.0")).map(str::trim)
        && !status.is_empty()
    {
        out.push(("status".to_owned(), Value::text(status)));
    }
    for line in lines.filter(|l| !l.is_empty()) {
        if let Some((k, v)) = line.split_once(':') {
            out.push((k.trim().to_owned(), Value::text(v.trim())));
        }
    }
    out
}

/// Headers as pairs (one per value), sorted by name: a header map has no
/// order of its own.
fn headers(map: &HeaderMap) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = map
        .iter()
        .flat_map(|(k, vs)| vs.iter().map(move |v| (k.to_string(), Value::text(v.as_str()))))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// `--header k=v` pairs as a header map.
pub fn header_map(pairs: &[(String, String)]) -> Result<HeaderMap> {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        let name: HeaderName = k.parse().map_err(|e| Error::parse(format!("header {k:?}: {e}")))?;
        let value: HeaderValue = v.parse().map_err(|e| Error::parse(format!("header {k}={v:?}: {e}")))?;
        map.append(name, value);
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ack_subjects() {
        assert_eq!(ack_info("$JS.ACK.S.C.1.42.7.1714564800500000000.3"), Some((42, 1_714_564_800_500)));
        assert_eq!(ack_info("$JS.ACK.dom.HASH.S.C.1.42.7.1714564800500000000.3.rnd"), Some((42, 1_714_564_800_500)));
        assert_eq!(ack_info("_INBOX.x"), None);
        assert_eq!(ack_info("$JS.ACK.S.C.1"), None);
    }

    #[test]
    fn stored_messages() {
        let json = serde_json::json!({
            "subject": "orders.new",
            "seq": 7,
            "hdrs": base64::engine::general_purpose::STANDARD.encode("NATS/1.0\r\nA: 1\r\nB: two\r\n\r\n"),
            "data": base64::engine::general_purpose::STANDARD.encode(r#"{"id":1}"#),
            "time": "2024-05-01T12:00:00.5Z",
        });
        let m = from_stored(&json).unwrap();
        assert_eq!(m.source, "orders.new");
        assert_eq!(m.offset, Some(7));
        assert_eq!(m.timestamp, Some(1_714_564_800_500));
        assert_eq!(m.headers, vec![("A".into(), Value::text("1")), ("B".into(), Value::text("two"))]);
        assert_eq!(m.payload, Value::Json(serde_json::json!({"id": 1})));
        assert!(from_stored(&serde_json::json!({"data": "!!"})).is_err());
    }

    #[test]
    fn header_blocks_and_maps() {
        assert_eq!(parse_header_block(b"NATS/1.0 503\r\n\r\n"), vec![("status".into(), Value::text("503"))]);
        let map = header_map(&[("a".into(), "1".into()), ("a".into(), "2".into())]).unwrap();
        assert_eq!(map.get_all("a").count(), 2);
        assert!(matches!(header_map(&[("bad:name".into(), "v".into())]), Err(Error::Parse(_))));
    }
}
