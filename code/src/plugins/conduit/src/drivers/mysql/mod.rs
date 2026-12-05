//! Conduit's driver for MySQL and MariaDB, over `mysql_async`.
//!
//! Statements run on one session connection, so `USE`, `SET @x` and open
//! transactions carry from one statement to the next; the sidebar and
//! completions read `information_schema` on a small pool of their own, so
//! they never wait behind a long query.

mod driver;
mod error;
mod info;
mod options;
mod quote;
mod run;
mod schema;
mod tls;
mod types;

pub use info::DRIVER;
