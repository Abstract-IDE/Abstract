//! The connection: a scylla `Session`, and running CQL page by page.

use std::sync::Arc;

use futures::TryStreamExt;

use crate::core::{Completion, ConnUrl, ConnectFuture, Driver, Error, Exec, Node, Output, Result, Table, async_trait};
use scylla::{
    client::{execution_profile::ExecutionProfile, session::Session, session_builder::SessionBuilder},
    errors::{ExecutionError, NewSessionError, PagerExecutionError, RequestAttemptError},
    frame::protocol_features::ProtocolFeatures,
    policies::load_balancing::DefaultPolicy,
    response::{PagingState, PagingStateResponse},
    statement::Statement,
    value::Row,
};

use crate::drivers::cassandra::{config::Config, convert, describe, tls};

/// Rows asked for per page (at most; fewer when `max_rows` is smaller).
const PAGE_SIZE: i32 = 1000;

/// A connection to a Cassandra or ScyllaDB cluster.
pub(crate) struct Cassandra {
    pub(crate) session: Session,
}

/// Connect to `url` (`cassandra://` or `scylla://`).
pub(crate) fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move {
        let config = Config::from_url(&url)?;
        let driver: Box<dyn Driver> = Box::new(Cassandra::connect(&config).await?);
        Ok(driver)
    })
}

impl Cassandra {
    async fn connect(config: &Config) -> Result<Self> {
        let mut profile = ExecutionProfile::builder().request_timeout(Some(config.timeout));
        if let Some(c) = config.consistency {
            profile = profile.consistency(c);
        }
        if let Some(dc) = &config.local_dc {
            profile = profile.load_balancing_policy(DefaultPolicy::builder().prefer_datacenter(dc.clone()).build());
        }
        let mut builder = SessionBuilder::new()
            .known_nodes(&config.nodes)
            .connection_timeout(config.timeout.min(std::time::Duration::from_secs(10)))
            .default_execution_profile_handle(profile.build().into_handle());
        if let Some((user, pass)) = &config.credentials {
            builder = builder.user(user, pass);
        }
        if let Some(ks) = &config.keyspace {
            builder = builder.use_keyspace(ks, true);
        }
        if config.tls {
            builder = builder.tls_context(Some(Arc::new(tls::client_config(config)?)));
        }
        let session = builder.build().await.map_err(|e| match e {
            NewSessionError::UseKeyspaceError(e) => Error::connection(format!("keyspace: {e}")),
            other => Error::connection(other),
        })?;
        Ok(Self { session })
    }

    /// Run one CQL statement, fetching pages until `max_rows`.
    async fn query(&self, cql: &str, exec: &Exec) -> Result<()> {
        let page = i32::try_from(exec.max_rows.saturating_add(1)).unwrap_or(PAGE_SIZE).clamp(1, PAGE_SIZE);
        let statement = Statement::new(cql).with_page_size(page);
        let mut state = PagingState::start();
        let mut table: Option<Table> = None;
        loop {
            let (result, paging) =
                self.session.query_single_page(statement.clone(), &[], state).await.map_err(execution_error)?;
            if table.is_none() {
                for w in result.warnings() {
                    exec.sink.emit(Output::notice(w));
                }
            }
            if !result.is_rows() {
                exec.sink.emit(Output::status(status_text(cql)));
                return Ok(());
            }
            let rows = result.into_rows_result().map_err(Error::query)?;
            let t = table.get_or_insert_with(|| {
                let mut t = Table::new(
                    rows.column_specs()
                        .iter()
                        .map(|c| crate::core::Column::typed(c.name(), convert::type_name(c.typ()))),
                );
                t.title = None;
                t
            });
            for row in rows.rows::<Row>().map_err(Error::query)? {
                let row = row.map_err(Error::query)?;
                if t.rows.len() >= exec.max_rows {
                    t.truncated = true;
                    break;
                }
                t.push(row.columns.iter().map(|c| convert::cell(c.as_ref())).collect());
            }
            match paging {
                PagingStateResponse::HasMorePages { state: next } if !t.truncated => state = next,
                _ => break,
            }
        }
        if let Some(t) = table {
            exec.sink.emit(t);
        }
        Ok(())
    }
}

