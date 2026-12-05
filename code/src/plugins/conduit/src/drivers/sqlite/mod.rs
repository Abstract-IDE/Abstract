//! Conduit's driver for SQLite.
//!
//! One `rusqlite` connection (SQLite compiled in), used from blocking
//! threads: SQLite calls block, and the plugin's runtime must not. A run
//! that is dropped interrupts the statement it started (`sqlite3_interrupt`),
//! so a long query doesn't hold the connection after the user stopped it.

mod driver;
mod exec;
mod runner;
mod schema;
mod sql;
mod url;

pub use driver::DRIVER;
