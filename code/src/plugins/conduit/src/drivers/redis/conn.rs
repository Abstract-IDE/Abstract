//! Connections: one server (directly, over a socket, or found through
//! Sentinels) with a connection per database and purpose, or a cluster.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::core::{Error, Result};
use redis::{
    AsyncConnectionConfig, Client, Cmd, ConnectionAddr, Pipeline, RedisFuture, Value,
    aio::{ConnectionLike, ConnectionManager, ConnectionManagerConfig, MultiplexedConnection},
    cluster::{ClusterClient, ClusterClientBuilder},
    cluster_async::ClusterConnection,
    sentinel::{SentinelClient, SentinelNodeConnectionInfo, SentinelServerType},
};
use tokio::sync::OnceCell;

use crate::drivers::redis::{
    config::{Config, Topology},
    error,
};

/// A connection commands go through.
#[derive(Clone)]
pub enum Conn {
    /// A database of one server, reconnecting by itself.
    Managed(ConnectionManager),
    /// A connection of its own (blocking commands).
    Own(MultiplexedConnection),
    /// A cluster: commands are routed by key.
    Cluster(ClusterConnection),
}

impl ConnectionLike for Conn {
    fn req_packed_command<'a>(&'a mut self, cmd: &'a Cmd) -> RedisFuture<'a, Value> {
        match self {
            Self::Managed(c) => c.req_packed_command(cmd),
            Self::Own(c) => c.req_packed_command(cmd),
            Self::Cluster(c) => c.req_packed_command(cmd),
        }
    }

    fn req_packed_commands<'a>(
        &'a mut self,
        pipeline: &'a Pipeline,
        offset: usize,
        count: usize,
    ) -> RedisFuture<'a, Vec<Value>> {
        match self {
            Self::Managed(c) => c.req_packed_commands(pipeline, offset, count),
            Self::Own(c) => c.req_packed_commands(pipeline, offset, count),
            Self::Cluster(c) => c.req_packed_commands(pipeline, offset, count),
        }
    }

    fn get_db(&self) -> i64 {
        match self {
            Self::Managed(c) => c.get_db(),
            Self::Own(c) => c.get_db(),
            Self::Cluster(c) => c.get_db(),
        }
    }
}

impl Conn {
    /// Send `cmd`, keeping a server error reply as a value (the caller
    /// decides what it means; errors nested in a transaction's reply stay
    /// values).
    pub async fn send(&mut self, cmd: &Cmd) -> Result<Value> {
        self.req_packed_command(cmd).await.map_err(error::query)
    }

    /// Send `cmd` and fail on a server error reply.
    pub async fn query(&mut self, cmd: &Cmd) -> Result<Value> {
        match self.send(cmd).await? {
            Value::ServerError(e) => Err(error::server_error(e)),
            v => Ok(v),
        }
    }
}

/// Connections by database, opened on first use.
#[derive(Default)]
struct Pool {
    slots: Mutex<HashMap<i64, Arc<OnceCell<ConnectionManager>>>>,
}

impl Pool {
    async fn get<F>(&self, db: i64, open: impl FnOnce() -> F) -> Result<ConnectionManager>
    where
        F: Future<Output = Result<ConnectionManager>>,
    {
        let cell = self
            .slots
            .lock()
            .map_err(|_| Error::other("connection pool poisoned"))?
            .entry(db)
            .or_default()
            .clone();
        cell.get_or_try_init(open).await.cloned()
    }
}

/// One server.
pub struct Single {
    config: Arc<Config>,
    addr: ConnectionAddr,
    /// The console's connections (what the user runs, `SELECT` switches
    /// between them) and the sidebar's, apart so a transaction typed in the
    /// console never sees the sidebar's commands.
    console: Pool,
    browse: Pool,
    /// Found through Sentinels (a failover moves the master: reconnect).
    pub via_sentinel: bool,
}

impl Single {
    /// The server at `addr`.
    pub fn new(config: Arc<Config>, addr: ConnectionAddr, via_sentinel: bool) -> Self {
        Self { config, addr, console: Pool::default(), browse: Pool::default(), via_sentinel }
    }

    /// The address, as `host:port` or the socket path.
    pub fn address(&self) -> String {
        self.addr.to_string()
    }

