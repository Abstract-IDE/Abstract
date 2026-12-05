//! Live streams: `SUBSCRIBE`, `PSUBSCRIBE`, `SSUBSCRIBE` and `MONITOR`, each
//! on a connection of its own, emitting messages as they arrive until the
//! sink stops listening or the run is dropped.

use std::{
    future::Future,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::core::{Error, Message, Output, Result, Sink, Value};
use futures::{Stream, StreamExt, stream::select_all};
use redis::{Msg, PushKind};

use crate::drivers::redis::{
    cluster,
    conn::{Backend, Cluster, Single},
    error,
};

/// The most messages emitted at once.
const BATCH: usize = 256;

/// What a subscription listens to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subscription {
    /// `SUBSCRIBE`: channels.
    Channels,
    /// `PSUBSCRIBE`: channel patterns.
    Patterns,
    /// `SSUBSCRIBE`: sharded channels (Redis 7+).
    Shards,
}

/// Milliseconds since the Unix epoch.
fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A pub/sub message as Conduit's: its channel, payload, the pattern it
/// matched (a `pattern` header), received now.
fn message(msg: &Msg) -> Message {
    let mut m = Message::new(msg.get_channel_name(), msg.get_payload_bytes().to_vec());
    m.timestamp = Some(now_ms());
    if let Ok(pattern) = msg.get_pattern::<String>() {
        m.headers.push(("pattern".to_owned(), Value::Text(pattern)));
    }
    m
}

/// Bound connecting by the URL's timeout.
async fn within<T>(timeout: Duration, f: impl Future<Output = redis::RedisResult<T>>) -> Result<T> {
    tokio::time::timeout(timeout, f)
        .await
        .map_err(|_| Error::connection(format!("no answer within {timeout:?}")))?
        .map_err(error::connect)
}

/// Emit `stream`'s items (batched as they come) until the sink stops
/// listening (`Ok`) or the stream ends (the connection closed).
async fn pump<S, T>(stream: S, sink: &Sink, convert: impl Fn(T) -> Option<Message>) -> Result<()>
where
    S: Stream<Item = T> + Unpin,
{
    let mut batches = stream.ready_chunks(BATCH);
    while let Some(batch) = batches.next().await {
        let msgs: Vec<Message> = batch.into_iter().filter_map(&convert).collect();
        if !msgs.is_empty() && !sink.emit(Output::Messages(msgs)) {
            return Ok(());
        }
    }
    Err(Error::connection("the stream's connection closed"))
}

/// Subscribe to `names` and stream their messages.
pub async fn subscribe(backend: &Backend, kind: Subscription, names: &[String], sink: &Sink) -> Result<()> {
    if names.is_empty() {
        return Err(Error::parse("name at least one channel"));
    }
    let what = match kind {
        Subscription::Channels => "channels",
        Subscription::Patterns => "patterns",
        Subscription::Shards => "shard channels",
    };
    let ready = format!("subscribed to {what} {}; waiting for messages…", names.join(", "));
    match backend {
        Backend::Single(s) => subscribe_single(s, kind, names, sink, ready).await,
        Backend::Cluster(c) => subscribe_cluster(c, kind, names, sink, ready).await,
    }
}

async fn subscribe_single(s: &Single, kind: Subscription, names: &[String], sink: &Sink, ready: String) -> Result<()> {
    let client = s.client(0)?;
    let mut pubsub = within(s.timeout(), client.get_async_pubsub()).await?;
    match kind {
        Subscription::Channels => pubsub.subscribe(names).await,
        Subscription::Patterns => pubsub.psubscribe(names).await,
        Subscription::Shards => {
            return Err(Error::unsupported("SSUBSCRIBE needs a cluster connection (redis+cluster://)"));
        },
    }
    .map_err(error::query)?;
    if !sink.emit(Output::notice(ready)) {
        return Ok(());
    }
    pump(pubsub.into_on_message(), sink, |m| Some(message(&m))).await
}

async fn subscribe_cluster(
    c: &Cluster,
    kind: Subscription,
    names: &[String],
    sink: &Sink,
    ready: String,
) -> Result<()> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    // Its own connection, dropped (with the subscription) when the run ends.
    let mut conn = c.pubsub(tx).await?;
    match kind {
        Subscription::Channels => conn.subscribe(names).await,
        Subscription::Patterns => conn.psubscribe(names).await,
        Subscription::Shards => conn.ssubscribe(names).await,
    }
    .map_err(error::query)?;
    if !sink.emit(Output::notice(ready)) {
        return Ok(());
    }
    let stream = futures::stream::poll_fn(move |cx| rx.poll_recv(cx));
    let result = pump(stream, sink, |push: redis::PushInfo| match push.kind {
        PushKind::Message | PushKind::PMessage | PushKind::SMessage => Msg::from_push_info(push).map(|m| message(&m)),
        _ => None,
    })
    .await;
    drop(conn);
    result
}

/// A `MONITOR` line (`1339518083.107412 [0 127.0.0.1:60866] "keys" "*"`)
/// as a message from `[db client]`, prefixed by `node` in a cluster.
fn monitor_message(line: &str, node: Option<&str>) -> Message {
    let (ts, rest) = line.split_once(' ').unwrap_or(("", line));
    let (source, command) = match rest.strip_prefix('[').and_then(|r| r.split_once("] ")) {
        Some((source, command)) => (source, command),
        None => ("", rest),
    };
    let source = match node {
        Some(node) => format!("{node} {source}"),
        None => source.to_owned(),
    };
    let mut m = Message::new(source, command.as_bytes().to_vec());
    m.timestamp = ts.parse::<f64>().ok().map(|t| (t * 1000.0) as i64).or_else(|| Some(now_ms()));
    m
}

/// Stream every command the server (every master, in a cluster) runs.
pub async fn monitor(backend: &Backend, sink: &Sink) -> Result<()> {
    match backend {
        Backend::Single(s) => {
            let monitor = within(s.timeout(), s.client(0)?.get_async_monitor()).await?;
            if !sink.emit(Output::notice(format!("monitoring {}…", s.address()))) {
                return Ok(());
            }
            pump(monitor.into_on_message::<String>(), sink, |line| Some(monitor_message(&line, None))).await
        },
        Backend::Cluster(c) => {
            let masters = cluster::masters(c).await?;
            let mut streams = Vec::new();
            for m in &masters {
                let addr = m.address();
                let monitor = within(c.timeout(), c.node_client(&m.host, m.port)?.get_async_monitor()).await?;
                streams.push(
                    monitor.into_on_message::<String>().map(move |line| monitor_message(&line, Some(&addr))).boxed(),
                );
            }
            let nodes: Vec<String> = masters.iter().map(cluster::NodeLine::address).collect();
            if !sink.emit(Output::notice(format!("monitoring {}…", nodes.join(", ")))) {
                return Ok(());
            }
            pump(select_all(streams), sink, Some).await
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_lines() {
        let m = monitor_message(r#"1339518083.107412 [0 127.0.0.1:60866] "keys" "*""#, None);
        assert_eq!(m.source, "0 127.0.0.1:60866");
        assert_eq!(m.payload, Value::text(r#""keys" "*""#));
        assert_eq!(m.timestamp, Some(1_339_518_083_107));
        let m = monitor_message(r#"1.5 [0 lua] "get" "k""#, Some("127.0.0.1:7000"));
        assert_eq!(m.source, "127.0.0.1:7000 0 lua");
    }
}
