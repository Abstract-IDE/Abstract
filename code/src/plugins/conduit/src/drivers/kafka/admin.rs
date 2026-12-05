//! Cluster commands: topics, partitions, brokers, configuration, consumer
//! groups and their lag, creating and deleting topics and groups, committing
//! group offsets.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::core::{Error, Output, Result, Table, Value};
use bytes::{Buf, Bytes};
use futures::future::join_all;
use kafka_protocol::{
    messages::{
        ConsumerGroupDescribeRequest, ConsumerProtocolAssignment, CreateTopicsRequest, DeleteGroupsRequest,
        DeleteTopicsRequest, DescribeConfigsRequest, DescribeGroupsRequest, GroupId, ListGroupsRequest,
        OffsetCommitRequest, OffsetFetchRequest, consumer_group_describe_response,
        create_topics_request::{CreatableTopic, CreatableTopicConfig},
        describe_configs_request::DescribeConfigsResource,
        offset_commit_request::{OffsetCommitRequestPartition, OffsetCommitRequestTopic},
    },
    protocol::{Decodable, StrBytes},
};

use crate::drivers::kafka::{
    client::{Client, LATEST, no_partition, topic_name},
    codes,
    command::{Commit, ConfigTarget, CreateTopic},
    conn::Conn,
    offset::OffsetSpec,
    topology::Topology,
};

/// `topics`: user topics by name, then internal ones.
pub(crate) async fn topics(client: &Client) -> Result<Output> {
    let topology = client.topology(None).await?;
    let mut table = Table::new(["topic", "partitions", "replication", "internal"]).titled("topics");
    for (name, t) in sorted_topics(&topology) {
        table.push(vec![
            Value::text(name),
            Value::from(t.partitions.len() as u64),
            Value::from(t.replication() as u64),
            Value::Bool(t.internal),
        ]);
    }
    Ok(table.into())
}

/// Topics, user ones by name first, then internal ones (`__consumer_offsets`).
pub(crate) fn sorted_topics(topology: &Topology) -> Vec<(&String, &crate::drivers::kafka::topology::Topic)> {
    let mut topics: Vec<_> = topology.topics.iter().collect();
    topics.sort_by_key(|(name, t)| (t.internal || name.starts_with("__"), name.as_str()));
    topics
}

/// `describe <topic>`: each partition's leader, replicas, in-sync replicas
/// and offsets.
pub(crate) async fn describe(client: &Client, topic: &str) -> Result<Output> {
    let topology = client.topology(Some(&[topic.to_owned()])).await?;
    let t = topology.topic(topic)?;
    let parts: Vec<(String, i32)> = t.partitions.keys().map(|p| (topic.to_owned(), *p)).collect();
    let marks = client.watermarks(&topology, &parts).await?;
    let ids = |v: &[i32]| v.iter().map(i32::to_string).collect::<Vec<_>>().join(",");
    let mut table = Table::new(["partition", "leader", "replicas", "isr", "offline", "low", "high", "messages"])
        .titled(format!("{topic}: {}, replication {}", plural(t.partitions.len(), "partition"), t.replication()));
    let mut total = 0;
    for (p, info) in &t.partitions {
        let (low, high) = marks.get(&(topic.to_owned(), *p)).copied().unwrap_or((0, 0));
        total += high - low;
        table.push(vec![
            Value::from(*p),
            if info.leader >= 0 { Value::from(info.leader) } else { Value::Null },
            Value::text(ids(&info.replicas)),
            Value::text(ids(&info.isr)),
            Value::text(ids(&info.offline)),
            Value::from(low),
            Value::from(high),
            Value::from(high - low),
        ]);
    }
    if let Some(title) = &mut table.title {
        title.push_str(&format!(", {total} messages"));
    }
    Ok(table.into())
}

/// `n thing` or `n things`.
pub(crate) fn plural(n: usize, thing: &str) -> String {
    if n == 1 { format!("1 {thing}") } else { format!("{n} {thing}s") }
}

/// `brokers`: id, address, rack, and which one is the controller.
pub(crate) async fn brokers(client: &Client) -> Result<Output> {
    let topology = client.topology(None).await?;
    let title = match &topology.cluster_id {
        Some(id) => format!("cluster {id}: {} brokers", topology.brokers.len()),
        None => format!("{} brokers", topology.brokers.len()),
    };
    let mut table = Table::new(["id", "host", "port", "rack", "controller"]).titled(title);
    for (id, b) in &topology.brokers {
        table.push(vec![
            Value::from(*id),
            Value::text(&b.host),
            Value::from(b.port),
            b.rack.as_deref().map_or(Value::Null, Value::text),
            Value::Bool(*id == topology.controller),
        ]);
    }
    Ok(table.into())
}

