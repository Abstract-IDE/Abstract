//! The NATS connection and what each command does on it.

use std::{fmt::Display, time::Duration};

use crate::core::{Completion, ConnUrl, Driver, Error, Exec, Message, Node, Output, Result, Table, Value, async_trait};
use async_nats::{
    Client,
    client::{FlushErrorKind, PublishErrorKind, RequestErrorKind},
    connection::State,
    jetstream::{
        self,
        consumer::{DeliverPolicy, pull::OrderedConfig},
        context::PublishErrorKind as JsPublishErrorKind,
    },
};
use bytes::Bytes;
use futures::{Stream, StreamExt as _, TryStreamExt as _};
use serde_json::{Value as Json, json};
use tokio::sync::broadcast;

use crate::drivers::nats::{
    command::{self, At, Command, From},
    jetstream as api,
    message::{self, header_map},
    options::Settings,
    read::{self, End, ReadOpts},
    tree,
};

/// An open NATS connection (and its JetStream context).
pub struct NatsDriver {
    pub(crate) client: Client,
    pub(crate) js: jetstream::Context,
    /// Errors the server reported asynchronously (permission violations).
    errors: broadcast::Sender<String>,
    request_timeout: Duration,
}

impl NatsDriver {
    /// Connect to `url`.
    pub async fn connect(url: ConnUrl) -> Result<Self> {
        let settings = Settings::from_url(&url)?;
        let (errors, _) = broadcast::channel(64);
        let tx = errors.clone();
        let (opts, servers) = settings
            .connect_options(move |e| {
                let _ = tx.send(e);
            })
            .await?;
        let client = opts.connect(servers).await.map_err(|e| Error::connection(e.to_string()))?;
        let js = jetstream::new(client.clone());
        Ok(Self { client, js, errors, request_timeout: settings.request_timeout })
    }

    /// An error from an operation: [`Error::Connection`] when the
    /// connection is down, [`Error::Query`] otherwise.
    pub(crate) fn fail(&self, what: impl Display) -> Error {
        match self.client.connection_state() {
            State::Connected => Error::query(what),
            _ => Error::connection(format!("{what} (disconnected)")),
        }
    }

    async fn run(&self, cmd: Command, exec: &Exec) -> Result<()> {
        let sink = &exec.sink;
        match cmd {
            Command::Publish { subject, payload, headers, reply, js } => {
                let out = if js {
                    self.js_publish(subject, payload, &headers).await?
                } else {
                    self.publish(subject, payload, &headers, reply).await?
                };
                sink.emit(out);
            },
            Command::Subscribe { subject, queue, read } => self.subscribe(subject, queue, read, exec).await?,
            Command::Request { subject, payload, headers, timeout } => {
                let msg = self.request(subject, payload, &headers, timeout).await?;
                sink.emit(Output::Messages(vec![msg]));
            },
            Command::Server => {
                sink.emit(self.server_table());
            },
            Command::Account => {
                let info = api::api(&self.js, "INFO", &Json::Null).await?;
                sink.emit(pretty(&info));
            },
            Command::Streams => {
                sink.emit(api::streams_table(&api::streams(&self.js).await?));
            },
            Command::Stream { name } => {
                let info = api::api(&self.js, &format!("STREAM.INFO.{name}"), &Json::Null).await?;
                sink.emit(pretty(&info));
            },
            Command::Subjects { stream, filter } => {
                let body = json!({ "subjects_filter": filter.as_deref().unwrap_or(">") });
                let info = api::api(&self.js, &format!("STREAM.INFO.{stream}"), &body).await?;
                sink.emit(api::subjects_table(&info, exec.max_rows));
            },
            Command::Consumers { stream } => {
                let list = api::list_all(&self.js, &format!("CONSUMER.LIST.{stream}"), "consumers").await?;
                sink.emit(api::consumers_table(&list));
            },
            Command::Consume { stream, from, subject, read } => self.consume(stream, from, subject, read, exec).await?,
            Command::Get { stream, at, subject } => {
                let msg = self.get(&stream, at, subject).await?;
                sink.emit(Output::Messages(vec![msg]));
            },
            Command::KvList => {
                sink.emit(api::buckets_table(&api::streams(&self.js).await?));
            },
            Command::KvGet { bucket, key, revision } => {
                let store = self.bucket(&bucket).await?;
                let entry = match revision {
                    None => store.entry(&key).await,
                    Some(r) => store.entry_for_revision(&key, r).await,
                }
                .map_err(|e| self.fail(format!("kv get {bucket} {key}: {e}")))?;
                let entry = entry
                    .filter(|e| revision.is_some() || e.operation == jetstream::kv::Operation::Put)
                    .ok_or_else(|| Error::query(format!("no key {key:?} in bucket {bucket:?}")))?;
                sink.emit(Output::Messages(vec![kv_message(&entry)]));
            },
            Command::KvPut { bucket, key, value } => {
                let store = self.bucket(&bucket).await?;
                let rev = store.put(&key, Bytes::from(value)).await.map_err(|e| self.fail(format!("kv put: {e}")))?;
                sink.emit(Output::status(format!("put {bucket}/{key}: revision {rev}")));
            },
            Command::KvDel { bucket, key } => {
                let store = self.bucket(&bucket).await?;
                store.delete(&key).await.map_err(|e| self.fail(format!("kv del: {e}")))?;
                sink.emit(Output::status(format!("deleted {bucket}/{key}")));
            },
            Command::KvKeys { bucket } => {
                let (keys, truncated) = self.keys(&bucket, exec.max_rows).await?;
                let mut t = Table::new(["key"]).titled("keys");
                for k in keys {
                    t.push(vec![Value::Text(k)]);
                }
                t.truncated = truncated;
                sink.emit(t);
            },
            Command::KvHistory { bucket, key } => {
                let store = self.bucket(&bucket).await?;
                let history = store.history(&key).await.map_err(|e| self.fail(format!("kv history: {e}")))?;
                let entries: Vec<_> = history
                    .take(exec.max_rows)
                    .map_err(|e| self.fail(format!("kv history: {e}")))
                    .try_collect()
                    .await?;
                if entries.is_empty() {
                    return Err(Error::query(format!("no key {key:?} in bucket {bucket:?}")));
                }
                sink.emit(Output::Messages(entries.iter().map(kv_message).collect()));
            },
            Command::KvInfo { bucket } => {
                let info = api::api(&self.js, &format!("STREAM.INFO.KV_{bucket}"), &Json::Null).await?;
                sink.emit(pretty(&info));
            },
        }
        Ok(())
    }

