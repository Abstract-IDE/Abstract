//! `consume`: read a topic's partitions from their leaders, up to what they
//! hold now (bounded), then — with `--follow` — long-poll for new messages
//! until the sink stops listening or the run is dropped.
//!
//! Everything runs inside the call's own future (no spawned tasks); a
//! following consumer's connections are its own and close when it ends.

use std::collections::{BTreeMap, HashMap};

use crate::core::{Error, Exec, Message, Output, Result, Value};
use bytes::Bytes;
use futures::future::join_all;
use kafka_protocol::{
    messages::{
        BrokerId, FetchRequest, FetchResponse,
        fetch_request::{FetchPartition, FetchTopic},
    },
    records::{Record, RecordBatchDecoder},
};

use crate::drivers::kafka::{
    client::{Client, no_partition, topic_name},
    codes,
    command::Consume,
    conn::Conn,
    offset::OffsetSpec,
    topology::Topology,
};

/// Messages read without `--limit`.
pub(crate) const DEFAULT_LIMIT: usize = 50;
/// How long a following fetch waits on the broker for new messages.
const FOLLOW_WAIT_MS: i32 = 500;
/// The most a fetch returns, in all and per partition.
const MAX_BYTES: i32 = 8 << 20;
const PARTITION_MAX_BYTES: i32 = 1 << 20;
/// Rounds without progress before a bounded read gives up on the rest.
const MAX_IDLE_ROUNDS: u32 = 10;
/// A record batch's header up to its record count.
const BATCH_HEADER: usize = 61;

/// Where one partition is being read.
#[derive(Debug)]
struct Cursor {
    partition: i32,
    leader: i32,
    /// The next offset to read.
    next: i64,
    /// Stop before this offset (the high watermark when the read began);
    /// `None` while following.
    stop: Option<i64>,
}

impl Cursor {
    fn active(&self) -> bool {
        self.stop.is_none_or(|s| self.next < s)
    }
}

/// Which connections fetches use.
enum Conns {
    /// The client's pooled ones (short fetches).
    Pool,
    /// This run's own, by broker id (long polls that would hold up the pool).
    Private(HashMap<i32, Conn>),
}

/// Run `consume`, sending messages to `exec.sink` as they are read.
pub(crate) async fn consume(client: &Client, c: &Consume, exec: &Exec) -> Result<()> {
    match c.timeout {
        None => run(client, c, exec).await,
        Some(t) => match tokio::time::timeout(t, run(client, c, exec)).await {
            Ok(r) => r,
            Err(_) => {
                exec.sink.emit(Output::notice(format!("stopped after --timeout {t:?}")));
                Ok(())
            },
        },
    }
}

async fn run(client: &Client, c: &Consume, exec: &Exec) -> Result<()> {
    let names = [c.topic.clone()];
    let mut topology = client.topology(Some(&names)).await?;
    let topic = topology.topic(&c.topic)?;
    let partitions: Vec<i32> = match c.partition {
        Some(p) if topic.partitions.contains_key(&p) => vec![p],
        Some(p) => return Err(no_partition(&c.topic, p)),
        None => topic.partitions.keys().copied().collect(),
    };
    let cap = exec.max_rows.max(1);
    let limit = if c.follow { c.limit.map(|n| n.min(cap)) } else { Some(c.limit.unwrap_or(DEFAULT_LIMIT).min(cap)) };
    let from = c.from.unwrap_or(if c.follow {
        OffsetSpec::End
    } else {
        OffsetSpec::Last(i64::try_from(limit.unwrap_or(DEFAULT_LIMIT)).unwrap_or(i64::MAX))
    });

    let parts: Vec<(String, i32)> = partitions.iter().map(|p| (c.topic.clone(), *p)).collect();
    let marks = client.watermarks(&topology, &parts).await?;
    let at_time = match from {
        OffsetSpec::Time(t) => Some(client.list_offsets(&topology, &parts, t).await?),
        _ => None,
    };
    let mut cursors: Vec<Cursor> = partitions
        .iter()
        .map(|&p| {
            let key = (c.topic.clone(), p);
            let (low, high) = marks.get(&key).copied().unwrap_or((0, 0));
            let next = match &at_time {
                Some(found) => found.get(&key).copied().filter(|o| *o >= 0).unwrap_or(high),
                None => from.resolve(low, high).unwrap_or(high),
            };
            Cursor { partition: p, leader: topic.partitions[&p].leader, next, stop: Some(high) }
        })
        .collect();

    // Up to the high watermarks as they were when the read began.
    let mut conns = Conns::Pool;
    let mut sent = 0usize;
    let mut gathered = Vec::new();
    let mut idle = 0;
    while cursors.iter().any(Cursor::active) {
        let batch = fetch_round(client, &mut topology, &c.topic, &mut cursors, &mut conns, 0).await?;
        if batch.is_empty() {
            idle += 1;
            if idle >= MAX_IDLE_ROUNDS {
                break;
            }
            continue;
        }
        idle = 0;
        if let OffsetSpec::Last(_) = from {
            // The newest N across partitions: known once all are read.
            gathered.extend(batch);
            continue;
        }
        let unsent = batch.len().saturating_sub(limit.map_or(usize::MAX, |l| l.saturating_sub(sent)));
        match emit(exec, batch, &mut sent, limit) {
            Flow::Go => {},
            Flow::Stop => return Ok(()),
            Flow::Full => {
                more_notice(exec, &cursors, unsent, limit);
                return Ok(());
            },
        }
    }
    if let OffsetSpec::Last(n) = from {
        sort(&mut gathered);
        let n = usize::try_from(n).unwrap_or(usize::MAX);
        if gathered.len() > n {
            gathered.drain(..gathered.len() - n);
        }
        let truncated = limit.is_some_and(|l| gathered.len() > l);
        match emit(exec, gathered, &mut sent, limit) {
            Flow::Go => {},
            Flow::Stop => return Ok(()),
            Flow::Full => {
                if truncated {
                    exec.sink.emit(Output::notice(format!("stopped at --limit {}", limit.unwrap_or(0))));
                }
                return Ok(());
            },
        }
    }
    if !c.follow {
        if sent == 0 {
            exec.sink.emit(Output::status(format!("no messages in {}", c.topic)));
        }
        return Ok(());
    }

    // Following: no end, long polls on this run's own connections.
    for cur in &mut cursors {
        cur.stop = None;
    }
    let mut conns = Conns::Private(HashMap::new());
    loop {
        let batch = fetch_round(client, &mut topology, &c.topic, &mut cursors, &mut conns, FOLLOW_WAIT_MS).await?;
        if batch.is_empty() {
            continue;
        }
        if !matches!(emit(exec, batch, &mut sent, limit), Flow::Go) {
            return Ok(());
        }
    }
}