/// Config sources, by `DescribeConfigs` code.
fn config_source(code: i8) -> &'static str {
    match code {
        1 => "topic",
        2 => "broker (dynamic)",
        3 => "cluster default (dynamic)",
        4 => "broker (static)",
        5 => "default",
        6 => "broker logger",
        7 => "client metrics",
        8 => "group",
        _ => "unknown",
    }
}

/// `config <topic>` / `config --broker <id>`: every setting, its value and
/// where it comes from.
pub(crate) async fn config(client: &Client, target: &ConfigTarget) -> Result<Output> {
    // Broker settings are asked of that broker; topic ones of any.
    let (kind, name, conn) = match target {
        ConfigTarget::Topic(t) => (2, t.clone(), client.any().await?),
        ConfigTarget::Broker(id) => (4, id.to_string(), client.broker(*id).await?),
    };
    let what = match target {
        ConfigTarget::Topic(t) => format!("topic {t:?}"),
        ConfigTarget::Broker(id) => format!("broker {id}"),
    };
    let req = DescribeConfigsRequest::default().with_resources(vec![
        DescribeConfigsResource::default()
            .with_resource_type(kind)
            .with_resource_name(StrBytes::from_string(name))
            .with_configuration_keys(None),
    ]);
    let resp = conn.send(&req).await?;
    let mut table = Table::new(["name", "value", "source", "read_only", "sensitive"]).titled(format!("{what} config"));
    for r in resp.results {
        codes::check(r.error_code, r.error_message.as_ref(), &what)?;
        let mut configs = r.configs;
        configs.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
        for c in configs {
            table.push(vec![
                Value::text(c.name.as_str()),
                c.value.as_ref().map_or(Value::Null, |v| Value::text(v.as_str())),
                Value::text(config_source(c.config_source)),
                Value::Bool(c.read_only),
                Value::Bool(c.is_sensitive),
            ]);
        }
    }
    Ok(table.into())
}

/// `create topic`: on the controller (brokers forward it in KRaft clusters
/// anyway).
pub(crate) async fn create_topic(client: &Client, c: &CreateTopic) -> Result<Output> {
    let topology = client.topology(Some(&[])).await?;
    let conn = match client.broker(topology.controller).await {
        Ok(conn) => conn,
        Err(_) => client.any().await?,
    };
    // Below v4 the broker can't pick its defaults.
    let defaults = conn.version::<CreateTopicsRequest>()? >= 4;
    let (partitions, replication) = match (c.partitions, c.replication) {
        (p, r) if defaults => (p.unwrap_or(-1), r.unwrap_or(-1)),
        (p, r) => (p.unwrap_or(1), r.unwrap_or(1)),
    };
    let configs = c
        .configs
        .iter()
        .map(|(k, v)| {
            CreatableTopicConfig::default()
                .with_name(StrBytes::from_string(k.clone()))
                .with_value(Some(StrBytes::from_string(v.clone())))
        })
        .collect();
    let req = CreateTopicsRequest::default().with_timeout_ms(client.timeout_ms()).with_topics(vec![
        CreatableTopic::default()
            .with_name(topic_name(&c.name))
            .with_num_partitions(partitions)
            .with_replication_factor(replication)
            .with_configs(configs),
    ]);
    let resp = conn.send(&req).await?;
    for t in &resp.topics {
        codes::check(t.error_code, t.error_message.as_ref(), format!("topic {:?}", c.name))?;
    }
    let made = resp.topics.first();
    let detail = match made {
        Some(t) if t.num_partitions > 0 => {
            format!(" ({} partitions, replication {})", t.num_partitions, t.replication_factor)
        },
        _ => String::new(),
    };
    Ok(Output::status(format!("created topic {}{detail}", c.name)))
}

/// `delete topic`.
pub(crate) async fn delete_topic(client: &Client, name: &str) -> Result<Output> {
    let topology = client.topology(Some(&[])).await?;
    let conn = match client.broker(topology.controller).await {
        Ok(conn) => conn,
        Err(_) => client.any().await?,
    };
    let req = DeleteTopicsRequest::default()
        .with_timeout_ms(client.timeout_ms())
        .with_topic_names(vec![topic_name(name)]);
    let resp = conn.send(&req).await?;
    for r in &resp.responses {
        codes::check(r.error_code, r.error_message.as_ref(), format!("topic {name:?}"))?;
    }
    Ok(Output::status(format!("deleted topic {name}")))
}

