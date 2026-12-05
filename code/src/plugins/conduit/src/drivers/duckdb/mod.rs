//! Conduit's driver for DuckDB.
//!
//! One `duckdb` connection (DuckDB compiled in, with its JSON and Parquet
//! extensions), used from blocking threads: DuckDB calls block, and the
//! plugin's runtime must not. Results stream as Arrow batches, so a query
//! stops at the row limit instead of materializing everything; a run that
//! is dropped interrupts the query it started.

mod driver;
mod exec;
mod runner;
mod schema;
mod sql;
mod types;
mod url;

pub use driver::DRIVER;
