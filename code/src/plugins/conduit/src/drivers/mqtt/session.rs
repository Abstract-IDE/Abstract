//! One MQTT connection for one command, over MQTT 3.1.1 or 5.
//!
//! rumqttc's event loop only makes progress while it is polled, so a
//! session is driven by the command using it: open (until CONNACK), queue a
//! publish or subscribe and poll until it is acknowledged, poll for incoming
//! messages, disconnect. Dropping a session drops its socket.

use std::time::Duration;

use crate::core::{Error, Message, Result, Value};
use bytes::Bytes;
use rumqttc::{TlsConfiguration, Transport, v5};

use crate::drivers::mqtt::{
    args::payload_value,
    options::{Protocol, Settings},
};

/// The largest packet accepted or sent (the protocol's maximum).
const MAX_PACKET: usize = 268_435_455;

/// A message to publish.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outgoing {
    pub topic: String,
    pub payload: Vec<u8>,
    pub qos: u8,
    pub retain: bool,
    /// MQTT 5 user properties.
    pub headers: Vec<(String, String)>,
    /// MQTT 5 content type.
    pub content_type: Option<String>,
}

/// A received publish.
#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub message: Message,
    pub retain: bool,
}

/// An open connection.
pub enum Session {
    // Boxed: the event loops are large, and of different sizes.
    V4 { client: rumqttc::AsyncClient, events: Box<rumqttc::EventLoop> },
    V5 { client: v5::AsyncClient, events: Box<v5::EventLoop> },
}

/// What a poll brought, protocol-neutral.
enum Event {
    ConnAck(std::result::Result<(), String>),
    Publish(Incoming),
    /// Each filter's outcome.
    SubAck(Vec<std::result::Result<(), String>>),
    /// A QoS 1/2 publish was acknowledged (or refused).
    PubDone(std::result::Result<(), String>),
    /// A QoS 0 publish was written.
    Written,
    Other,
}

impl Session {
    /// Connect with `settings` and wait for the CONNACK.
    pub async fn open(settings: &Settings) -> Result<Self> {
        let id = settings.next_client_id();
        let transport = if settings.tls {
            Some(Transport::tls_with_config(TlsConfiguration::Rustls(settings.tls_config()?)))
        } else {
            None
        };
        let keep_alive = settings.keep_alive.max(Duration::from_secs(5));
        let mut session = match settings.protocol {
            Protocol::V4 => {
                let mut o = rumqttc::MqttOptions::new(id, &settings.host, settings.port);
                o.set_keep_alive(keep_alive).set_clean_session(true).set_max_packet_size(MAX_PACKET, MAX_PACKET);
                if let Some((u, p)) = &settings.credentials {
                    o.set_credentials(u, p);
                }
                if let Some(t) = transport {
                    o.set_transport(t);
                }
                let (client, mut events) = rumqttc::AsyncClient::new(o, 16);
                events.network_options.set_connection_timeout(settings.connect_timeout.as_secs().max(1));
                Self::V4 { client, events: Box::new(events) }
            },
            Protocol::V5 => {
                let mut o = v5::MqttOptions::new(id, &settings.host, settings.port);
                o.set_keep_alive(keep_alive)
                    .set_clean_start(true)
                    .set_max_packet_size(Some(MAX_PACKET as u32))
                    .set_connection_timeout(settings.connect_timeout.as_secs().max(1));
                if let Some((u, p)) = &settings.credentials {
                    o.set_credentials(u, p);
                }
                if let Some(t) = transport {
                    o.set_transport(t);
                }
                let (client, events) = v5::AsyncClient::new(o, 16);
                Self::V5 { client, events: Box::new(events) }
            },
        };
        let target = format!("{}:{}", settings.host, settings.port);
        let connack = async {
            loop {
                if let Event::ConnAck(r) = session.poll().await? {
                    return r.map_err(|e| Error::connection(format!("{target} refused the connection: {e}")));
                }
            }
        };
        match tokio::time::timeout(settings.connect_timeout + Duration::from_secs(1), connack).await {
            Ok(Ok(())) => Ok(session),
            Ok(Err(e)) => Err(match e {
                Error::Connection(m) if !m.contains(&target) => Error::connection(format!("{target}: {m}")),
                other => other,
            }),
            Err(_) => Err(Error::connection(format!("{target}: no CONNACK within {:?}", settings.connect_timeout))),
        }
    }

