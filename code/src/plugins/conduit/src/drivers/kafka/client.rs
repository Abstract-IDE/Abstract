//! The cluster: bootstrap, a pooled connection per broker, metadata, and
//! the lookups most commands share (partition offsets, group coordinators).

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::core::{Error, Result};
use futures::future::try_join_all;
use kafka_protocol::{
    messages::{
        BrokerId, FindCoordinatorRequest, ListOffsetsRequest, MetadataRequest, TopicName,
        list_offsets_request::{ListOffsetsPartition, ListOffsetsTopic},
        metadata_request::MetadataRequestTopic,
    },
    protocol::StrBytes,
};

use crate::drivers::kafka::{
    codes,
    config::Config,
    conn::{Conn, Settings},
    topology::{Broker, Topology},
};

/// `ListOffsets` timestamp for the oldest kept offset.
pub(crate) const EARLIEST: i64 = -2;
/// `ListOffsets` timestamp for the next offset to be written.
pub(crate) const LATEST: i64 = -1;

/// How many times metadata is asked again while a new topic's leaders are
/// elected, or a group coordinator starts.
const RETRIES: u32 = 15;
const RETRY_DELAY: Duration = Duration::from_millis(200);

/// A connected cluster.
pub(crate) struct Client {
    settings: Arc<Settings>,
    bootstrap: Vec<String>,
    /// Open connections by `host:port`.
    conns: Mutex<HashMap<String, Arc<Conn>>>,
    /// Broker addresses by id, from the last metadata.
    brokers: Mutex<BTreeMap<i32, String>>,
}

impl Client {
    /// Connect to the first bootstrap broker that answers.
    pub(crate) async fn connect(cfg: &Config) -> Result<Self> {
        let client = Self {
            settings: Arc::new(Settings::new(cfg)?),
            bootstrap: cfg.brokers.clone(),
            conns: Mutex::new(HashMap::new()),
            brokers: Mutex::new(BTreeMap::new()),
        };
        client.any().await?;
        Ok(client)
    }

    /// The request timeout in milliseconds, for requests that carry one.
    pub(crate) fn timeout_ms(&self) -> i32 {
        i32::try_from(self.settings.timeout.as_millis()).unwrap_or(i32::MAX)
    }

    /// Close every connection.
    pub(crate) fn close(&self) {
        lock(&self.conns).clear();
    }

    /// A connection to any broker: an open one, else the first bootstrap or
    /// known broker that answers.
    pub(crate) async fn any(&self) -> Result<Arc<Conn>> {
        if let Some(conn) = lock(&self.conns).values().next().cloned() {
            return Ok(conn);
        }
        let mut addrs = self.bootstrap.clone();
        for addr in lock(&self.brokers).values() {
            if !addrs.contains(addr) {
                addrs.push(addr.clone());
            }
        }
        let mut failures = Vec::new();
        for addr in &addrs {
            match self.conn_to(addr).await {
                Ok(conn) => return Ok(conn),
                Err(e @ Error::Connection(_)) => failures.push(e.to_string()),
                Err(e) => return Err(e),
            }
        }
        Err(Error::connection(format!("no broker reachable ({})", failures.join("; "))))
    }

    /// The pooled connection to broker `id`.
    pub(crate) async fn broker(&self, id: i32) -> Result<Arc<Conn>> {
        let addr = self.broker_addr(id).await?;
        self.conn_to(&addr).await
    }

    /// A new connection to broker `id`, outside the pool (for a long-polling
    /// consumer, so it doesn't hold up other requests). Closed when dropped.
    pub(crate) async fn private_conn(&self, id: i32) -> Result<Conn> {
        let addr = self.broker_addr(id).await?;
        Conn::open(&addr, self.settings.clone()).await
    }