/// What to do after emitting a batch.
enum Flow {
    Go,
    /// The sink stopped listening.
    Stop,
    /// `limit` messages were sent.
    Full,
}

/// Send `batch` (cut to what `limit` still allows).
fn emit(exec: &Exec, mut batch: Vec<Message>, sent: &mut usize, limit: Option<usize>) -> Flow {
    let room = limit.map_or(usize::MAX, |l| l.saturating_sub(*sent));
    batch.truncate(room);
    *sent += batch.len();
    if !batch.is_empty() && !exec.sink.emit(Output::Messages(batch)) {
        return Flow::Stop;
    }
    if limit.is_some_and(|l| *sent >= l) { Flow::Full } else { Flow::Go }
}

/// A notice when a bounded read stopped at `--limit` with messages left
/// (`unsent` read but cut, and those not read yet).
fn more_notice(exec: &Exec, cursors: &[Cursor], unsent: usize, limit: Option<usize>) {
    let unread: i64 = cursors.iter().filter_map(|c| c.stop.map(|s| (s - c.next).max(0))).sum();
    let left = unread + i64::try_from(unsent).unwrap_or(i64::MAX);
    if left > 0 {
        exec.sink.emit(Output::notice(format!(
            "stopped at --limit {}; about {left} more messages up to the end",
            limit.unwrap_or(0)
        )));
    }
}

/// Oldest first; ties by partition and offset.
fn sort(msgs: &mut [Message]) {
    msgs.sort_by_key(|m| (m.timestamp.unwrap_or(i64::MIN), m.partition, m.offset));
}

