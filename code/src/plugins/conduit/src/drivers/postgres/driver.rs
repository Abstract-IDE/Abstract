//! The PostgreSQL [`Driver`]: connecting, the background task that drives
//! the connection, and the calls the plugin makes.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use crate::core::{
    Completion, ConnUrl, ConnectFuture, Driver, DriverInfo, Error, Exec, Kind, Node, Output, Result, Sink,
    StatementStyle, async_trait,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::OwnedMutexGuard,
};
use tokio_postgres::{AsyncMessage, CancelToken, Client, Connection};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::drivers::postgres::{config::Settings, exec, schema, tls};

/// PostgreSQL, and servers speaking its protocol.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "PostgreSQL",
    schemes: &["postgres", "postgresql", "cockroach", "cockroachdb", "redshift"],
    kind: Kind::Sql,
    filetype: "sql",
    statements: StatementStyle::Sql,
    example: "postgres://user:password@localhost:5432/dbname?sslmode=prefer",
    help: "",
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move {
        let settings = Settings::from_url(&url, |k| std::env::var(k).ok())?;
        let tls = tls::connector(settings.ssl, settings.root_cert.as_deref())?;
        let (client, connection) = settings
            .client_config()
            .connect(tls.clone())
            .await
            .map_err(|e| Error::connection(exec::message(&e)))?;
        let notices = Arc::new(Mutex::new(None));
        tokio::spawn(drive(connection, notices.clone()));
        Ok(Box::new(Postgres {
            client,
            turn: Arc::new(tokio::sync::Mutex::new(())),
            tls,
            notices,
            in_transaction: AtomicBool::new(false),
        }) as Box<dyn Driver>)
    })
}

/// Read the connection until it closes: responses go to the calls waiting
/// for them (inside `tokio-postgres`), notices to the running statement's
/// sink.
async fn drive<S, T>(mut conn: Connection<S, T>, notices: Arc<Mutex<Option<Sink>>>)
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    while let Some(Ok(msg)) = std::future::poll_fn(|cx| conn.poll_message(cx)).await {
        let text = match msg {
            AsyncMessage::Notice(n) => exec::notice(&n),
            AsyncMessage::Notification(n) => format!("NOTIFY {}: {}", n.channel(), n.payload()),
            _ => continue,
        };
        let sink = notices.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(sink) = sink {
            sink.emit(Output::notice(text));
        }
    }
}

/// An open connection.
pub struct Postgres {
    pub(crate) client: Client,
    /// One call at a time. The connection runs one statement at a time
    /// anyway, and a cancel request hits whatever runs when it arrives, so
    /// the next call must not start until a cancelled one is over.
    pub(crate) turn: Arc<tokio::sync::Mutex<()>>,
    /// The connector, again for cancel requests (a connection of their own).
    pub(crate) tls: MakeRustlsConnect,
    /// The running statement's sink, for server notices.
    pub(crate) notices: Arc<Mutex<Option<Sink>>>,
    /// Whether the user's statements opened a transaction block (tracked
    /// from BEGIN / COMMIT / ROLLBACK): cutting a result short with a cancel
    /// would abort it, so it isn't done then.
    pub(crate) in_transaction: AtomicBool,
}

impl Postgres {
    /// Wait for this connection's turn.
    pub(crate) async fn turn(&self) -> OwnedMutexGuard<()> {
        self.turn.clone().lock_owned().await
    }

    pub(crate) fn in_transaction(&self) -> bool {
        self.in_transaction.load(Ordering::Relaxed)
    }
}

#[async_trait]
impl Driver for Postgres {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let turn = self.turn().await;
        let mut cancel = CancelOnDrop::new(self.client.cancel_token(), self.tls.clone(), turn);
        let _notices = NoticesTo::set(&self.notices, exec.sink.clone());
        let result = self.run(statement, exec).await;
        if let Some(open) = crate::drivers::postgres::sql::transaction_effect(statement) {
            // BEGIN opens a block only when it works; COMMIT and ROLLBACK
            // end it either way.
            if !open || result.is_ok() {
                self.in_transaction.store(open, Ordering::Relaxed);
            }
        }
        cancel.disarm();
        result
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        let _turn = self.turn().await;
        schema::children(self, path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        let _turn = self.turn().await;
        schema::completions(self).await
    }
}

/// Sends the server a cancel request if the statement's future is dropped
/// before it finished (the user stopped the run), keeping the connection's
/// turn until the request is out so the next call isn't the one cancelled.
struct CancelOnDrop {
    armed: Option<(CancelToken, MakeRustlsConnect, OwnedMutexGuard<()>)>,
}

impl CancelOnDrop {
    fn new(token: CancelToken, tls: MakeRustlsConnect, turn: OwnedMutexGuard<()>) -> Self {
        Self { armed: Some((token, tls, turn)) }
    }

    /// The statement finished: nothing to cancel.
    fn disarm(&mut self) {
        self.armed = None;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let Some((token, tls, turn)) = self.armed.take() else { return };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        runtime.spawn(async move {
            let _turn = turn;
            let _ = token.cancel_query(tls).await;
            exec::let_cancel_land().await;
        });
    }
}

/// Points server notices at a sink until dropped.
struct NoticesTo<'a>(&'a Mutex<Option<Sink>>);

impl<'a> NoticesTo<'a> {
    fn set(slot: &'a Mutex<Option<Sink>>, sink: Sink) -> Self {
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(sink);
        Self(slot)
    }
}

impl Drop for NoticesTo<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}