/// A consumer group as `groups` lists it.
#[derive(Clone, Debug)]
pub(crate) struct GroupRow {
    pub(crate) id: String,
    pub(crate) state: String,
    /// `consumer`, `connect`… (empty for groups that only commit offsets).
    pub(crate) protocol: String,
    /// The assignor (`range`, `cooperative-sticky`), when it has members.
    pub(crate) assignor: String,
    /// `None` when the broker couldn't describe it.
    pub(crate) members: Option<usize>,
    /// On the KIP-848 consumer protocol (described another way).
    pub(crate) new_protocol: bool,
}

/// Every consumer group: each broker lists the groups it coordinates and
/// describes them.
pub(crate) async fn list_groups(client: &Client) -> Result<(Vec<GroupRow>, Vec<String>)> {
    let topology = client.topology(None).await?;
    let per_broker = join_all(topology.brokers.keys().map(|&id| async move {
        let conn = client.broker(id).await?;
        let resp = conn.send(&ListGroupsRequest::default()).await?;
        if resp.error_code != 0 {
            return Ok::<_, Error>(Err(format!("broker {id}: {}", codes::name(resp.error_code))));
        }
        let mut rows: Vec<GroupRow> = resp
            .groups
            .iter()
            .map(|g| GroupRow {
                id: g.group_id.0.as_str().to_owned(),
                state: g.group_state.as_str().to_owned(),
                protocol: g.protocol_type.as_str().to_owned(),
                assignor: String::new(),
                members: None,
                new_protocol: g.group_type.as_str() == "consumer",
            })
            .collect();
        let new_ids: Vec<GroupId> = rows.iter().filter(|r| r.new_protocol).map(|r| group_id(&r.id)).collect();
        for d in describe_new(&conn, new_ids).await? {
            if let Some(row) = rows.iter_mut().find(|r| r.id == d.group_id.0.as_str()) {
                row.members = Some(d.members.len());
                row.assignor = d.assignor_name.as_str().to_owned();
            }
        }
        let ids: Vec<GroupId> = rows.iter().filter(|r| !r.new_protocol).map(|r| group_id(&r.id)).collect();
        if !ids.is_empty() {
            let described = conn.send(&DescribeGroupsRequest::default().with_groups(ids)).await?;
            for d in described.groups.into_iter().filter(|d| d.error_code == 0) {
                if let Some(row) = rows.iter_mut().find(|r| r.id == d.group_id.0.as_str()) {
                    row.members = Some(d.members.len());
                    row.assignor = d.protocol_data.as_str().to_owned();
                    if row.state.is_empty() {
                        row.state = d.group_state.as_str().to_owned();
                    }
                }
            }
        }
        Ok(Ok(rows))
    }))
    .await;
    let mut rows = Vec::new();
    let mut notices = Vec::new();
    for r in per_broker {
        match r? {
            Ok(mut more) => rows.append(&mut more),
            Err(notice) => notices.push(notice),
        }
    }
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    rows.dedup_by(|a, b| a.id == b.id);
    Ok((rows, notices))
}

/// `groups`.
pub(crate) async fn groups(client: &Client) -> Result<Vec<Output>> {
    let (rows, notices) = list_groups(client).await?;
    let mut table = Table::new(["group", "state", "protocol", "assignor", "members"]).titled("consumer groups");
    for g in rows {
        table.push(vec![
            Value::text(g.id),
            Value::text(g.state),
            Value::text(g.protocol),
            if g.assignor.is_empty() { Value::Null } else { Value::text(g.assignor) },
            g.members.map_or(Value::Null, |n| Value::from(n as u64)),
        ]);
    }
    let mut out = vec![table.into()];
    out.extend(notices.into_iter().map(|n| Output::notice(format!("{n} (its groups are missing)"))));
    Ok(out)
}

