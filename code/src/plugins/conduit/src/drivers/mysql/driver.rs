//! The connection: a session for statements, a pool for metadata.

use std::time::{Duration, Instant};

use mysql_async::{Conn, DriverError, Error as MyError, Opts, Pool, prelude::Queryable};
use tokio::sync::Mutex;

use crate::core::{Completion, ConnUrl, Driver, Exec, Node, Result, async_trait};
use crate::drivers::mysql::{
    error,
    options::{Options, SslMode},
    run, schema, tls,
};

/// A session idle longer than this is pinged before use (and reopened if
/// the server dropped it).
const IDLE: Duration = Duration::from_secs(60);

/// A MySQL or MariaDB connection.
pub struct MySql {
    /// The options that connected (TLS settled for `ssl-mode=preferred`).
    opts: Opts,
    /// The statement session. Taken out while a statement runs: a run that
    /// is dropped half-way drops its connection with it, and the next one
    /// reconnects instead of reading a stale result.
    session: Mutex<Option<Session>>,
    /// Connections for the sidebar and completions.
    pool: Pool,
}

struct Session {
    conn: Conn,
    used: Instant,
}

impl MySql {
    /// Connect to `url` (the session connection opens now, so a bad address
    /// or password fails here).
    pub async fn connect(url: &ConnUrl) -> Result<Self> {
        let options = Options::parse(url)?;
        let (conn, opts) = open(&options).await?;
        let pool = Pool::new(opts.clone());
        Ok(Self { opts, session: Mutex::new(Some(Session { conn, used: Instant::now() })), pool })
    }

    /// The session connection, reopened when it is gone or dead.
    async fn session(&self, slot: &mut Option<Session>) -> Result<Conn> {
        if let Some(mut s) = slot.take()
            && (s.used.elapsed() < IDLE || s.conn.ping().await.is_ok())
        {
            return Ok(s.conn);
        }
        Conn::new(self.opts.clone()).await.map_err(error::connect)
    }

    /// A pooled connection for metadata.
    pub(crate) async fn meta(&self) -> Result<Conn> {
        self.pool.get_conn().await.map_err(error::connect)
    }
}

/// Open a connection as `options` say, trying TLS first for
/// `ssl-mode=preferred` and falling back to plain text when the server has
/// no TLS. Returns it and the options that worked.
async fn open(options: &Options) -> Result<(Conn, Opts)> {
    if options.ssl != SslMode::Disabled {
        tls::ensure_provider();
    }
    let opts = options.opts(true);
    match Conn::new(opts.clone()).await {
        Ok(conn) => Ok((conn, opts)),
        Err(MyError::Driver(DriverError::NoClientSslFlagFromServer)) if options.ssl == SslMode::Preferred => {
            let opts = options.opts(false);
            let conn = Conn::new(opts.clone()).await.map_err(error::connect)?;
            Ok((conn, opts))
        },
        Err(e) => Err(error::connect(e)),
    }
}

#[async_trait]
impl Driver for MySql {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let mut slot = self.session.lock().await;
        let mut conn = self.session(&mut slot).await?;
        let result = run::statement(&mut conn, statement, exec).await;
        if !matches!(&result, Err(e) if e.is_connection()) {
            *slot = Some(Session { conn, used: Instant::now() });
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
        if let Some(s) = self.session.lock().await.take() {
            let _ = s.conn.disconnect().await;
        }
        self.pool.clone().disconnect().await.map_err(error::map)
    }
}
