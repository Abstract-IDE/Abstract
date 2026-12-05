//! The AMQP connection and what each command does on it.

use std::{
    fmt::Display,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use crate::core::{Completion, ConnUrl, Driver, Error, Exec, Message, Node, Output, Result, Sink, Value, async_trait};
use futures::StreamExt as _;
use lapin::{
    BasicProperties, Channel, Confirmation, Connection, ConnectionProperties, ErrorKind, ExchangeKind,
    message::Delivery,
    options::{
        BasicAckOptions, BasicConsumeOptions, BasicGetOptions, BasicNackOptions, BasicPublishOptions, BasicQosOptions,
        ConfirmSelectOptions, ExchangeDeclareOptions, ExchangeDeleteOptions, QueueBindOptions, QueueDeclareOptions,
        QueueDeleteOptions, QueuePurgeOptions,
    },
    types::{AMQPValue, FieldTable, LongString, ShortString},
};

use crate::drivers::amqp::{
    args::payload_value,
    command::{self, Command, Entity, Publish, Settle},
    management::{self, Management},
    options::Settings,
    read::{self, End, ReadOpts},
    tree,
};

/// How often a peek that waits on an empty queue (`--timeout`) asks again.
const EMPTY_POLL: Duration = Duration::from_millis(200);

/// An open AMQP connection, and the management API for listings.
pub struct AmqpDriver {
    conn: Connection,
    pub(crate) management: Option<Management>,
}

impl AmqpDriver {
    /// Connect to `url`.
    pub async fn connect(url: ConnUrl) -> Result<Self> {
        let settings = Settings::from_url(&url)?;
        let props = ConnectionProperties::default().with_connection_name("conduit".into());
        let target = format!("{}:{}", settings.host, settings.port);
        let conn = tokio::time::timeout(
            settings.connect_timeout + Duration::from_secs(1),
            Connection::connect_uri(settings.amqp_uri(), props),
        )
        .await
        .map_err(|_| Error::connection(format!("{target}: no answer within {:?}", settings.connect_timeout)))?
        .map_err(|e| Error::connection(format!("{target}: {e}")))?;
        Ok(Self { conn, management: Management::new(&settings)? })
    }

    /// A lapin error as Conduit's: [`Error::Connection`] once the connection
    /// is down, the broker's reply (`NOT_FOUND - no queue 'x'…`) otherwise.
    fn fail(&self, what: impl Display, e: lapin::Error) -> Error {
        if !self.conn.status().connected() {
            return Error::connection(format!("{what}: {e}"));
        }
        match e.kind() {
            ErrorKind::ProtocolError(amqp) => Error::query(format!("{what}: {}", amqp.get_message())),
            ErrorKind::IOError(_) | ErrorKind::InvalidConnectionState(_) | ErrorKind::MissingHeartbeatError => {
                Error::connection(format!("{what}: {e}"))
            },
            _ => Error::query(format!("{what}: {e}")),
        }
    }

    /// A fresh channel (each command has its own: a broker error closes it,
    /// and closing it puts back whatever it left unacknowledged).
    async fn channel(&self) -> Result<Channel> {
        self.conn.create_channel().await.map_err(|e| self.fail("open a channel", e))
    }

    /// The management API, or why there is none.
    pub(crate) fn management(&self) -> Result<&Management> {
        self.management
            .as_ref()
            .ok_or_else(|| Error::unsupported("listings need RabbitMQ's management API, turned off by ?management=off"))
    }

    async fn run(&self, cmd: Command, exec: &Exec) -> Result<()> {
        let sink = &exec.sink;
        match cmd {
            Command::Publish(p) => {
                sink.emit(self.publish(p).await?);
            },
            Command::Consume { queue, read, settle } => self.consume(&queue, read, settle, exec).await?,
            Command::DeclareQueue { name, durable, auto_delete, args } => {
                let ch = self.channel().await?;
                let opts = QueueDeclareOptions { durable, auto_delete, ..QueueDeclareOptions::default() };
                let q = ch.queue_declare(name.as_str().into(), opts, field_table(&args)).await.map_err(|e| {
                    match self.fail(format!("declare queue {name:?}"), e) {
                        // RabbitMQ 4 refuses non-durable, non-exclusive queues (and
                        // closes the connection for it).
                        Error::Connection(m) if m.contains("transient_nonexcl_queues") => {
                            Error::connection(format!("{m}\n(this broker only takes durable queues: add --durable)"))
                        },
                        other => other,
                    }
                })?;
                close(ch).await;
                sink.emit(Output::status(format!(
                    "queue {:?} declared ({} messages, {} consumers)",
                    q.name().as_str(),
                    q.message_count(),
                    q.consumer_count()
                )));
            },
            Command::DeclareExchange { name, kind, durable, auto_delete, internal, args } => {
                let ch = self.channel().await?;
                let opts =
                    ExchangeDeclareOptions { durable, auto_delete, internal, ..ExchangeDeclareOptions::default() };
                ch.exchange_declare(name.as_str().into(), exchange_kind(&kind), opts, field_table(&args))
                    .await
                    .map_err(|e| self.fail(format!("declare exchange {name:?}"), e))?;
                close(ch).await;
                sink.emit(Output::status(format!("exchange {name:?} ({kind}) declared")));
            },
            Command::Bind { queue, exchange, routing_key, args } => {
                let ch = self.channel().await?;
                ch.queue_bind(
                    queue.as_str().into(),
                    exchange.as_str().into(),
                    routing_key.as_str().into(),
                    QueueBindOptions::default(),
                    field_table(&args),
                )
                .await
                .map_err(|e| self.fail(format!("bind {queue:?} to {exchange:?}"), e))?;
                close(ch).await;
                sink.emit(Output::status(format!("bound {queue:?} to {exchange:?} with {routing_key:?}")));
            },
            Command::Unbind { queue, exchange, routing_key, args } => {
                let ch = self.channel().await?;
                ch.queue_unbind(
                    queue.as_str().into(),
                    exchange.as_str().into(),
                    routing_key.as_str().into(),
                    field_table(&args),
                )
                .await
                .map_err(|e| self.fail(format!("unbind {queue:?} from {exchange:?}"), e))?;
                close(ch).await;
                sink.emit(Output::status(format!("unbound {queue:?} from {exchange:?} ({routing_key:?})")));
            },
            Command::Purge { queue } => {
                let ch = self.channel().await?;
                let n = ch
                    .queue_purge(queue.as_str().into(), QueuePurgeOptions::default())
                    .await
                    .map_err(|e| self.fail(format!("purge {queue:?}"), e))?;
                close(ch).await;
                sink.emit(Output::status(format!("purged {n} messages from {queue:?}")));
            },
            Command::Delete { what, name, if_empty, if_unused } => {
                let ch = self.channel().await?;
                let status = match what {
                    Entity::Queue => {
                        let opts = QueueDeleteOptions { if_empty, if_unused, ..QueueDeleteOptions::default() };
                        let n = ch
                            .queue_delete(name.as_str().into(), opts)
                            .await
                            .map_err(|e| self.fail(format!("delete queue {name:?}"), e))?;
                        format!("deleted queue {name:?} ({n} messages)")
                    },
                    Entity::Exchange => {
                        let opts = ExchangeDeleteOptions { if_unused, ..ExchangeDeleteOptions::default() };
                        ch.exchange_delete(name.as_str().into(), opts)
                            .await
                            .map_err(|e| self.fail(format!("delete exchange {name:?}"), e))?;
                        format!("deleted exchange {name:?}")
                    },
                };
                close(ch).await;
                sink.emit(Output::status(status));
            },
            Command::Queues => {
                sink.emit(management::queues_table(&self.management()?.queues().await?));
            },
            Command::Exchanges => {
                sink.emit(management::exchanges_table(&self.management()?.exchanges().await?));
            },
            Command::Bindings { queue, exchange } => {
                let list = self.management()?.bindings(queue.as_deref(), exchange.as_deref()).await?;
                sink.emit(management::bindings_table(&list));
            },
            Command::Connections => {
                sink.emit(management::connections_table(&self.management()?.connections().await?));
            },
            Command::Overview => {
                let o = self.management()?.get("overview").await?;
                sink.emit(Output::text_as(serde_json::to_string_pretty(&o).unwrap_or_default(), "json"));
            },
        }
        Ok(())
    }

    /// Publish with publisher confirms and `mandatory`, so an unroutable
    /// message is reported rather than silently dropped.
    async fn publish(&self, p: Publish) -> Result<Output> {
        let ch = self.channel().await?;
        ch.confirm_select(ConfirmSelectOptions::default())
            .await
            .map_err(|e| self.fail("confirm.select", e))?;
        let mut props = BasicProperties::default();
        if !p.headers.is_empty() {
            let mut t = FieldTable::default();
            for (k, v) in &p.headers {
                t.insert(k.as_str().into(), AMQPValue::LongString(LongString::from(v.as_str())));
            }
            props = props.with_headers(t);
        }
        if let Some(ct) = &p.content_type {
            props = props.with_content_type(ct.as_str().into());
        }
        if p.persistent {
            props = props.with_delivery_mode(2);
        }
        if let Some(pr) = p.priority {
            props = props.with_priority(pr);
        }
        if let Some(e) = &p.expiration {
            props = props.with_expiration(e.as_str().into());
        }
        if let Some(id) = &p.message_id {
            props = props.with_message_id(id.as_str().into());
        }
        if let Some(id) = &p.correlation_id {
            props = props.with_correlation_id(id.as_str().into());
        }
        if let Some(r) = &p.reply_to {
            props = props.with_reply_to(r.as_str().into());
        }
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        props = props.with_timestamp(ts);
        let target = if p.exchange.is_empty() {
            format!("queue {:?} (default exchange)", p.routing_key)
        } else {
            format!("exchange {:?} with routing key {:?}", p.exchange, p.routing_key)
        };
        let opts = BasicPublishOptions { mandatory: true, ..BasicPublishOptions::default() };
        let confirm = ch
            .basic_publish(p.exchange.as_str().into(), p.routing_key.as_str().into(), opts, &p.payload, props)
            .await
            .map_err(|e| self.fail(format!("publish to {target}"), e))?
            .await
            .map_err(|e| self.fail(format!("publish to {target}"), e))?;
        close(ch).await;
        let size = p.payload.len();
        match confirm {
            Confirmation::Ack(None) | Confirmation::NotRequested => {
                Ok(Output::status(format!("published {size} bytes to {target}")))
            },
            Confirmation::Ack(Some(ret)) => Ok(Output::notice(format!(
                "published {size} bytes to {target}, but no queue took it: {} {}",
                ret.reply_code,
                ret.reply_text.as_str()
            ))),
            Confirmation::Nack(_) => Err(Error::query(format!("the broker refused the message for {target} (nack)"))),
        }
    }

    /// Read `queue` into the sink. By default nothing is removed: every
    /// message read stays unacknowledged until the end, then all go back to
    /// the queue (nack with requeue, which may reorder them and marks them
    /// redelivered). With `--ack`, what was shown is acknowledged (removed).
    async fn consume(&self, queue: &str, opts: ReadOpts, settle: Settle, exec: &Exec) -> Result<()> {
        let ch = self.channel().await?;
        let bound = opts.bound(exec.max_rows);
        let state = Arc::new(Tags::default());
        // The highest delivery tag of each batch the sink took is "shown":
        // only those are acknowledged with --ack.
        let sink = {
            let (inner, state) = (exec.sink.clone(), state.clone());
            Sink::new(move |out| {
                let top = match &out {
                    Output::Messages(m) => m.iter().filter_map(|m| m.offset).max(),
                    _ => None,
                };
                let ok = inner.emit(out);
                if let (true, Some(tag)) = (ok, top) {
                    state.shown.fetch_max(tag as u64, Ordering::SeqCst);
                }
                ok
            })
        };
        let result = if opts.follow {
            let prefetch = if settle == Settle::Ack { 500 } else { 0 };
            ch.basic_qos(prefetch, BasicQosOptions::default()).await.map_err(|e| self.fail("basic.qos", e))?;
            let tag = format!("conduit-{}", unique());
            let consumer = ch
                .basic_consume(queue.into(), tag.as_str().into(), BasicConsumeOptions::default(), FieldTable::default())
                .await
                .map_err(|e| self.fail(format!("consume {queue:?}"), e))?;
            let deliveries =
                futures::stream::unfold((consumer, &ch, state.clone()), |(mut consumer, ch, state)| async move {
                    if settle == Settle::Ack
                        && let Err(e) = state.ack_shown(ch).await
                    {
                        return Some((Err(e), (consumer, ch, state)));
                    }
                    let next = consumer.next().await?;
                    let item = next.map(|d| {
                        state.fetched.fetch_max(d.delivery_tag, Ordering::SeqCst);
                        message(queue, &d)
                    });
                    Some((item.map_err(|e| self.fail(format!("consume {queue:?}"), e)), (consumer, ch, state)))
                });
            read::pump(deliveries, bound, &sink).await
        } else {
            let wait = command::waits_when_empty(&opts);
            let gets = futures::stream::unfold((&ch, state.clone()), |(ch, state)| async move {
                loop {
                    if settle == Settle::Ack
                        && let Err(e) = state.ack_shown(ch).await
                    {
                        return Some((Err(e), (ch, state)));
                    }
                    match ch.basic_get(queue.into(), BasicGetOptions { no_ack: false }).await {
                        Ok(Some(got)) => {
                            state.fetched.fetch_max(got.delivery.delivery_tag, Ordering::SeqCst);
                            return Some((Ok(message(queue, &got.delivery)), (ch, state)));
                        },
                        Ok(None) if wait.is_some() => tokio::time::sleep(EMPTY_POLL).await,
                        Ok(None) => return None,
                        Err(e) => return Some((Err(self.fail(format!("get from {queue:?}"), e)), (ch, state))),
                    }
                }
            });
            read::pump(gets, bound, &sink).await
        };
        // Settle: acknowledge what was shown (--ack), put back the rest.
        let settled = if self.conn.status().connected() { self.settle(&ch, &state, settle).await } else { Ok(()) };
        close(ch).await;
        let (count, end) = result?;
        settled?;
        if end != End::Cancelled {
            let empty_queue = !opts.follow && end == End::Closed && count == 0;
            if empty_queue {
                exec.sink.emit(Output::status(format!("queue {queue:?} is empty")));
            } else {
                read::report(&exec.sink, bound, count, end);
            }
        }
        Ok(())
    }
}

impl AmqpDriver {
    /// After a read: acknowledge what was shown (with `--ack`), then put
    /// back everything else it received.
    async fn settle(&self, ch: &Channel, state: &Tags, settle: Settle) -> Result<()> {
        if settle == Settle::Ack {
            state.ack_shown(ch).await?;
        }
        let (fetched, acked) = (state.fetched.load(Ordering::SeqCst), state.acked.load(Ordering::SeqCst));
        if fetched > acked {
            let opts = BasicNackOptions { multiple: true, requeue: true };
            ch.basic_nack(fetched, opts).await.map_err(|e| self.fail("requeue", e))?;
        }
        Ok(())
    }
}

/// The delivery tags a read has seen on its channel.
#[derive(Default)]
struct Tags {
    /// The highest received.
    fetched: AtomicU64,
    /// The highest the sink took.
    shown: AtomicU64,
    /// The highest acknowledged.
    acked: AtomicU64,
}

impl Tags {
    /// Acknowledge everything shown and not yet acknowledged.
    async fn ack_shown(&self, ch: &Channel) -> Result<()> {
        let shown = self.shown.load(Ordering::SeqCst);
        if shown > self.acked.load(Ordering::SeqCst) {
            ch.basic_ack(shown, BasicAckOptions { multiple: true })
                .await
                .map_err(|e| Error::query(format!("ack: {e}")))?;
            self.acked.store(shown, Ordering::SeqCst);
        }
        Ok(())
    }
}

#[async_trait]
impl Driver for AmqpDriver {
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
        let _ = tokio::time::timeout(Duration::from_secs(5), self.conn.close(200, "bye".into())).await;
        Ok(())
    }
}