    async fn publish(
        &self,
        subject: String,
        payload: Vec<u8>,
        headers: &[(String, String)],
        reply: Option<String>,
    ) -> Result<Output> {
        let size = payload.len();
        let errors = self.errors.subscribe();
        let headers = (!headers.is_empty()).then(|| header_map(headers)).transpose()?;
        let payload = Bytes::from(payload);
        let sent = match (reply, headers) {
            (None, None) => self.client.publish(subject.clone(), payload).await,
            (None, Some(h)) => self.client.publish_with_headers(subject.clone(), h, payload).await,
            (Some(r), None) => self.client.publish_with_reply(subject.clone(), r, payload).await,
            (Some(r), Some(h)) => self.client.publish_with_reply_and_headers(subject.clone(), r, h, payload).await,
        };
        sent.map_err(|e| match e.kind() {
            PublishErrorKind::InvalidSubject => Error::parse(format!("invalid subject {subject:?}")),
            _ => self.fail(format!("publish: {e}")),
        })?;
        self.client.flush().await.map_err(|e| match e.kind() {
            FlushErrorKind::SendError | FlushErrorKind::FlushError => self.fail(format!("publish: {e}")),
        })?;
        violation(errors, &subject).await?;
        Ok(Output::status(format!("published {size} bytes to {subject}")))
    }

    async fn js_publish(&self, subject: String, payload: Vec<u8>, headers: &[(String, String)]) -> Result<Output> {
        let payload = Bytes::from(payload);
        let ack = if headers.is_empty() {
            self.js.publish(subject.clone(), payload).await
        } else {
            self.js.publish_with_headers(subject.clone(), header_map(headers)?, payload).await
        };
        let js_err = |e: jetstream::context::PublishError| match e.kind() {
            JsPublishErrorKind::StreamNotFound => Error::query(format!("no stream takes subject {subject:?}")),
            JsPublishErrorKind::TimedOut => Error::query("JetStream publish timed out (no ack)"),
            _ => self.fail(format!("js publish: {e}")),
        };
        let ack = ack.map_err(js_err)?.await.map_err(js_err)?;
        let dup = if ack.duplicate { " (duplicate)" } else { "" };
        Ok(Output::status(format!("published to stream {}, sequence {}{dup}", ack.stream, ack.sequence)))
    }

