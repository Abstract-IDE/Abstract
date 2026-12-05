//! Conduit's driver for Apache Kafka (and Redpanda).
//!
//! Speaks the Kafka wire protocol itself (the message types come from
//! `kafka-protocol`): a connection per broker, requests routed to partition
//! leaders and group coordinators, SASL (PLAIN, SCRAM-SHA-256/512) and TLS
//! (rustls). Commands are one per line ([`command`]): list and describe
//! topics, brokers and consumer groups (with lag), consume (bounded or
//! following), produce, create and delete topics, commit group offsets.

mod admin;
mod api;
mod client;
mod codes;
pub mod command;
mod complete;
pub mod config;
mod conn;
mod consume;
mod driver;
mod info;
pub mod offset;
mod partitioner;
mod produce;
mod sasl;
mod time;
mod tls;
mod topology;
mod tree;

pub use driver::Kafka;
pub use info::{DRIVER, HELP};