/// Close a channel (bounded; dropping it closes it anyway).
async fn close(ch: Channel) {
    let _ = tokio::time::timeout(Duration::from_secs(5), ch.close(200, "OK".into())).await;
}

/// A delivery as a message: the routing key as the key, the delivery tag
/// as the offset, the properties and AMQP headers as headers.
pub(crate) fn message(queue: &str, d: &Delivery) -> Message {
    let p = &d.properties;
    let mut headers: Vec<(String, Value)> = Vec::new();
    let mut add = |k: &str, v: Option<String>| {
        if let Some(v) = v {
            headers.push((k.to_owned(), Value::Text(v)));
        }
    };
    add("exchange", (!d.exchange.as_str().is_empty()).then(|| d.exchange.to_string()));
    add("content-type", p.content_type().as_ref().map(ShortString::to_string));
    add("message-id", p.message_id().as_ref().map(ShortString::to_string));
    add("correlation-id", p.correlation_id().as_ref().map(ShortString::to_string));
    add("reply-to", p.reply_to().as_ref().map(ShortString::to_string));
    add("expiration", p.expiration().as_ref().map(ShortString::to_string));
    add("type", p.kind().as_ref().map(ShortString::to_string));
    add("app-id", p.app_id().as_ref().map(ShortString::to_string));
    add("user-id", p.user_id().as_ref().map(ShortString::to_string));
    if let Some(m) = p.delivery_mode() {
        headers.push(("delivery-mode".into(), Value::Int(i64::from(*m))));
    }
    if let Some(pr) = p.priority() {
        headers.push(("priority".into(), Value::Int(i64::from(*pr))));
    }
    if d.redelivered {
        headers.push(("redelivered".into(), Value::Bool(true)));
    }
    if let Some(t) = p.headers() {
        headers.extend(t.inner().iter().map(|(k, v)| (k.to_string(), amqp_value(v))));
    }
    Message {
        source: queue.to_owned(),
        key: Some(Value::text(d.routing_key.as_str())),
        offset: i64::try_from(d.delivery_tag).ok(),
        timestamp: p.timestamp().and_then(|s| i64::try_from(s).ok()).map(|s| s * 1000),
        headers,
        payload: payload_value(&d.data),
        ..Message::default()
    }
}

