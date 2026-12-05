//! How the driver describes itself to the plugin.

use crate::core::{ConnUrl, ConnectFuture, Driver, DriverInfo, Kind, StatementStyle};
use crate::drivers::clickhouse::driver::ClickHouse;

/// ClickHouse over HTTP (`clickhouse://`), or HTTPS (`clickhouses://`,
/// `clickhouse+https://`, `?secure=true`).
pub const DRIVER: DriverInfo = DriverInfo {
    name: "ClickHouse",
    schemes: &["clickhouse", "clickhouses", "clickhouse+http", "clickhouse+https"],
    kind: Kind::Sql,
    filetype: "sql",
    statements: StatementStyle::Sql,
    example: "clickhouse://default:password@localhost:8123/default",
    help: "",
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move { Ok(Box::new(ClickHouse::connect(&url).await?) as Box<dyn Driver>) })
}
