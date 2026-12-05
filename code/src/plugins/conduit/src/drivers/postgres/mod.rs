//! Conduit's driver for PostgreSQL (and CockroachDB, Redshift, other
//! Postgres-protocol servers).
//!
//! `tokio-postgres` on the plugin's runtime, TLS through rustls. Statements
//! run through the simple query protocol, so every value arrives in the
//! server's own text format (dates in its `DateStyle`, timestamps in its
//! time zone); a `Describe` of the statement first gives the column types
//! that turn that text into typed values.

mod config;
mod driver;
mod exec;
mod schema;
mod sql;
mod tls;
mod types;

pub use driver::DRIVER;