/// An AMQP field value as a Conduit value.
pub(crate) fn amqp_value(v: &AMQPValue) -> Value {
    match v {
        AMQPValue::Boolean(b) => Value::Bool(*b),
        AMQPValue::ShortShortInt(n) => Value::Int(i64::from(*n)),
        AMQPValue::ShortShortUInt(n) => Value::Int(i64::from(*n)),
        AMQPValue::ShortInt(n) => Value::Int(i64::from(*n)),
        AMQPValue::ShortUInt(n) => Value::Int(i64::from(*n)),
        AMQPValue::LongInt(n) => Value::Int(i64::from(*n)),
        AMQPValue::LongUInt(n) => Value::Int(i64::from(*n)),
        AMQPValue::LongLongInt(n) => Value::Int(*n),
        AMQPValue::Float(f) => Value::Float(f64::from(*f)),
        AMQPValue::Double(f) => Value::Float(*f),
        AMQPValue::DecimalValue(d) => {
            let scale = u32::from(d.scale);
            let n = i64::from(d.value);
            Value::Decimal(if scale == 0 {
                n.to_string()
            } else {
                format!("{:.*}", scale as usize, n as f64 / 10f64.powi(scale as i32))
            })
        },
        AMQPValue::ShortString(s) => Value::text(s.as_str()),
        AMQPValue::LongString(s) => Value::from_bytes(s.as_bytes().to_vec()),
        AMQPValue::FieldArray(a) => Value::Array(a.as_slice().iter().map(amqp_value).collect()),
        AMQPValue::Timestamp(t) => Value::UInt(*t),
        AMQPValue::FieldTable(t) => {
            Value::Map(t.inner().iter().map(|(k, v)| (Value::text(k.as_str()), amqp_value(v))).collect())
        },
        AMQPValue::ByteArray(b) => Value::Bytes(b.as_slice().to_vec()),
        AMQPValue::Void => Value::Null,
    }
}

