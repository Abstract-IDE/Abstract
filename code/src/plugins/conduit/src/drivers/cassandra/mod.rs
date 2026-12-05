//! Conduit's driver for Apache Cassandra and ScyllaDB.
//!
//! Connects with the pure-Rust `scylla` driver and runs CQL, page by page
//! up to the row limit. `DESCRIBE` is answered here from `system_schema`
//! (as cqlsh does), so it works on every server version.

mod client;
mod config;
mod convert;
mod describe;
mod info;
mod schema;
mod tls;
mod tree;

pub use info::DRIVER;
