//! The connection: a session for statements, a second client for metadata.

use std::time::{Duration, Instant};

use futures::TryStreamExt;
use tiberius::{QueryItem, ToSql};
use tokio::sync::Mutex;

use crate::core::{Completion, ConnUrl, Driver, Exec, Node, Result, async_trait};
use crate::drivers::mssql::{
    client::{self, Client},
    error,
    options::Options,
    run, schema, types,
};

/// A client idle longer than this is checked before use (and reopened if
/// the server dropped it).
const IDLE: Duration = Duration::from_secs(60);

/// A SQL Server connection.
pub struct MsSql {
    options: Options,
    /// The statement session. Taken out while a statement runs: a run that
    /// is dropped half-way drops its client with it, and the next one
    /// reconnects instead of reading the rest of a stale response.
    session: Mutex<Option<Idle>>,
    /// The client for the sidebar and completions (opened on first use,
    /// taken out the same way).
    meta: Mutex<Option<Idle>>,
}

/// A client waiting for the next call.
struct Idle {
    client: Client,
    since: Instant,
}

impl MsSql {
    /// Connect to `url` (the session opens now, so a bad address or password
    /// fails here).
    pub async fn connect(url: &ConnUrl) -> Result<Self> {
        let options = Options::parse(url)?;
        let session = client::open(&options).await?;
        let session = Idle { client: session, since: Instant::now() };
        Ok(Self { options, session: Mutex::new(Some(session)), meta: Mutex::new(None) })
    }

    /// The client in `slot`, checked when it sat idle long, or a new one.
    async fn take(&self, slot: &mut Option<Idle>) -> Result<Client> {
        if let Some(mut idle) = slot.take()
            && (idle.since.elapsed() < IDLE || alive(&mut idle.client).await)
        {
            return Ok(idle.client);
        }
        client::open(&self.options).await
    }

    /// Run a metadata query with `params` (`@P1`, `@P2`…) and return each
    /// cell as text (`None` for NULL).
    pub(crate) async fn rows(&self, sql: &str, params: &[&str]) -> Result<Vec<Vec<Option<String>>>> {
        let mut slot = self.meta.lock().await;
        let mut client = self.take(&mut slot).await?;
        let result = query(&mut client, sql, params).await;
        if !matches!(&result, Err(e) if e.is_connection()) {
            *slot = Some(Idle { client, since: Instant::now() });
        }
        result
    }
}

/// Whether `client` still answers.
async fn alive(client: &mut Client) -> bool {
    match client.simple_query("SELECT 1").await {
        Ok(stream) => stream.into_row().await.is_ok(),
        Err(_) => false,
    }
}

async fn query(client: &mut Client, sql: &str, params: &[&str]) -> Result<Vec<Vec<Option<String>>>> {
    let params: Vec<&dyn ToSql> = params.iter().map(|p| p as &dyn ToSql).collect();
    let mut stream = client.query(sql, &params).await.map_err(error::map)?;
    let mut rows = Vec::new();
    while let Some(item) = stream.try_next().await.map_err(error::map)? {
        if let QueryItem::Row(row) = item {
            let types: Vec<_> = row.columns().iter().map(|c| c.column_type()).collect();
            rows.push(
                row.into_iter()
                    .zip(types)
                    .map(|(d, ty)| {
                        let v = types::value(ty, d);
                        (!v.is_null()).then(|| v.to_string())
                    })
                    .collect(),
            );
        }
    }
    Ok(rows)
}

#[async_trait]
impl Driver for MsSql {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let mut slot = self.session.lock().await;
        let mut client = self.take(&mut slot).await?;
        let result = run::statement(&mut client, statement, exec).await;
        if !matches!(&result, Err(e) if e.is_connection()) {
            *slot = Some(Idle { client, since: Instant::now() });
        }
        result
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        schema::children(self, path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        schema::completions(self).await
    }

    async fn close(&self) -> Result<()> {
        for slot in [&self.session, &self.meta] {
            if let Some(idle) = slot.lock().await.take() {
                let _ = idle.client.close().await;
            }
        }
        Ok(())
    }
}
