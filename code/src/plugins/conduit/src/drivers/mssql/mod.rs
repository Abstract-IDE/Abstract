//! Conduit's driver for Microsoft SQL Server (and Azure SQL), over
//! `tiberius`.
//!
//! Statements run on one session connection, so `USE`, `SET` and open
//! transactions carry from one statement to the next; the sidebar and
//! completions use a second connection, so they never wait behind a long
//! query. SQL Server authentication only (user and password).

mod client;
mod driver;
mod error;
mod info;
mod options;
mod quote;
mod run;
mod schema;
mod types;

pub use info::DRIVER;
