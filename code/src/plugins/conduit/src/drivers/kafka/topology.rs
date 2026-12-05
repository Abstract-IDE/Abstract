//! The cluster as a metadata response describes it: brokers, the
//! controller, topics and their partitions' leaders.

use std::collections::BTreeMap;

use crate::core::{Error, Result};
use kafka_protocol::messages::MetadataResponse;

/// A snapshot of the cluster's metadata.
#[derive(Clone, Debug, Default)]
pub(crate) struct Topology {
    pub(crate) brokers: BTreeMap<i32, Broker>,
    /// The controller's broker id (-1 when unknown).
    pub(crate) controller: i32,
    pub(crate) cluster_id: Option<String>,
    pub(crate) topics: BTreeMap<String, Topic>,
}

#[derive(Clone, Debug)]
pub(crate) struct Broker {
    pub(crate) host: String,
    pub(crate) port: i32,
    pub(crate) rack: Option<String>,
}

impl Broker {
    /// `host:port` (IPv6 in brackets).
    pub(crate) fn addr(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Topic {
    pub(crate) internal: bool,
    /// By partition id.
    pub(crate) partitions: BTreeMap<i32, Partition>,
}

impl Topic {
    /// The replication factor (of its first partition).
    pub(crate) fn replication(&self) -> usize {
        self.partitions.values().next().map_or(0, |p| p.replicas.len())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Partition {
    /// -1 while there is none.
    pub(crate) leader: i32,
    pub(crate) replicas: Vec<i32>,
    pub(crate) isr: Vec<i32>,
    pub(crate) offline: Vec<i32>,
}

/// A topic the metadata response reported an error for.
#[derive(Clone, Debug)]
pub(crate) struct TopicError {
    pub(crate) topic: String,
    pub(crate) code: i16,
}

impl Topology {
    /// From a metadata response; the topics it reported errors for come
    /// apart.
    pub(crate) fn from_response(resp: MetadataResponse) -> (Self, Vec<TopicError>) {
        let brokers = resp
            .brokers
            .into_iter()
            .map(|b| {
                let broker = Broker { host: b.host.to_string(), port: b.port, rack: b.rack.map(|r| r.to_string()) };
                (b.node_id.0, broker)
            })
            .collect();
        let mut topics = BTreeMap::new();
        let mut errors = Vec::new();
        for t in resp.topics {
            let name = t.name.map(|n| n.0.to_string()).unwrap_or_default();
            if t.error_code != 0 {
                errors.push(TopicError { topic: name, code: t.error_code });
                continue;
            }
            let partitions = t
                .partitions
                .into_iter()
                .map(|p| {
                    let ids = |v: Vec<kafka_protocol::messages::BrokerId>| v.into_iter().map(|b| b.0).collect();
                    let partition = Partition {
                        leader: p.leader_id.0,
                        replicas: ids(p.replica_nodes),
                        isr: ids(p.isr_nodes),
                        offline: ids(p.offline_replicas),
                    };
                    (p.partition_index, partition)
                })
                .collect();
            topics.insert(name, Topic { internal: t.is_internal, partitions });
        }
        let topology = Self {
            brokers,
            controller: resp.controller_id.0,
            cluster_id: resp.cluster_id.map(|c| c.to_string()),
            topics,
        };
        (topology, errors)
    }

    /// The topic named `name`.
    pub(crate) fn topic(&self, name: &str) -> Result<&Topic> {
        self.topics
            .get(name)
            .ok_or_else(|| Error::query(format!("topic {name:?}: UNKNOWN_TOPIC_OR_PARTITION (3): no such topic")))
    }

    /// Whether every partition of every topic has a leader.
    pub(crate) fn leaders_known(&self) -> bool {
        self.topics.values().all(|t| t.partitions.values().all(|p| p.leader >= 0))
    }
}
