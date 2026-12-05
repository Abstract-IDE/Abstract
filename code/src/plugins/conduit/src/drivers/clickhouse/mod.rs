//! Conduit's driver for ClickHouse, over its HTTP interface.
//!
//! Every statement is one HTTP request; statements share a server session
//! (`session_id`), so `SET`, `USE` and temporary tables carry from one to
//! the next. Rows come as `JSONCompactEachRowWithNamesAndTypes`, read as
//! they stream in and cut off at the row limit.

mod client;
mod driver;
mod info;
mod options;
mod quote;
mod run;
mod schema;
mod types;

pub use info::DRIVER;