    async fn subscribe(&self, subject: String, queue: Option<String>, opts: ReadOpts, exec: &Exec) -> Result<()> {
        let errors = self.errors.subscribe();
        let sub = match queue {
            None => self.client.subscribe(subject.clone()).await,
            Some(q) => self.client.queue_subscribe(subject.clone(), q).await,
        }
        .map_err(|e| self.fail(format!("subscribe {subject}: {e}")))?;
        let messages = with_violations(sub.map(|m| Ok(message::from_nats(&m))), errors, subject);
        let bound = opts.bound(exec.max_rows);
        let (count, end) = read::pump(messages, bound, &exec.sink).await?;
        // Dropping the subscriber unsubscribes.
        read::report(&exec.sink, bound, count, end);
        Ok(())
    }

    async fn request(
        &self,
        subject: String,
        payload: Vec<u8>,
        headers: &[(String, String)],
        timeout: Option<Duration>,
    ) -> Result<Message> {
        let timeout = timeout.unwrap_or(self.request_timeout);
        let mut req = async_nats::Request::new().payload(Bytes::from(payload)).timeout(Some(timeout));
        if !headers.is_empty() {
            req = req.headers(header_map(headers)?);
        }
        let reply = self.client.send_request(subject.clone(), req).await.map_err(|e| match e.kind() {
            RequestErrorKind::NoResponders => Error::query(format!("no responders on {subject}")),
            RequestErrorKind::TimedOut => {
                Error::query(format!("no reply on {subject} within {}", read::show_duration(timeout)))
            },
            RequestErrorKind::InvalidSubject => Error::parse(format!("invalid subject {subject:?}")),
            _ => self.fail(format!("request {subject}: {e}")),
        })?;
        let mut msg = message::from_nats(&reply);
        msg.source = subject;
        Ok(msg)
    }

    fn server_table(&self) -> Table {
        let i = self.client.server_info();
        let mut t = Table::new(["field", "value"]).titled("server");
        let rows: Vec<(&str, Value)> = vec![
            ("server_name", Value::Text(i.server_name)),
            ("server_id", Value::Text(i.server_id)),
            ("version", Value::Text(i.version)),
            ("go", Value::Text(i.go)),
            ("host", Value::Text(i.host)),
            ("port", Value::UInt(u64::from(i.port))),
            ("proto", Value::Int(i64::from(i.proto))),
            ("max_payload", Value::UInt(i.max_payload as u64)),
            ("headers", Value::Bool(i.headers)),
            ("jetstream", Value::Bool(i.jetstream)),
            ("auth_required", Value::Bool(i.auth_required)),
            ("tls_required", Value::Bool(i.tls_required)),
            ("cluster", i.cluster.into()),
            ("domain", i.domain.into()),
            ("connect_urls", Value::Text(i.connect_urls.join(", "))),
            ("client_id", Value::UInt(i.client_id)),
            ("client_ip", Value::Text(i.client_ip)),
            ("lame_duck_mode", Value::Bool(i.lame_duck_mode)),
        ];
        for (k, v) in rows {
            t.push(vec![Value::text(k), v]);
        }
        t
    }