    /// How long connecting may take.
    pub fn timeout(&self) -> Duration {
        self.config.timeout
    }

    /// A client for database `db`.
    pub fn client(&self, db: i64) -> Result<Client> {
        client(&self.config, self.addr.clone(), db)
    }

    async fn open(&self, db: i64) -> Result<ConnectionManager> {
        let cfg = ConnectionManagerConfig::new()
            .set_connection_timeout(Some(self.config.timeout))
            .set_response_timeout(None)
            .set_number_of_retries(1)
            .set_max_delay(Duration::from_secs(2));
        // A refused SELECT stays a query error (`SELECT 99` in the console).
        self.client(db)?.get_connection_manager_with_config(cfg).await.map_err(error::query)
    }

    /// The console's connection to database `db`.
    pub async fn console(&self, db: i64) -> Result<Conn> {
        self.console.get(db, || self.open(db)).await.map(Conn::Managed)
    }

    /// The sidebar's connection to database `db`.
    pub async fn browse(&self, db: i64) -> Result<Conn> {
        self.browse.get(db, || self.open(db)).await.map(Conn::Managed)
    }

    /// A new connection to database `db`, for one blocking command.
    pub async fn own(&self, db: i64) -> Result<Conn> {
        let cfg = AsyncConnectionConfig::new()
            .set_connection_timeout(Some(self.config.timeout))
            .set_response_timeout(None);
        let conn = self.client(db)?.get_multiplexed_async_connection_with_config(&cfg).await.map_err(error::query)?;
        Ok(Conn::Own(conn))
    }
}

/// A Redis Cluster.
pub struct Cluster {
    config: Arc<Config>,
    seeds: Vec<(String, u16)>,
    client: ClusterClient,
    conn: ClusterConnection,
}

impl Cluster {
    /// Connect through `seeds`.
    pub async fn connect(config: Arc<Config>, seeds: Vec<(String, u16)>) -> Result<Self> {
        let client = cluster_builder(&config, &seeds, false)?.build().map_err(error::connect)?;
        let conn = client.get_async_connection().await.map_err(error::connect)?;
        Ok(Self { config, seeds, client, conn })
    }

    /// How long connecting may take.
    pub fn timeout(&self) -> Duration {
        self.config.timeout
    }

    /// The shared, routed connection.
    pub fn conn(&self) -> Conn {
        Conn::Cluster(self.conn.clone())
    }

    /// The raw cluster connection (to route commands to nodes).
    pub fn cluster(&self) -> ClusterConnection {
        self.conn.clone()
    }

    /// A new routed connection, for one blocking command.
    pub async fn own(&self) -> Result<Conn> {
        self.client.get_async_connection().await.map(Conn::Cluster).map_err(error::connect)
    }

    /// A client for one node (pub/sub, `MONITOR`).
    pub fn node_client(&self, host: &str, port: u16) -> Result<Client> {
        client(&self.config, self.config.addr(host, port), 0)
    }

    /// A new cluster connection speaking RESP3 whose pushes (pub/sub
    /// messages) go to `push`.
    pub async fn pubsub(&self, push: tokio::sync::mpsc::UnboundedSender<redis::PushInfo>) -> Result<ClusterConnection> {
        let client = cluster_builder(&self.config, &self.seeds, true)?
            .use_protocol(redis::ProtocolVersion::RESP3)
            .push_sender(push)
            .build()
            .map_err(error::connect)?;
        client.get_async_connection().await.map_err(error::connect)
    }
}

fn node_infos(config: &Config, seeds: &[(String, u16)], resp3: bool) -> Result<Vec<redis::ConnectionInfo>> {
    seeds
        .iter()
        .map(|(h, p)| {
            let info = config.connection_info(config.addr(h, *p), config.db)?;
            let redis = info.redis_settings().clone();
            Ok(if resp3 { info.set_redis_settings(redis.set_protocol(redis::ProtocolVersion::RESP3)) } else { info })
        })
        .collect()
}