    /// Publish `msg` and wait until it is written (QoS 0) or acknowledged.
    pub async fn publish(&mut self, msg: Outgoing) -> Result<()> {
        let sent = match self {
            Self::V4 { client, .. } => {
                if !msg.headers.is_empty() || msg.content_type.is_some() {
                    return Err(Error::parse("--header and --content-type need MQTT 5 (add ?protocol=5 to the URL)"));
                }
                client
                    .publish(msg.topic.clone(), qos4(msg.qos), msg.retain, msg.payload)
                    .await
                    .map_err(|e| e.to_string())
            },
            Self::V5 { client, .. } => {
                let props = v5::mqttbytes::v5::PublishProperties {
                    user_properties: msg.headers.clone(),
                    content_type: msg.content_type.clone(),
                    ..Default::default()
                };
                client
                    .publish_with_properties(msg.topic.clone(), qos5(msg.qos), msg.retain, msg.payload, props)
                    .await
                    .map_err(|e| e.to_string())
            },
        };
        sent.map_err(|e| Error::query(format!("publish to {}: {e}", msg.topic)))?;
        loop {
            match self.poll().await? {
                Event::Written if msg.qos == 0 => return Ok(()),
                Event::PubDone(r) if msg.qos > 0 => {
                    return r.map_err(|e| Error::query(format!("publish to {} refused: {e}", msg.topic)));
                },
                _ => {},
            }
        }
    }

    /// Subscribe to `filters` at `qos` and wait for the SUBACK; a refused
    /// filter fails.
    pub async fn subscribe(&mut self, filters: &[String], qos: u8) -> Result<()> {
        let sent = match self {
            Self::V4 { client, .. } => client
                .subscribe_many(filters.iter().map(|f| rumqttc::SubscribeFilter::new(f.clone(), qos4(qos))))
                .await
                .map_err(|e| e.to_string()),
            Self::V5 { client, .. } => client
                .subscribe_many(filters.iter().map(|f| v5::mqttbytes::v5::Filter::new(f.clone(), qos5(qos))))
                .await
                .map_err(|e| e.to_string()),
        };
        sent.map_err(|e| Error::query(format!("subscribe: {e}")))?;
        loop {
            if let Event::SubAck(codes) = self.poll().await? {
                for (filter, code) in filters.iter().zip(codes) {
                    code.map_err(|e| Error::query(format!("subscribe to {filter:?} refused: {e}")))?;
                }
                return Ok(());
            }
        }
    }

    /// The next message received.
    pub async fn next(&mut self) -> Result<Incoming> {
        loop {
            if let Event::Publish(p) = self.poll().await? {
                return Ok(p);
            }
        }
    }