/// `--arg k=v` pairs as a field table: integers, booleans, else strings.
pub(crate) fn field_table(args: &[(String, String)]) -> FieldTable {
    let mut t = FieldTable::default();
    for (k, v) in args {
        let value = if let Ok(n) = v.parse::<i64>() {
            AMQPValue::LongLongInt(n)
        } else if let Ok(b) = v.parse::<bool>() {
            AMQPValue::Boolean(b)
        } else {
            AMQPValue::LongString(LongString::from(v.as_str()))
        };
        t.insert(k.as_str().into(), value);
    }
    t
}

fn exchange_kind(kind: &str) -> ExchangeKind {
    match kind {
        "direct" => ExchangeKind::Direct,
        "fanout" => ExchangeKind::Fanout,
        "topic" => ExchangeKind::Topic,
        "headers" => ExchangeKind::Headers,
        other => ExchangeKind::Custom(other.to_owned()),
    }
}

/// A short random id (consumer tags).
fn unique() -> String {
    use std::hash::{BuildHasher as _, Hasher as _};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("{:016x}", h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_and_args() {
        let t = field_table(&[("n".into(), "10".into()), ("b".into(), "true".into()), ("s".into(), "quorum".into())]);
        assert_eq!(t.inner().get("n"), Some(&AMQPValue::LongLongInt(10)));
        assert_eq!(t.inner().get("b"), Some(&AMQPValue::Boolean(true)));
        assert_eq!(amqp_value(t.inner().get("s").unwrap()), Value::text("quorum"));
        assert_eq!(amqp_value(&AMQPValue::Void), Value::Null);
        assert!(matches!(exchange_kind("x-delayed-message"), ExchangeKind::Custom(k) if k == "x-delayed-message"));
        assert!(matches!(exchange_kind("topic"), ExchangeKind::Topic));
    }
}
