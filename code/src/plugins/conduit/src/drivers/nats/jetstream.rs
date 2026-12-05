//! The JetStream API as JSON (`$JS.API.…` requests), and the tables made
//! from its replies.

use crate::core::{Error, Result, Table, Value};
use async_nats::jetstream::{Context, context::RequestErrorKind};
use serde_json::{Value as Json, json};

/// Send a JetStream API request (`subject` after `$JS.API.`) and return its
/// reply, or the error it carries.
pub async fn api(js: &Context, subject: &str, body: &Json) -> Result<Json> {
    let reply: Json = js.request(subject.to_owned(), body).await.map_err(|e| match e.kind() {
        RequestErrorKind::NoResponders => Error::query("JetStream is not enabled for this account (no responders)"),
        RequestErrorKind::TimedOut => Error::query(format!("JetStream request {subject} timed out")),
        _ => Error::query(format!("JetStream request {subject}: {e}")),
    })?;
    match reply.get("error") {
        Some(err) => Err(Error::query(api_error(err))),
        None => Ok(reply),
    }
}

/// `description (code N, err_code M)` from an API error object.
fn api_error(err: &Json) -> String {
    let desc = err.get("description").and_then(Json::as_str).unwrap_or("JetStream error");
    match (err.get("code").and_then(Json::as_u64), err.get("err_code").and_then(Json::as_u64)) {
        (Some(c), Some(e)) => format!("{desc} (code {c}, err_code {e})"),
        (Some(c), None) => format!("{desc} (code {c})"),
        _ => desc.to_owned(),
    }
}

/// Every page of a listing API (`STREAM.LIST`, `CONSUMER.LIST.<s>`): the
/// items under `key`.
pub async fn list_all(js: &Context, subject: &str, key: &str) -> Result<Vec<Json>> {
    let mut items = Vec::new();
    loop {
        let reply = api(js, subject, &json!({ "offset": items.len() })).await?;
        let page = reply.get(key).and_then(Json::as_array).cloned().unwrap_or_default();
        let total = reply.get("total").and_then(Json::as_u64).unwrap_or(0) as usize;
        let empty = page.is_empty();
        items.extend(page);
        if empty || items.len() >= total {
            return Ok(items);
        }
    }
}

/// Every stream's info.
pub async fn streams(js: &Context) -> Result<Vec<Json>> {
    list_all(js, "STREAM.LIST", "streams").await
}

/// The name of a stream info object.
pub fn name(info: &Json) -> &str {
    info.pointer("/config/name").and_then(Json::as_str).unwrap_or_default()
}

/// A number in a stream or consumer info object.
pub fn num(info: &Json, pointer: &str) -> u64 {
    info.pointer(pointer).and_then(Json::as_u64).unwrap_or(0)
}

/// What a stream holds, by name: KV buckets are streams named `KV_<bucket>`,
/// object stores `OBJ_<store>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamRole<'a> {
    Plain,
    Kv(&'a str),
    Object(&'a str),
}

/// What the stream named `name` holds.
pub fn role(name: &str) -> StreamRole<'_> {
    if let Some(b) = name.strip_prefix("KV_") {
        StreamRole::Kv(b)
    } else if let Some(o) = name.strip_prefix("OBJ_") {
        StreamRole::Object(o)
    } else {
        StreamRole::Plain
    }
}

/// The `streams` table.
pub fn streams_table(infos: &[Json]) -> Table {
    let mut t = Table::new([
        "name",
        "subjects",
        "messages",
        "bytes",
        "consumers",
        "first_seq",
        "last_seq",
        "last_time",
        "storage",
        "retention",
    ]);
    for info in infos {
        let subjects = info
            .pointer("/config/subjects")
            .and_then(Json::as_array)
            .map(|s| s.iter().filter_map(Json::as_str).collect::<Vec<_>>().join(", "));
        t.push(vec![
            Value::text(name(info)),
            subjects.map(Value::Text).unwrap_or_default(),
            Value::UInt(num(info, "/state/messages")),
            Value::UInt(num(info, "/state/bytes")),
            Value::UInt(num(info, "/state/consumer_count")),
            Value::UInt(num(info, "/state/first_seq")),
            Value::UInt(num(info, "/state/last_seq")),
            text_at(info, "/state/last_ts"),
            text_at(info, "/config/storage"),
            text_at(info, "/config/retention"),
        ]);
    }
    t.titled("streams")
}