    /// Disconnect politely (bounded: the socket is dropped either way).
    pub async fn close(mut self) {
        let sent = match &self {
            Self::V4 { client, .. } => client.try_disconnect().is_ok(),
            Self::V5 { client, .. } => client.try_disconnect().is_ok(),
        };
        if sent {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), async { while self.poll().await.is_ok() {} }).await;
        }
    }

    async fn poll(&mut self) -> Result<Event> {
        match self {
            Self::V4 { events, .. } => {
                use rumqttc::{
                    ConnectReturnCode as C, Event as E, Outgoing as O, Packet as P, SubscribeReasonCode as S,
                };
                Ok(match events.poll().await.map_err(conn_error)? {
                    E::Incoming(P::ConnAck(ack)) => Event::ConnAck(match ack.code {
                        C::Success => Ok(()),
                        other => Err(format!("{other:?}")),
                    }),
                    E::Incoming(P::Publish(p)) => {
                        let message = message(p.topic, &p.payload, p.qos as u8, p.retain, Vec::new(), None);
                        Event::Publish(Incoming { message, retain: p.retain })
                    },
                    E::Incoming(P::SubAck(ack)) => Event::SubAck(
                        ack.return_codes
                            .into_iter()
                            .map(|c| match c {
                                S::Success(_) => Ok(()),
                                S::Failure => Err("not authorized or invalid filter".to_owned()),
                            })
                            .collect(),
                    ),
                    E::Incoming(P::PubAck(_) | P::PubComp(_)) => Event::PubDone(Ok(())),
                    E::Outgoing(O::Publish(0)) => Event::Written,
                    _ => Event::Other,
                })
            },
            Self::V5 { events, .. } => {
                use v5::{
                    Event as E,
                    mqttbytes::v5::{
                        ConnectReturnCode as C, Packet as P, PubAckReason, PubRecReason, SubscribeReasonCode as S,
                    },
                };
                Ok(match events.poll().await.map_err(conn_error5)? {
                    E::Incoming(P::ConnAck(ack)) => Event::ConnAck(match ack.code {
                        C::Success => Ok(()),
                        other => Err(format!("{other:?}")),
                    }),
                    E::Incoming(P::Publish(p)) => {
                        let topic = String::from_utf8_lossy(&p.topic).into_owned();
                        let (headers, content_type) = match p.properties {
                            Some(props) => (props.user_properties, props.content_type),
                            None => (Vec::new(), None),
                        };
                        let message = message(topic, &p.payload, p.qos as u8, p.retain, headers, content_type);
                        Event::Publish(Incoming { message, retain: p.retain })
                    },
                    E::Incoming(P::SubAck(ack)) => Event::SubAck(
                        ack.return_codes
                            .into_iter()
                            .map(|c| match c {
                                S::Success(_) => Ok(()),
                                other => Err(format!("{other:?}")),
                            })
                            .collect(),
                    ),
                    E::Incoming(P::PubAck(ack)) => Event::PubDone(match ack.reason {
                        PubAckReason::Success | PubAckReason::NoMatchingSubscribers => Ok(()),
                        other => Err(format!("{other:?}")),
                    }),
                    E::Incoming(P::PubRec(rec)) => match rec.reason {
                        PubRecReason::Success | PubRecReason::NoMatchingSubscribers => Event::Other,
                        other => Event::PubDone(Err(format!("{other:?}"))),
                    },
                    E::Incoming(P::PubComp(_)) => Event::PubDone(Ok(())),
                    E::Outgoing(rumqttc::Outgoing::Publish(0)) => Event::Written,
                    _ => Event::Other,
                })
            },
        }
    }
}

/// A received publish as a Conduit message: the QoS and retain flag, MQTT 5
/// content type and user properties as headers.
fn message(
    topic: String,
    payload: &Bytes,
    qos: u8,
    retain: bool,
    props: Vec<(String, String)>,
    content_type: Option<String>,
) -> Message {
    let mut headers = vec![("qos".to_owned(), Value::Int(i64::from(qos)))];
    if retain {
        headers.push(("retain".to_owned(), Value::Bool(true)));
    }
    if let Some(ct) = content_type {
        headers.push(("content-type".to_owned(), Value::Text(ct)));
    }
    headers.extend(props.into_iter().map(|(k, v)| (k, Value::Text(v))));
    Message { source: topic, headers, payload: payload_value(payload), ..Message::default() }
}

fn qos4(q: u8) -> rumqttc::QoS {
    match q {
        0 => rumqttc::QoS::AtMostOnce,
        1 => rumqttc::QoS::AtLeastOnce,
        _ => rumqttc::QoS::ExactlyOnce,
    }
}

fn qos5(q: u8) -> v5::mqttbytes::QoS {
    match q {
        0 => v5::mqttbytes::QoS::AtMostOnce,
        1 => v5::mqttbytes::QoS::AtLeastOnce,
        _ => v5::mqttbytes::QoS::ExactlyOnce,
    }
}

fn conn_error(e: rumqttc::ConnectionError) -> Error {
    match e {
        rumqttc::ConnectionError::ConnectionRefused(code) => Error::connection(format!("refused: {code:?}")),
        other => Error::connection(other),
    }
}

fn conn_error5(e: v5::ConnectionError) -> Error {
    match e {
        v5::ConnectionError::ConnectionRefused(code) => Error::connection(format!("refused: {code:?}")),
        other => Error::connection(other),
    }
}