/// `group <id>`: per partition the group has offsets in or is assigned,
/// the committed offset, the end offset, the lag, and the member reading
/// it.
pub(crate) async fn group(client: &Client, id: &str) -> Result<Output> {
    let conn = client.coordinator(id).await?;
    let gid = group_id(id);
    let described = conn.send(&DescribeGroupsRequest::default().with_groups(vec![gid.clone()])).await?;
    let mut state = String::from("unknown");
    let mut members = 0;
    let mut owner: HashMap<(String, i32), String> = HashMap::new();
    if let Some(d) = described.groups.into_iter().find(|d| d.error_code == 0) {
        state = d.group_state.as_str().to_owned();
        members = d.members.len();
        let consumer = d.protocol_type.as_str() == "consumer";
        for m in d.members {
            let who = format!("{} ({})", m.client_id.as_str(), m.client_host.as_str().trim_start_matches('/'));
            if consumer {
                for tp in assignment(&m.member_assignment) {
                    owner.insert(tp, who.clone());
                }
            }
        }
    }

    if members == 0 {
        // A group on the KIP-848 consumer protocol shows up empty above.
        if let Some(d) = describe_new(&conn, vec![group_id(id)]).await?.into_iter().next() {
            state = d.group_state.as_str().to_owned();
            members = d.members.len();
            for m in d.members {
                let who = format!("{} ({})", m.client_id.as_str(), m.client_host.as_str().trim_start_matches('/'));
                for tp in m.assignment.topic_partitions {
                    for p in tp.partitions {
                        owner.insert((tp.topic_name.0.as_str().to_owned(), p), who.clone());
                    }
                }
            }
        }
    }

    let fetched = conn.send(&OffsetFetchRequest::default().with_group_id(gid).with_topics(None)).await?;
    codes::check(fetched.error_code, None, format!("group {id:?}"))?;
    let mut committed: BTreeMap<(String, i32), i64> = BTreeMap::new();
    for t in fetched.topics {
        for p in t.partitions {
            codes::check(p.error_code, None, format!("group {id:?} topic {:?}", t.name.0.as_str()))?;
            committed.insert((t.name.0.as_str().to_owned(), p.partition_index), p.committed_offset);
        }
    }
    if committed.is_empty() && members == 0 && (state == "Dead" || state == "unknown") {
        return Err(Error::query(format!(
            "group {id:?}: {} ({}): no members and no committed offsets",
            codes::name(codes::GROUP_ID_NOT_FOUND),
            codes::GROUP_ID_NOT_FOUND
        )));
    }

    let mut parts: BTreeSet<(String, i32)> = committed.keys().cloned().collect();
    parts.extend(owner.keys().cloned());
    // End offsets of the partitions whose topics still exist.
    let topic_names: Vec<String> = parts.iter().map(|(t, _)| t.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let mut ends = HashMap::new();
    if !topic_names.is_empty() {
        let topology = client.topology(None).await?;
        let known: Vec<(String, i32)> = parts
            .iter()
            .filter(|(t, p)| topology.topics.get(t).is_some_and(|info| info.partitions.contains_key(p)))
            .cloned()
            .collect();
        ends = client.list_offsets(&topology, &known, LATEST).await?;
    }

    let mut total_lag = 0;
    let mut table = Table::new(["topic", "partition", "committed", "end", "lag", "member"]);
    for key in &parts {
        let committed = committed.get(key).copied().filter(|o| *o >= 0);
        let end = ends.get(key).copied();
        let lag = match (committed, end) {
            (Some(c), Some(e)) => Some((e - c).max(0)),
            _ => None,
        };
        total_lag += lag.unwrap_or(0);
        table.push(vec![
            Value::text(&key.0),
            Value::from(key.1),
            Value::from(committed),
            Value::from(end),
            Value::from(lag),
            owner.get(key).map_or(Value::Null, Value::text),
        ]);
    }
    Ok(table.titled(format!("group {id}: {state}, {members} members, total lag {total_lag}")).into())
}

/// `id` as a protocol group id.
fn group_id(id: &str) -> GroupId {
    GroupId(StrBytes::from_string(id.to_owned()))
}

/// The groups among `ids` that use the KIP-848 consumer protocol, described;
/// none when the broker predates it.
async fn describe_new(conn: &Conn, ids: Vec<GroupId>) -> Result<Vec<consumer_group_describe_response::DescribedGroup>> {
    if ids.is_empty() || conn.version::<ConsumerGroupDescribeRequest>().is_err() {
        return Ok(Vec::new());
    }
    let resp = conn.send(&ConsumerGroupDescribeRequest::default().with_group_ids(ids)).await?;
    Ok(resp.groups.into_iter().filter(|g| g.error_code == 0).collect())
}

/// The partitions in a consumer-protocol member assignment (a version, then
/// the assignment).
fn assignment(bytes: &Bytes) -> Vec<(String, i32)> {
    let mut buf = bytes.clone();
    if buf.remaining() < 2 {
        return Vec::new();
    }
    let version = buf.get_i16().clamp(0, 3);
    ConsumerProtocolAssignment::decode(&mut buf, version)
        .map(|a| {
            a.assigned_partitions
                .into_iter()
                .flat_map(|tp| {
                    let topic = tp.topic.0.as_str().to_owned();
                    tp.partitions.into_iter().map(move |p| (topic.clone(), p))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `delete group`: only a group with no active members.
pub(crate) async fn delete_group(client: &Client, id: &str) -> Result<Output> {
    let conn = client.coordinator(id).await?;
    let req = DeleteGroupsRequest::default().with_groups_names(vec![group_id(id)]);
    let resp = conn.send(&req).await?;
    for r in &resp.results {
        codes::check(r.error_code, None, format!("group {id:?}"))?;
    }
    Ok(Output::status(format!("deleted group {id}")))
}

/// `commit`: set a group's committed offsets (as an admin, outside any
/// generation: the group must have no active members).
pub(crate) async fn commit(client: &Client, c: &Commit) -> Result<Output> {
    let topology = client.topology(Some(std::slice::from_ref(&c.topic))).await?;
    let t = topology.topic(&c.topic)?;
    let partitions: Vec<i32> = match c.partition {
        Some(p) if t.partitions.contains_key(&p) => vec![p],
        Some(p) => return Err(no_partition(&c.topic, p)),
        None => t.partitions.keys().copied().collect(),
    };
    let parts: Vec<(String, i32)> = partitions.iter().map(|p| (c.topic.clone(), *p)).collect();
    let marks = client.watermarks(&topology, &parts).await?;
    let at_time = match c.to {
        OffsetSpec::Time(ts) => Some(client.list_offsets(&topology, &parts, ts).await?),
        _ => None,
    };
    let offsets: Vec<(i32, i64)> = parts
        .iter()
        .map(|key| {
            let (low, high) = marks.get(key).copied().unwrap_or((0, 0));
            let offset = match &at_time {
                Some(found) => found.get(key).copied().filter(|o| *o >= 0).unwrap_or(high),
                None => c.to.resolve(low, high).unwrap_or(high),
            };
            (key.1, offset)
        })
        .collect();

    let conn = client.coordinator(&c.group).await?;
    let req = OffsetCommitRequest::default()
        .with_group_id(group_id(&c.group))
        .with_generation_id_or_member_epoch(-1)
        .with_member_id(StrBytes::default())
        .with_retention_time_ms(-1)
        .with_topics(vec![
            OffsetCommitRequestTopic::default().with_name(topic_name(&c.topic)).with_partitions(
                offsets
                    .iter()
                    .map(|(p, o)| {
                        OffsetCommitRequestPartition::default()
                            .with_partition_index(*p)
                            .with_committed_offset(*o)
                            .with_committed_leader_epoch(-1)
                            .with_committed_metadata(Some(StrBytes::default()))
                    })
                    .collect(),
            ),
        ]);
    let resp = conn.send(&req).await?;
    for t in &resp.topics {
        for p in &t.partitions {
            if p.error_code != 0 {
                let mut e = codes::error(
                    p.error_code,
                    None,
                    format!("group {:?} topic {:?} partition {}", c.group, c.topic, p.partition_index),
                );
                if let Error::Query(m) = &mut e {
                    m.push_str(" (stop the group's consumers first)");
                }
                return Err(e);
            }
        }
    }
    let mut table =
        Table::new(["topic", "partition", "offset"]).titled(format!("committed offsets of group {}", c.group));
    for (p, o) in offsets {
        table.push(vec![Value::text(&c.topic), Value::from(p), Value::from(o)]);
    }
    Ok(table.into())
}

#[cfg(test)]
mod tests {
    use bytes::{BufMut, BytesMut};
    use kafka_protocol::{messages::consumer_protocol_assignment::TopicPartition, protocol::Encodable};

    use super::*;

    #[test]
    fn reads_consumer_assignments() {
        let a = ConsumerProtocolAssignment::default().with_assigned_partitions(vec![
            TopicPartition::default().with_topic(topic_name("a")).with_partitions(vec![0, 2]),
            TopicPartition::default().with_topic(topic_name("b")).with_partitions(vec![1]),
        ]);
        let mut buf = BytesMut::new();
        buf.put_i16(1);
        a.encode(&mut buf, 1).unwrap();
        assert_eq!(assignment(&buf.freeze()), [("a".into(), 0), ("a".into(), 2), ("b".into(), 1)]);
        assert!(assignment(&Bytes::new()).is_empty());
        assert!(assignment(&Bytes::from_static(b"\x00\x00\xff")).is_empty());
    }

    #[test]
    fn sources_are_named() {
        assert_eq!(config_source(1), "topic");
        assert_eq!(config_source(5), "default");
        assert_eq!(config_source(42), "unknown");
    }
}
