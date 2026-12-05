//! Conduit's driver for NATS and JetStream.
//!
//! Core NATS (publish, subscribe, request/reply) and JetStream (streams,
//! consumers, stored messages, KV buckets) over
//! [async-nats](https://docs.rs/async-nats), one command per line. The
//! command language and URL forms are in [`DRIVER`]'s help and the README.

mod command;
mod driver;
mod info;
mod jetstream;
mod message;
mod options;
mod time;
mod tree;

// The options and read loop shared with the other brokers.
use super::broker::{args, read};

pub use driver::NatsDriver;
pub use info::DRIVER;
