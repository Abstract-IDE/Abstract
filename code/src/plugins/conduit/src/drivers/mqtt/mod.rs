//! Conduit's driver for MQTT brokers (Mosquitto, EMQX, HiveMQ…).
//!
//! MQTT 3.1.1 and 5 over [rumqttc](https://docs.rs/rumqttc): publish,
//! subscribe (bounded or followed), retained messages, and topic discovery
//! by listening briefly, one command per line. The command language and URL
//! forms are in [`DRIVER`]'s help and the README.

mod command;
mod driver;
mod info;
mod options;
mod session;
mod tree;

// The options and read loop shared with the other brokers.
use super::broker::{args, read};

pub use driver::MqttDriver;
pub use info::DRIVER;
