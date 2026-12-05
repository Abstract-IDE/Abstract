//! The drivers built in (one cargo feature each), and finding the one for a
//! URL.

use crate::core::{ConnUrl, DriverInfo};

/// Every driver this build has.
// One `push` per feature: a `vec![]` literal can't leave out the drivers not
// built.
#[allow(unused_mut, clippy::vec_init_then_push)]
pub fn all() -> Vec<DriverInfo> {
    let mut out: Vec<DriverInfo> = Vec::new();
    #[cfg(feature = "sqlite")]
    out.push(super::sqlite::DRIVER);
    #[cfg(feature = "postgres")]
    out.push(super::postgres::DRIVER);
    #[cfg(feature = "mysql")]
    out.push(super::mysql::DRIVER);
    #[cfg(feature = "mssql")]
    out.push(super::mssql::DRIVER);
    #[cfg(feature = "clickhouse")]
    out.push(super::clickhouse::DRIVER);
    #[cfg(feature = "duckdb")]
    out.push(super::duckdb::DRIVER);
    #[cfg(feature = "cassandra")]
    out.push(super::cassandra::DRIVER);
    #[cfg(feature = "mongodb")]
    out.push(super::mongodb::DRIVER);
    #[cfg(feature = "elasticsearch")]
    out.push(super::elasticsearch::DRIVER);
    #[cfg(feature = "redis")]
    out.push(super::redis::DRIVER);
    #[cfg(feature = "kafka")]
    out.push(super::kafka::DRIVER);
    #[cfg(feature = "nats")]
    out.push(super::nats::DRIVER);
    #[cfg(feature = "amqp")]
    out.push(super::amqp::DRIVER);
    #[cfg(feature = "mqtt")]
    out.push(super::mqtt::DRIVER);
    out
}

/// The driver taking URLs with `scheme` (lowercase).
pub fn for_scheme(scheme: &str) -> Option<DriverInfo> {
    all().into_iter().find(|d| d.schemes.contains(&scheme))
}

/// The driver for `url`, when it parses and its scheme is known.
pub fn for_url(url: &str) -> Option<(ConnUrl, DriverInfo)> {
    let parsed = ConnUrl::parse(url).ok()?;
    let info = for_scheme(&parsed.scheme)?;
    Some((parsed, info))
}

/// Whether `s` looks like a URL some driver takes (`postgres://…`,
/// `sqlite:app.db`): its scheme is known.
pub fn is_url(s: &str) -> bool {
    s.split_once(':').is_some_and(|(scheme, _)| for_scheme(&scheme.to_ascii_lowercase()).is_some())
}