    async fn consume(
        &self,
        stream: String,
        from: From,
        subject: Option<String>,
        opts: ReadOpts,
        exec: &Exec,
    ) -> Result<()> {
        let deliver_policy = match from {
            From::First => DeliverPolicy::All,
            From::Last => DeliverPolicy::Last,
            From::New => DeliverPolicy::New,
            From::LastPerSubject => DeliverPolicy::LastPerSubject,
            From::Seq(n) => DeliverPolicy::ByStartSequence { start_sequence: n },
            From::Tail(n) => {
                let info = self.stream_info(&stream, subject.as_deref()).await?;
                let last = api::num(&info, "/state/last_seq");
                let first = api::num(&info, "/state/first_seq").max(1);
                // With --subject, this still counts back over the whole stream:
                // sequences are per stream, not per subject.
                if api::num(&info, "/state/messages") == 0 {
                    DeliverPolicy::All
                } else {
                    DeliverPolicy::ByStartSequence { start_sequence: last.saturating_sub(n - 1).max(first) }
                }
            },
            From::Time(ns) => DeliverPolicy::ByStartTime { start_time: datetime(ns)? },
            From::Ago(d) => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                let start = now.saturating_sub(d).as_nanos() as i128;
                DeliverPolicy::ByStartTime { start_time: datetime(start)? }
            },
        };
        let name = format!("conduit_{}", unique());
        let config = OrderedConfig {
            name: Some(name.clone()),
            filter_subject: subject.unwrap_or_default(),
            deliver_policy,
            ..OrderedConfig::default()
        };
        let handle = self
            .js
            .get_stream_no_info(&stream)
            .await
            .map_err(|e| Error::parse(format!("stream {stream:?}: {e}")))?;
        let consumer = handle.create_consumer(config).await.map_err(|e| self.fail(format!("consume {stream}: {e}")))?;
        let cleanup = ConsumerCleanup { js: Some(self.js.clone()), stream: stream.clone(), name };
        let messages = consumer.messages().await.map_err(|e| self.fail(format!("consume {stream}: {e}")))?;
        let messages = messages.map(|m| match m {
            Ok(m) => Ok(message::from_jetstream(&m.message)),
            Err(e) => Err(self.fail(format!("consume {stream}: {e}"))),
        });
        let bound = opts.bound(exec.max_rows);
        let result = read::pump(messages, bound, &exec.sink).await;
        cleanup.now().await;
        let (count, end) = result?;
        if end != End::Cancelled {
            read::report(&exec.sink, bound, count, end);
        }
        Ok(())
    }

    async fn stream_info(&self, stream: &str, subjects: Option<&str>) -> Result<Json> {
        let body = match subjects {
            Some(s) => json!({ "subjects_filter": s }),
            None => Json::Null,
        };
        api::api(&self.js, &format!("STREAM.INFO.{stream}"), &body).await
    }

    async fn get(&self, stream: &str, at: At, subject: Option<String>) -> Result<Message> {
        let body = match (at, subject) {
            (At::Last, Some(s)) => json!({ "last_by_subj": s }),
            (At::Last, None) => {
                let info = self.stream_info(stream, None).await?;
                if api::num(&info, "/state/messages") == 0 {
                    return Err(Error::query(format!("stream {stream} is empty")));
                }
                json!({ "seq": api::num(&info, "/state/last_seq") })
            },
            (At::Seq(n), Some(s)) => json!({ "seq": n, "next_by_subj": s }),
            (At::Seq(n), None) => json!({ "seq": n }),
        };
        let reply = api::api(&self.js, &format!("STREAM.MSG.GET.{stream}"), &body).await?;
        let stored = reply.get("message").ok_or_else(|| Error::query("no message in the reply"))?;
        message::from_stored(stored)
    }

    pub(crate) async fn bucket(&self, bucket: &str) -> Result<jetstream::kv::Store> {
        self.js.get_key_value(bucket).await.map_err(|e| self.fail(format!("kv bucket {bucket:?}: {e}")))
    }

    /// Up to `max` keys of `bucket`, sorted, and whether there were more.
    pub(crate) async fn keys(&self, bucket: &str, max: usize) -> Result<(Vec<String>, bool)> {
        let store = self.bucket(bucket).await?;
        let keys = store.keys().await.map_err(|e| self.fail(format!("kv keys: {e}")))?;
        let mut keys: Vec<String> =
            keys.take(max + 1).map_err(|e| self.fail(format!("kv keys: {e}"))).try_collect().await?;
        let truncated = keys.len() > max;
        keys.truncate(max);
        keys.sort();
        Ok((keys, truncated))
    }

    /// Every stream's info, or `None` when the account has no JetStream.
    pub(crate) async fn jetstream_streams(&self) -> Result<Option<Vec<Json>>> {
        match api::streams(&self.js).await {
            Ok(s) => Ok(Some(s)),
            Err(e) if !self.client.server_info().jetstream || e.to_string().contains("not enabled") => Ok(None),
            Err(e) => Err(e),
        }
    }
}

#[async_trait]
impl Driver for NatsDriver {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let cmd = command::parse(statement)?;
        self.run(cmd, exec).await
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        tree::children(self, path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        tree::completions(self).await
    }

    async fn close(&self) -> Result<()> {
        let _ = tokio::time::timeout(Duration::from_secs(5), self.client.drain()).await;
        Ok(())
    }
}

/// A KV entry as a message: the key, its revision as the offset, the
/// operation as a header.
fn kv_message(e: &jetstream::kv::Entry) -> Message {
    Message {
        source: e.bucket.clone(),
        key: Some(Value::text(e.key.as_str())),
        offset: i64::try_from(e.revision).ok(),
        timestamp: Some(datetime_millis(&e.created)),
        headers: vec![("operation".into(), Value::text(format!("{:?}", e.operation).to_uppercase()))],
        payload: crate::drivers::broker::args::payload_value(&e.value),
        ..Message::default()
    }
}