/// What a statement without rows did (`INSERT`, `CREATE TABLE`, `USE ks`).
fn status_text(cql: &str) -> String {
    let words: Vec<String> = cql.split_whitespace().take(3).map(str::to_uppercase).collect();
    match words.first().map(String::as_str) {
        Some("USE") => format!("now using keyspace {}", cql.split_whitespace().nth(1).unwrap_or("").trim_matches('"')),
        Some("CREATE" | "ALTER" | "DROP") => {
            let n = if words.get(1).is_some_and(|w| w == "MATERIALIZED" || w == "CUSTOM") { 3 } else { 2 };
            format!("{} OK", words.iter().take(n).cloned().collect::<Vec<_>>().join(" "))
        },
        Some(first) => format!("{first} OK"),
        None => "OK".to_owned(),
    }
}

/// A failed request as a Conduit error: server errors with their CQL error
/// name and code, broken connections as connection errors.
pub(crate) fn execution_error(e: ExecutionError) -> Error {
    match e {
        ExecutionError::LastAttemptError(RequestAttemptError::DbError(db, msg)) => {
            let code = db.code(&ProtocolFeatures::default());
            let name = format!("{db:?}");
            let name = name.split([' ', '{', '(']).next().unwrap_or("Error");
            Error::query(format!("{msg} ({name}, 0x{code:04X})"))
        },
        ExecutionError::LastAttemptError(
            RequestAttemptError::BrokenConnectionError(_) | RequestAttemptError::UnableToAllocStreamId,
        )
        | ExecutionError::ConnectionPoolError(_)
        | ExecutionError::EmptyPlan => Error::connection(e),
        ExecutionError::BadQuery(b) => Error::parse(b),
        other => Error::query(other),
    }
}

impl Cassandra {
    /// Every row of an internal query (schema tables), all pages.
    pub(crate) async fn rows(&self, cql: &str) -> Result<Vec<Row>> {
        let pager = self.session.query_iter(cql, &[]).await.map_err(|e| match e {
            PagerExecutionError::NextPageError(n) => Error::query(n),
            other => Error::query(other),
        })?;
        let mut stream = pager.rows_stream::<Row>().map_err(Error::query)?;
        let mut out = Vec::new();
        while let Some(row) = stream.try_next().await.map_err(Error::query)? {
            out.push(row);
        }
        Ok(out)
    }
}

/// Column `i` of a schema row as text (empty when null or not text).
pub(crate) fn text(row: &Row, i: usize) -> String {
    match row.columns.get(i).and_then(Option::as_ref) {
        Some(scylla::value::CqlValue::Text(s) | scylla::value::CqlValue::Ascii(s)) => s.clone(),
        Some(other) => convert::cell(Some(other)).to_string(),
        None => String::new(),
    }
}

/// `s` as a CQL string literal (`'it''s'`).
pub(crate) fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// `name` as a CQL identifier, quoted (`"Orders"`).
pub(crate) fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

#[async_trait]
impl Driver for Cassandra {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        if let Some(out) = describe::run(self, statement).await? {
            exec.sink.emit(out);
            return Ok(());
        }
        self.query(statement, exec).await
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        self.tree(path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        self.complete().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses() {
        assert_eq!(status_text("insert into t (a) values (1)"), "INSERT OK");
        assert_eq!(status_text("CREATE TABLE t (a int primary key)"), "CREATE TABLE OK");
        assert_eq!(status_text("create materialized view v as select…"), "CREATE MATERIALIZED VIEW OK");
        assert_eq!(status_text("USE \"Shop\""), "now using keyspace Shop");
    }
}
