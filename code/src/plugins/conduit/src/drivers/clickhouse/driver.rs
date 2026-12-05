//! The connection: statements in a server session, metadata outside it.

use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use reqwest::Response;
use tokio::sync::Mutex;

use crate::core::{Completion, ConnUrl, Driver, Error, Exec, Node, Output, Result, Value, async_trait};
use crate::drivers::clickhouse::{
    client::{Http, SESSION_IS_LOCKED, ServerError},
    options::Options,
    quote::ident,
    run::{self, Body},
    schema,
};

/// How often, and how long apart, a statement retries while its session is
/// still held by a run that was stopped (the server finishes it first).
const LOCKED_RETRIES: u32 = 10;
const LOCKED_WAIT: Duration = Duration::from_millis(300);

/// A ClickHouse server.
pub struct ClickHouse {
    http: Http,
    /// The statements' session; statements run one at a time in it.
    session: Mutex<Session>,
}

/// The server session statements run in.
struct Session {
    id: String,
    /// When its last statement ran (`None`: not used yet).
    used: Option<Instant>,
}

impl ClickHouse {
    /// Connect to `url`: checks the server answers and the login works.
    pub async fn connect(url: &ConnUrl) -> Result<Self> {
        let http = Http::new(Options::parse(url)?)?;
        match http.send("SELECT version()", None, &[]).await? {
            Ok(_) => Ok(Self { http, session: Mutex::new(Session { id: session_id(), used: None }) }),
            Err(e) => Err(Error::Connection(e.message)),
        }
    }

    /// Run a metadata query (outside the session) with query parameters
    /// (`("param_db", "x")` for `{db:String}`); every row.
    pub(crate) async fn rows(&self, sql: &str, params: &[(&str, &str)]) -> Result<Vec<Vec<Value>>> {
        let response = self.http.send(sql, None, params).await?.map_err(|e| Error::Query(e.message))?;
        match run::read(response, usize::MAX).await? {
            Body::Table(t) => Ok(t.rows),
            Body::Text { .. } | Body::Empty => Ok(Vec::new()),
        }
    }

    pub(crate) fn database(&self) -> Option<&str> {
        self.http.options().database.as_deref()
    }

    /// Send `sql` in the session: a new one when the server has let the old
    /// one expire (starting in the URL's database), waiting out a lock left
    /// by a stopped run; if it stays locked, a new one too (and say so).
    async fn send_in_session(&self, session: &mut Session, sql: &str, exec: &Exec) -> Result<Response> {
        let expired = session.used.is_none_or(|t| t.elapsed() >= self.http.session_timeout());
        if expired {
            self.start(session).await?;
        }
        for _ in 0..LOCKED_RETRIES {
            match self.http.send(sql, Some(&session.id), &[]).await? {
                Ok(response) => return Ok(response),
                Err(ServerError { code: Some(SESSION_IS_LOCKED), .. }) => tokio::time::sleep(LOCKED_WAIT).await,
                Err(e) => return Err(Error::Query(e.message)),
            }
        }
        self.start(session).await?;
        exec.sink.emit(Output::notice("the session was busy; this statement runs in a new one"));
        self.http.send(sql, Some(&session.id), &[]).await?.map_err(|e| Error::Query(e.message))
    }

    /// Start a new session, in the URL's database.
    async fn start(&self, session: &mut Session) -> Result<()> {
        session.id = session_id();
        if let Some(db) = self.database() {
            let use_db = format!("USE {}", ident(db));
            self.http.send(&use_db, Some(&session.id), &[]).await?.map_err(|e| Error::Query(e.message))?;
        }
        Ok(())
    }
}

/// A fresh session id (`conduit-` and 16 random hex digits).
fn session_id() -> String {
    let mut h = RandomState::new().build_hasher();
    h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    format!("conduit-{:016x}", h.finish())
}

#[async_trait]
impl Driver for ClickHouse {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let mut session = self.session.lock().await;
        let response = self.send_in_session(&mut session, statement, exec).await?;
        session.used = Some(Instant::now());
        let summary = response.headers().get("X-ClickHouse-Summary").and_then(|v| v.to_str().ok()).map(str::to_owned);
        match run::read(response, exec.max_rows).await? {
            Body::Table(table) => exec.sink.emit(table),
            Body::Text { text, format } => {
                let filetype = format.starts_with("JSON").then_some("json");
                exec.sink.emit(Output::Text { text, filetype: filetype.map(str::to_owned) })
            },
            Body::Empty => exec.sink.emit(Output::Status(run::status(summary.as_deref()))),
        };
        Ok(())
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        schema::children(self, path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        schema::completions(self).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_differ() {
        let (a, b) = (session_id(), session_id());
        assert!(a.starts_with("conduit-") && a.len() == 24);
        assert_ne!(a, b);
    }
}