/// The `consumers <stream>` table.
pub fn consumers_table(infos: &[Json]) -> Table {
    let mut t = Table::new([
        "name",
        "durable",
        "filter",
        "deliver",
        "ack",
        "pending",
        "ack_pending",
        "redelivered",
        "waiting",
        "last_delivered_seq",
    ]);
    for info in infos {
        let filter = info
            .pointer("/config/filter_subject")
            .and_then(Json::as_str)
            .map(str::to_owned)
            .or_else(|| {
                info.pointer("/config/filter_subjects")
                    .and_then(Json::as_array)
                    .map(|a| a.iter().filter_map(Json::as_str).collect::<Vec<_>>().join(", "))
            })
            .filter(|f| !f.is_empty());
        t.push(vec![
            text_at(info, "/name"),
            Value::Bool(info.pointer("/config/durable_name").is_some()),
            filter.map(Value::Text).unwrap_or_default(),
            text_at(info, "/config/deliver_policy"),
            text_at(info, "/config/ack_policy"),
            Value::UInt(num(info, "/num_pending")),
            Value::UInt(num(info, "/num_ack_pending")),
            Value::UInt(num(info, "/num_redelivered")),
            Value::UInt(num(info, "/num_waiting")),
            Value::UInt(num(info, "/delivered/stream_seq")),
        ]);
    }
    t.titled("consumers")
}

/// The `kv` table, from the streams' infos.
pub fn buckets_table(infos: &[Json]) -> Table {
    let mut t = Table::new(["bucket", "values", "bytes", "history", "ttl", "storage"]);
    for info in infos {
        let StreamRole::Kv(bucket) = role(name(info)) else { continue };
        let ttl_ns = num(info, "/config/max_age");
        t.push(vec![
            Value::text(bucket),
            Value::UInt(num(info, "/state/messages")),
            Value::UInt(num(info, "/state/bytes")),
            info.pointer("/config/max_msgs_per_subject")
                .and_then(Json::as_i64)
                .map(Value::Int)
                .unwrap_or_default(),
            if ttl_ns == 0 { Value::Null } else { Value::text(format!("{}s", ttl_ns / 1_000_000_000)) },
            text_at(info, "/config/storage"),
        ]);
    }
    t.titled("kv buckets")
}

/// The `subjects <stream>` table, from a stream info fetched with a
/// subjects filter, sorted by subject; at most `max_rows` rows.
pub fn subjects_table(info: &Json, max_rows: usize) -> Table {
    let mut subjects = subject_counts(info);
    subjects.sort();
    let mut t = Table::new(["subject", "messages"]);
    t.truncated = subjects.len() > max_rows;
    for (s, n) in subjects.into_iter().take(max_rows) {
        t.push(vec![Value::Text(s), Value::UInt(n)]);
    }
    t.titled("subjects")
}

/// The `(subject, messages)` pairs of a stream info fetched with a subjects
/// filter.
pub fn subject_counts(info: &Json) -> Vec<(String, u64)> {
    info.pointer("/state/subjects")
        .and_then(Json::as_object)
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect())
        .unwrap_or_default()
}

/// The value at `pointer` as text, null when missing.
fn text_at(info: &Json, pointer: &str) -> Value {
    match info.pointer(pointer) {
        Some(Json::String(s)) => Value::Text(s.clone()),
        Some(Json::Null) | None => Value::Null,
        Some(other) => Value::Text(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(name: &str, msgs: u64) -> Json {
        json!({
            "config": {"name": name, "subjects": ["a.>", "b"], "storage": "file", "retention": "limits",
                       "max_msgs_per_subject": 5, "max_age": 3_000_000_000u64},
            "state": {"messages": msgs, "bytes": 10, "consumer_count": 1, "first_seq": 1, "last_seq": msgs,
                      "last_ts": "2024-05-01T12:00:00Z", "subjects": {"b": 2, "a.x": 1}},
        })
    }

    #[test]
    fn tables() {
        let infos = [stream("ORDERS", 3), stream("KV_cfg", 2)];
        let t = streams_table(&infos);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[0][0], Value::text("ORDERS"));
        assert_eq!(t.rows[0][1], Value::text("a.>, b"));
        assert_eq!(t.rows[0][2], Value::UInt(3));
        let b = buckets_table(&infos);
        assert_eq!(b.rows.len(), 1);
        assert_eq!(b.rows[0][0], Value::text("cfg"));
        assert_eq!(b.rows[0][3], Value::Int(5));
        assert_eq!(b.rows[0][4], Value::text("3s"));
        let s = subjects_table(&infos[0], 1);
        assert_eq!(s.rows, vec![vec![Value::text("a.x"), Value::UInt(1)]]);
        assert!(s.truncated);
        let c =
            consumers_table(&[json!({"name": "c1", "config": {"durable_name": "c1", "filter_subjects": ["x", "y"],
            "deliver_policy": "all", "ack_policy": "explicit"}, "num_pending": 4, "delivered": {"stream_seq": 9}})]);
        assert_eq!(c.rows[0][1], Value::Bool(true));
        assert_eq!(c.rows[0][2], Value::text("x, y"));
        assert_eq!(c.rows[0][5], Value::UInt(4));
        assert_eq!(c.rows[0][9], Value::UInt(9));
    }

    #[test]
    fn roles_and_errors() {
        assert_eq!(role("KV_x"), StreamRole::Kv("x"));
        assert_eq!(role("OBJ_y"), StreamRole::Object("y"));
        assert_eq!(role("ORDERS"), StreamRole::Plain);
        assert_eq!(
            api_error(&json!({"code": 404, "err_code": 10059, "description": "stream not found"})),
            "stream not found (code 404, err_code 10059)"
        );
    }
}