/// One fetch from each leader of an active cursor (in parallel); the
/// messages read, oldest first. Moves the cursors on; follows leader moves.
async fn fetch_round(
    client: &Client,
    topology: &mut Topology,
    topic: &str,
    cursors: &mut [Cursor],
    conns: &mut Conns,
    wait_ms: i32,
) -> Result<Vec<Message>> {
    let mut by_leader: BTreeMap<i32, Vec<FetchPartition>> = BTreeMap::new();
    for c in cursors.iter().filter(|c| c.active()) {
        by_leader.entry(c.leader).or_default().push(
            FetchPartition::default()
                .with_partition(c.partition)
                .with_current_leader_epoch(-1)
                .with_fetch_offset(c.next)
                .with_last_fetched_epoch(-1)
                .with_log_start_offset(-1)
                .with_partition_max_bytes(PARTITION_MAX_BYTES),
        );
    }
    let requests: Vec<(i32, FetchRequest)> = by_leader
        .into_iter()
        .map(|(leader, partitions)| {
            let req = FetchRequest::default()
                .with_replica_id(BrokerId(-1))
                .with_max_wait_ms(wait_ms)
                .with_min_bytes(1)
                .with_max_bytes(MAX_BYTES)
                .with_isolation_level(0)
                .with_session_id(0)
                .with_session_epoch(-1)
                .with_topics(vec![FetchTopic::default().with_topic(topic_name(topic)).with_partitions(partitions)]);
            (leader, req)
        })
        .collect();
    let wait = std::time::Duration::from_millis(u64::try_from(wait_ms).unwrap_or(0));

    let responses: Vec<Result<FetchResponse>> = match conns {
        Conns::Pool => {
            join_all(
                requests
                    .iter()
                    .map(|(leader, req)| async move { client.broker(*leader).await?.send_waiting(req, wait).await }),
            )
            .await
        },
        Conns::Private(open) => {
            for (leader, _) in &requests {
                if !open.contains_key(leader) {
                    open.insert(*leader, client.private_conn(*leader).await?);
                }
            }
            let open = &*open;
            join_all(requests.iter().map(|(leader, req)| open[leader].send_waiting(req, wait))).await
        },
    };

    let mut out = Vec::new();
    let mut moved = false;
    let mut out_of_range = Vec::new();
    for resp in responses {
        let resp = resp?;
        codes::check(resp.error_code, None, "fetch")?;
        for p in resp.responses.into_iter().flat_map(|t| t.partitions) {
            let Some(cur) = cursors.iter_mut().find(|c| c.partition == p.partition_index) else { continue };
            match p.error_code {
                0 => {},
                codes::OFFSET_OUT_OF_RANGE => {
                    out_of_range.push(cur.partition);
                    continue;
                },
                code if codes::leader_moved(code) => {
                    moved = true;
                    continue;
                },
                code => return Err(codes::error(code, None, format!("topic {topic:?} partition {}", cur.partition))),
            }
            if let Some(records) = p.records {
                decode(topic, records, cur, &mut out)?;
            }
            if let Some(stop) = cur.stop
                && p.high_watermark >= 0
                && cur.next >= p.high_watermark.min(stop)
            {
                cur.stop = Some(cur.next);
            }
        }
    }
    if moved {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        *topology = client.topology(Some(&[topic.to_owned()])).await?;
        let t = topology.topic(topic)?;
        for cur in cursors.iter_mut() {
            cur.leader = t.partitions.get(&cur.partition).map_or(-1, |p| p.leader);
        }
    }
    if !out_of_range.is_empty() {
        // Retention removed what we were reading, or the log was truncated:
        // carry on from the nearest offset it still has.
        let parts: Vec<(String, i32)> = out_of_range.iter().map(|p| (topic.to_owned(), *p)).collect();
        let marks = client.watermarks(topology, &parts).await?;
        for cur in cursors.iter_mut().filter(|c| out_of_range.contains(&c.partition)) {
            if let Some(&(low, high)) = marks.get(&(topic.to_owned(), cur.partition)) {
                cur.next = cur.next.clamp(low, high);
                cur.stop = cur.stop.map(|s| s.min(high));
            }
        }
    }
    sort(&mut out);
    Ok(out)
}

/// The messages of the complete record batches in `data` (a fetch may end
/// with part of one), from `cur.next` on (a batch can start before it) and
/// before `cur.stop`. Control records (transaction markers) are skipped.
fn decode(topic: &str, mut data: Bytes, cur: &mut Cursor, out: &mut Vec<Message>) -> Result<()> {
    while data.len() >= BATCH_HEADER {
        let base = i64::from_be_bytes(data[0..8].try_into().unwrap_or_default());
        let len = i32::from_be_bytes(data[8..12].try_into().unwrap_or_default());
        let Some(total) = usize::try_from(len).ok().map(|l| l + 12).filter(|t| *t <= data.len()) else { break };
        let mut batch = data.split_to(total);
        let at = || format!("topic {topic:?} partition {} offset {base}", cur.partition);
        if batch[16] != 2 {
            return Err(Error::unsupported(format!("{}: message format v{} (before Kafka 0.11)", at(), batch[16])));
        }
        let last_delta = i32::from_be_bytes(batch[23..27].try_into().unwrap_or_default());
        let set = RecordBatchDecoder::decode(&mut batch).map_err(|e| Error::query(format!("{}: {e}", at())))?;
        for r in set.records {
            if !r.control && r.offset >= cur.next && cur.stop.is_none_or(|s| r.offset < s) {
                out.push(message(topic, cur.partition, r));
            }
        }
        cur.next = cur.next.max(base + i64::from(last_delta) + 1);
    }
    Ok(())
}

/// A record as a Conduit message.
fn message(topic: &str, partition: i32, r: Record) -> Message {
    Message {
        source: topic.to_owned(),
        partition: Some(partition),
        offset: Some(r.offset),
        key: r.key.map(|k| Value::from_bytes(k.to_vec())),
        headers: r
            .headers
            .into_iter()
            .map(|(k, v)| (k.as_str().to_owned(), v.map_or(Value::Null, |v| Value::from_bytes(v.to_vec()))))
            .collect(),
        timestamp: (r.timestamp >= 0).then_some(r.timestamp),
        payload: r.value.map_or(Value::Null, |v| payload(v.to_vec())),
    }
}