fn cluster_builder(config: &Config, seeds: &[(String, u16)], resp3: bool) -> Result<ClusterClientBuilder> {
    let mut builder = ClusterClientBuilder::new(node_infos(config, seeds, resp3)?)
        .connection_timeout(config.timeout)
        .retries(2);
    if config.readonly {
        builder = builder.read_routing_strategy(redis::cluster_read_routing::RandomReplicaStrategy);
    }
    if let Some(certs) = config.certificates()? {
        builder = builder.certs(certs);
    }
    Ok(builder)
}

/// A client for `addr`, database `db`, with the URL's TLS files.
fn client(config: &Config, addr: ConnectionAddr, db: i64) -> Result<Client> {
    let info = config.connection_info(addr, db)?;
    let client = match config.certificates()? {
        Some(certs) => Client::build_with_tls(info, certs),
        None => Client::open(info),
    };
    client.map_err(error::connect)
}

/// What the driver talks to (one per connection, so the size difference
/// between the two doesn't matter).
#[allow(clippy::large_enum_variant)]
pub enum Backend {
    Single(Single),
    Cluster(Cluster),
}

impl Backend {
    /// Connect as `config` says: a plain URL turns into a cluster when the
    /// server says it is a cluster node (unless `cluster=false`).
    pub async fn connect(config: Config) -> Result<Self> {
        if config.is_tls() {
            install_crypto_provider();
        }
        let config = Arc::new(config);
        match config.topology.clone() {
            Topology::Standalone { host, port } => {
                let single = Single::new(config.clone(), config.addr(&host, port), false);
                let mut conn = single.console(config.db).await?;
                if config.detect_cluster && is_cluster_node(&mut conn).await {
                    return Cluster::connect(config, vec![(host, port)]).await.map(Self::Cluster);
                }
                Ok(Self::Single(single))
            },
            Topology::Unix(path) => {
                let single = Single::new(config.clone(), ConnectionAddr::Unix(path), false);
                single.console(config.db).await?;
                Ok(Self::Single(single))
            },
            Topology::Cluster(seeds) => Cluster::connect(config, seeds).await.map(Self::Cluster),
            Topology::Sentinel { sentinels, service } => {
                let addr = sentinel_master(&config, &sentinels, &service).await?;
                let single = Single::new(config.clone(), addr, true);
                single.console(config.db).await?;
                Ok(Self::Single(single))
            },
        }
    }
}

/// Whether the server behind `conn` runs in cluster mode.
async fn is_cluster_node(conn: &mut Conn) -> bool {
    match conn.query(redis::cmd("INFO").arg("cluster")).await {
        Ok(v) => {
            crate::drivers::redis::reply::text(&v).is_some_and(|s| s.lines().any(|l| l.trim() == "cluster_enabled:1"))
        },
        Err(_) => false,
    }
}

/// The address of the master (or, with `readonly`, a replica) the
/// Sentinels know as `service`.
async fn sentinel_master(config: &Config, sentinels: &[(String, u16)], service: &str) -> Result<ConnectionAddr> {
    let infos = sentinels
        .iter()
        .map(|(h, p)| {
            let mut redis = redis::RedisConnectionInfo::default();
            if let Some(password) = &config.sentinel_password {
                redis = redis.set_password(password);
                if let Some(user) = &config.sentinel_user {
                    redis = redis.set_username(user);
                }
            }
            Ok(config.connection_info(config.addr(h, *p), 0)?.set_redis_settings(redis))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut node = SentinelNodeConnectionInfo::default().set_redis_connection_info(config.redis_info(config.db));
    if let Some(mode) = config.tls_mode() {
        node = node.set_tls_mode(mode);
    }
    let server_type = if config.readonly { SentinelServerType::Replica } else { SentinelServerType::Master };
    let mut sentinel = SentinelClient::build(infos, service, Some(node), server_type).map_err(error::connect)?;
    let found = tokio::time::timeout(config.timeout, sentinel.async_get_client())
        .await
        .map_err(|_| Error::connection(format!("no sentinel answered within {:?}", config.timeout)))?
        .map_err(error::connect)?;
    Ok(found.get_connection_info().addr().clone())
}

/// Install ring as the process' rustls provider when none is: the redis
/// crate builds its TLS settings from the process default.
fn install_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Another driver may install one first; either is fine. ring is the
        // provider every Conduit driver builds with.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}