    async fn broker_addr(&self, id: i32) -> Result<String> {
        if id < 0 {
            return Err(Error::query("LEADER_NOT_AVAILABLE (5): the partition has no leader right now"));
        }
        if let Some(addr) = lock(&self.brokers).get(&id).cloned() {
            return Ok(addr);
        }
        self.topology(None).await?;
        lock(&self.brokers)
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::query(format!("broker {id} is not in the cluster metadata")))
    }

    async fn conn_to(&self, addr: &str) -> Result<Arc<Conn>> {
        if let Some(conn) = lock(&self.conns).get(addr).cloned() {
            return Ok(conn);
        }
        let conn = Arc::new(Conn::open(addr, self.settings.clone()).await?);
        Ok(lock(&self.conns).entry(addr.to_owned()).or_insert(conn).clone())
    }

    /// The cluster's metadata: every topic (`None`), or just `topics` (an
    /// error if one doesn't exist). Asked again for a while when a requested
    /// topic's partitions have no leader yet (just created).
    pub(crate) async fn topology(&self, topics: Option<&[String]>) -> Result<Topology> {
        let mut attempt = 0;
        loop {
            let names = topics.map(|ts| {
                ts.iter()
                    .map(|t| {
                        MetadataRequestTopic::default().with_name(Some(TopicName(StrBytes::from_string(t.clone()))))
                    })
                    .collect()
            });
            let req = MetadataRequest::default().with_topics(names).with_allow_auto_topic_creation(false);
            let resp = self.any().await?.send(&req).await?;
            let (topology, errors) = Topology::from_response(resp);
            *lock(&self.brokers) = topology.brokers.iter().map(|(id, b)| (*id, b.addr())).collect();
            let electing = errors.iter().any(|e| e.code == codes::LEADER_NOT_AVAILABLE) || !topology.leaders_known();
            if topics.is_some() && electing && attempt < RETRIES {
                attempt += 1;
                tokio::time::sleep(RETRY_DELAY).await;
                continue;
            }
            if let Some(e) = errors.first() {
                return Err(codes::error(e.code, None, format!("topic {:?}", e.topic)));
            }
            return Ok(topology);
        }
    }

    /// The offset at `timestamp` ([`EARLIEST`], [`LATEST`], or milliseconds:
    /// the first offset at or after it, -1 for none) of each partition, asked
    /// of the partitions' leaders.
    /// A leader that just moved (a new topic's leaders settling) is looked
    /// up again, a few times.
    pub(crate) async fn list_offsets(
        &self,
        topology: &Topology,
        parts: &[(String, i32)],
        timestamp: i64,
    ) -> Result<HashMap<(String, i32), i64>> {
        let mut fresh: Option<Topology> = None;
        let mut attempt = 0;
        loop {
            match self.list_offsets_once(fresh.as_ref().unwrap_or(topology), parts, timestamp).await? {
                Some(found) => return Ok(found),
                None if attempt < RETRIES => {
                    attempt += 1;
                    tokio::time::sleep(RETRY_DELAY).await;
                    let mut topics: Vec<String> = parts.iter().map(|(t, _)| t.clone()).collect();
                    topics.dedup();
                    fresh = Some(self.topology(Some(&topics)).await?);
                },
                None => {
                    return Err(codes::error(codes::NOT_LEADER_OR_FOLLOWER, None, "listing offsets"));
                },
            }
        }
    }

    /// [`Client::list_offsets`] once; `None` when a leader moved.
    async fn list_offsets_once(
        &self,
        topology: &Topology,
        parts: &[(String, i32)],
        timestamp: i64,
    ) -> Result<Option<HashMap<(String, i32), i64>>> {
        let mut by_leader: BTreeMap<i32, BTreeMap<&str, Vec<i32>>> = BTreeMap::new();
        for (topic, partition) in parts {
            let leader = topology
                .topic(topic)?
                .partitions
                .get(partition)
                .ok_or_else(|| no_partition(topic, *partition))?
                .leader;
            by_leader.entry(leader).or_default().entry(topic).or_default().push(*partition);
        }
        let asks = by_leader.into_iter().map(|(leader, topics)| async move {
            let topics = topics
                .into_iter()
                .map(|(name, partitions)| {
                    let partitions = partitions
                        .into_iter()
                        .map(|p| {
                            ListOffsetsPartition::default()
                                .with_partition_index(p)
                                .with_current_leader_epoch(-1)
                                .with_timestamp(timestamp)
                        })
                        .collect();
                    ListOffsetsTopic::default().with_name(topic_name(name)).with_partitions(partitions)
                })
                .collect();
            let req = ListOffsetsRequest::default()
                .with_replica_id(BrokerId(-1))
                .with_topics(topics)
                .with_timeout_ms(self.timeout_ms());
            let resp = self.broker(leader).await?.send(&req).await?;
            let mut out = Vec::new();
            for t in resp.topics {
                for p in t.partitions {
                    if codes::leader_moved(p.error_code) {
                        return Ok(None);
                    }
                    let what = format!("topic {:?} partition {}", t.name.0.as_str(), p.partition_index);
                    codes::check(p.error_code, None, what)?;
                    out.push(((t.name.0.to_string(), p.partition_index), p.offset));
                }
            }
            Ok::<_, Error>(Some(out))
        });
        let found: Option<Vec<_>> = try_join_all(asks).await?.into_iter().collect();
        Ok(found.map(|f| f.into_iter().flatten().collect()))
    }

    /// The oldest kept and next offsets (low and high watermarks) of each
    /// partition.
    pub(crate) async fn watermarks(
        &self,
        topology: &Topology,
        parts: &[(String, i32)],
    ) -> Result<HashMap<(String, i32), (i64, i64)>> {
        let (low, high) = futures::try_join!(
            self.list_offsets(topology, parts, EARLIEST),
            self.list_offsets(topology, parts, LATEST)
        )?;
        Ok(low.into_iter().map(|(k, lo)| (k.clone(), (lo, high.get(&k).copied().unwrap_or(lo)))).collect())
    }

    /// The connection to `group`'s coordinator.
    pub(crate) async fn coordinator(&self, group: &str) -> Result<Arc<Conn>> {
        let mut attempt = 0;
        loop {
            let req =
                FindCoordinatorRequest::default().with_key(StrBytes::from_string(group.to_owned())).with_key_type(0);
            let resp = self.any().await?.send(&req).await?;
            if codes::coordinator_busy(resp.error_code) && attempt < RETRIES {
                attempt += 1;
                tokio::time::sleep(RETRY_DELAY).await;
                continue;
            }
            codes::check(resp.error_code, resp.error_message.as_ref(), format!("group {group:?}"))?;
            let addr = Broker { host: resp.host.to_string(), port: resp.port, rack: None }.addr();
            lock(&self.brokers).insert(resp.node_id.0, addr.clone());
            return self.conn_to(&addr).await;
        }
    }
}

/// `name` as a protocol topic name.
pub(crate) fn topic_name(name: &str) -> TopicName {
    TopicName(StrBytes::from_string(name.to_owned()))
}

/// The error for a partition that doesn't exist.
pub(crate) fn no_partition(topic: &str, partition: i32) -> Error {
    Error::query(format!("topic {topic:?} partition {partition}: UNKNOWN_TOPIC_OR_PARTITION (3): no such partition"))
}

/// Lock `m`, ignoring poisoning (the data stays consistent: every critical
/// section is a single insert or read).
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
