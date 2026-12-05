//! How the driver describes itself to the plugin.

use crate::core::{ConnUrl, ConnectFuture, Driver, DriverInfo, Kind, StatementStyle};
use crate::drivers::mssql::driver::MsSql;

/// Microsoft SQL Server (`sqlserver://`, `mssql://`).
pub const DRIVER: DriverInfo = DriverInfo {
    name: "SQL Server",
    schemes: &["sqlserver", "mssql"],
    kind: Kind::Sql,
    filetype: "sql",
    statements: StatementStyle::Sql,
    example: "sqlserver://sa:password@localhost:1433/master?trustServerCertificate=true",
    help: "",
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move { Ok(Box::new(MsSql::connect(&url).await?) as Box<dyn Driver>) })
}