/// A payload: JSON when it is a JSON object or array, else text (or bytes
/// when it isn't UTF-8).
pub(crate) fn payload(bytes: Vec<u8>) -> Value {
    if matches!(bytes.iter().find(|b| !b.is_ascii_whitespace()), Some(b'{' | b'['))
        && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes)
    {
        return Value::Json(json);
    }
    Value::from_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use bytes::BytesMut;
    use kafka_protocol::{
        indexmap::IndexMap,
        protocol::StrBytes,
        records::{Compression, RecordBatchEncoder, RecordEncodeOptions, TimestampType},
    };

    use super::*;

    fn record(offset: i64, value: &str) -> Record {
        let mut headers = IndexMap::new();
        headers.insert(StrBytes::from_static_str("h"), Some(Bytes::from_static(b"v")));
        Record {
            transactional: false,
            control: false,
            delete_horizon: false,
            partition_leader_epoch: -1,
            producer_id: -1,
            producer_epoch: -1,
            timestamp_type: TimestampType::Creation,
            offset,
            sequence: -1,
            timestamp: 1000 + offset,
            key: Some(Bytes::from_static(b"k")),
            value: Some(Bytes::from(value.to_owned())),
            headers,
        }
    }

    fn batch(records: &[Record], compression: Compression) -> Bytes {
        let mut buf = BytesMut::new();
        RecordBatchEncoder::encode(&mut buf, records, &RecordEncodeOptions { version: 2, compression }).unwrap();
        buf.freeze()
    }

    #[test]
    fn payloads() {
        assert_eq!(payload(br#" {"a": 1}"#.to_vec()), Value::Json(serde_json::json!({"a": 1})));
        assert_eq!(payload(b"[1]".to_vec()), Value::Json(serde_json::json!([1])));
        assert_eq!(payload(b"42".to_vec()), Value::text("42"));
        assert_eq!(payload(b"{nope".to_vec()), Value::text("{nope"));
        assert_eq!(payload(vec![0xff]), Value::Bytes(vec![0xff]));
    }

    #[test]
    fn decodes_complete_batches_from_the_cursor() {
        let mut data = BytesMut::new();
        data.extend_from_slice(&batch(&[record(0, "a"), record(1, "b"), record(2, "c")], Compression::None));
        data.extend_from_slice(&batch(&[record(3, r#"{"x":true}"#)], Compression::Gzip));
        let partial = batch(&[record(4, "e")], Compression::None);
        data.extend_from_slice(&partial[..partial.len() - 3]);

        let mut cur = Cursor { partition: 0, leader: 1, next: 1, stop: Some(10) };
        let mut out = Vec::new();
        decode("t", data.freeze(), &mut cur, &mut out).unwrap();
        assert_eq!(out.iter().map(|m| m.offset.unwrap()).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(cur.next, 4, "stops before the partial batch");
        let m = &out[0];
        assert_eq!((m.source.as_str(), m.partition, m.timestamp), ("t", Some(0), Some(1001)));
        assert_eq!(m.key, Some(Value::text("k")));
        assert_eq!(m.headers, vec![("h".to_owned(), Value::text("v"))]);
        assert_eq!(m.payload, Value::text("b"));
        assert_eq!(out[2].payload, Value::Json(serde_json::json!({"x": true})));
    }

    #[test]
    fn respects_the_stop_offset() {
        let data = batch(&[record(5, "a"), record(6, "b"), record(7, "c")], Compression::None);
        let mut cur = Cursor { partition: 2, leader: 1, next: 5, stop: Some(7) };
        let mut out = Vec::new();
        decode("t", data, &mut cur, &mut out).unwrap();
        assert_eq!(out.len(), 2);
        assert!(!cur.active());
    }

    #[test]
    fn emit_respects_limit_and_sink() {
        let (sink, kept) = crate::core::Sink::collect();
        let exec = Exec { sink, max_rows: 10 };
        let msgs = |n: usize| vec![Message::default(); n];
        let mut sent = 0;
        assert!(matches!(emit(&exec, msgs(3), &mut sent, Some(5)), Flow::Go));
        assert!(matches!(emit(&exec, msgs(3), &mut sent, Some(5)), Flow::Full));
        assert_eq!(sent, 5);
        assert_eq!(kept.lock().unwrap().len(), 2);
        let closed = Exec { sink: crate::core::Sink::new(|_| false), max_rows: 10 };
        assert!(matches!(emit(&closed, msgs(1), &mut 0, None), Flow::Stop));
    }
}