/// JSON pretty-printed as text.
fn pretty(json: &Json) -> Output {
    Output::text_as(serde_json::to_string_pretty(json).unwrap_or_default(), "json")
}

/// async-nats's datetime from ns since the epoch.
fn datetime(ns: i128) -> Result<async_nats::datetime::DateTime> {
    async_nats::datetime::from_nanos(ns).map_err(|e| Error::parse(format!("--from: {e}")))
}

/// ms since the epoch of async-nats's datetime (its default `time`
/// backend; enabling async-nats's `chrono` feature breaks this on purpose).
fn datetime_millis(dt: &async_nats::datetime::DateTime) -> i64 {
    (dt.unix_timestamp_nanos() / 1_000_000) as i64
}

/// A short random id (for ephemeral consumer names).
pub(crate) fn unique() -> String {
    use std::{
        hash::{BuildHasher as _, Hasher as _},
        sync::atomic::{AtomicU64, Ordering},
    };
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    format!("{:016x}", h.finish())
}

/// Deletes an ephemeral consumer when the read ends, or in the background
/// when the read is dropped half-way.
struct ConsumerCleanup {
    js: Option<jetstream::Context>,
    stream: String,
    name: String,
}

impl ConsumerCleanup {
    async fn now(mut self) {
        if let Some(js) = self.js.take() {
            let _ = tokio::time::timeout(
                Duration::from_secs(5),
                js.delete_consumer_from_stream(self.name.as_str(), self.stream.as_str()),
            )
            .await;
        }
    }
}

impl Drop for ConsumerCleanup {
    fn drop(&mut self) {
        let (Some(js), Ok(rt)) = (self.js.take(), tokio::runtime::Handle::try_current()) else { return };
        let (stream, name) = (std::mem::take(&mut self.stream), std::mem::take(&mut self.name));
        // Bounded: the task ends within 5 s whatever the server does.
        rt.spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(5), js.delete_consumer_from_stream(name, stream)).await;
        });
    }
}

/// Fail with a permission violation the server reported for `subject`.
/// The server sends it before the flush's PONG, but async-nats hands it to
/// the event callback on its own task: give that a moment.
async fn violation(mut errors: broadcast::Receiver<String>, subject: &str) -> Result<()> {
    let wait = async {
        loop {
            match errors.recv().await {
                Ok(e) if is_violation(&e, subject) => return Err(Error::query(e)),
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
    };
    tokio::time::timeout(Duration::from_millis(50), wait).await.unwrap_or(Ok(()))
}

/// `messages`, ending with an error when the server reports a permission
/// violation on `subject`.
fn with_violations<S>(
    messages: S,
    errors: broadcast::Receiver<String>,
    subject: String,
) -> impl Stream<Item = Result<Message>>
where
    S: Stream<Item = Result<Message>> + Unpin,
{
    futures::stream::unfold((messages, Some(errors), subject), |(mut messages, mut errors, subject)| async move {
        loop {
            tokio::select! {
                m = messages.next() => return m.map(|m| (m, (messages, errors, subject))),
                e = next_error(&mut errors) => if is_violation(&e, &subject) {
                    return Some((Err(Error::query(e)), (messages, errors, subject)));
                },
            }
        }
    })
}

/// The next server error, pending forever once the channel is closed.
async fn next_error(errors: &mut Option<broadcast::Receiver<String>>) -> String {
    loop {
        let Some(rx) = errors.as_mut() else { return std::future::pending().await };
        match rx.recv().await {
            Ok(e) => return e,
            Err(broadcast::error::RecvError::Lagged(_)) => {},
            Err(broadcast::error::RecvError::Closed) => *errors = None,
        }
    }
}

/// Whether server error `e` is a permission violation about `subject`.
fn is_violation(e: &str, subject: &str) -> bool {
    e.to_ascii_lowercase().contains("permissions violation") && e.contains(&format!("\"{subject}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn violations() {
        assert!(is_violation("Permissions Violation for Subscription to \"secret.>\"", "secret.>"));
        assert!(!is_violation("Permissions Violation for Publish to \"a\"", "b"));
        assert!(!is_violation("Stale Connection", "a"));
        assert_ne!(unique(), unique());
    }
}
