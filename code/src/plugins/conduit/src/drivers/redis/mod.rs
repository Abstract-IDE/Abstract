//! Conduit's driver for Redis, Redis Cluster and Sentinel (and Valkey, KeyDB).
//!
//! One line is one command, tokenized like `redis-cli`; any command runs as
//! typed, and its reply is rendered by what it is: a status, a table (with
//! proper columns for hashes, sorted sets, streams, scans…), text or JSON.
//! On top of that: `show <key>` for any type, `find <pattern>`, live
//! `SUBSCRIBE` / `PSUBSCRIBE` / `SSUBSCRIBE` / `MONITOR` streams, `SELECT`
//! remembered like a console, and `@<db>` / `@<host>:<port>` targets for a
//! single command. In a cluster, commands are routed by key and `KEYS`,
//! `SCAN`, `DBSIZE`, `INFO`, `PING` run on every master. The sidebar groups
//! keys into folders by a delimiter.

mod cluster;
mod commands;
mod config;
mod conn;
mod driver;
mod error;
mod info;
mod keys;
mod reply;
mod show;
mod stream;
mod tree;

pub use driver::RedisDriver;
pub use info::DRIVER;
