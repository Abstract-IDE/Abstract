//! How the driver describes itself to the plugin.

use crate::core::{ConnUrl, ConnectFuture, Driver, DriverInfo, Kind, StatementStyle};
use crate::drivers::mysql::driver::MySql;

/// MySQL and MariaDB (`mysql://`, `mariadb://`).
pub const DRIVER: DriverInfo = DriverInfo {
    name: "MySQL",
    schemes: &["mysql", "mariadb"],
    kind: Kind::Sql,
    filetype: "mysql",
    statements: StatementStyle::Sql,
    example: "mysql://user:password@localhost:3306/app?ssl-mode=preferred",
    help: "",
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move { Ok(Box::new(MySql::connect(&url).await?) as Box<dyn Driver>) })
}
