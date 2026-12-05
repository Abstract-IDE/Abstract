//! Conduit's driver for RabbitMQ and other AMQP 0-9-1 brokers.
//!
//! Publish, peek or consume, and declare topology over AMQP with
//! [lapin](https://docs.rs/lapin); list queues, exchanges, bindings and
//! connections through RabbitMQ's management HTTP API (AMQP can't list).
//! One command per line; the command language and URL forms are in
//! [`DRIVER`]'s help and the README.

mod command;
mod driver;
mod info;
mod management;
mod options;
mod tree;

// The options and read loop shared with the other brokers.
use super::broker::{args, read};

pub use driver::AmqpDriver;
pub use info::DRIVER;
