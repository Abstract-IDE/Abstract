//! The sidebar tree: Topics (partitions under each), Consumer groups,
//! Brokers.

use crate::core::{Error, Node, NodeKind, Result};

use crate::drivers::kafka::{
    admin::{self, GroupRow},
    client::Client,
    topology::{Topic, Topology},
};

const TOPICS: &str = "topics";
const GROUPS: &str = "groups";
const BROKERS: &str = "brokers";
/// The folder of internal topics (parentheses can't be in a topic name).
const INTERNAL: &str = "(internal)";

/// The children of the node at `path`.
pub(crate) async fn children(client: &Client, path: &[String]) -> Result<Vec<Node>> {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    match path.as_slice() {
        [] => roots(client).await,
        [TOPICS] => {
            let topology = client.topology(None).await?;
            let (internal, user): (Vec<_>, Vec<_>) =
                admin::sorted_topics(&topology).into_iter().partition(|(name, t)| is_internal(name, t));
            let mut nodes: Vec<Node> = user.into_iter().map(|(name, t)| topic_node(name, t)).collect();
            if !internal.is_empty() {
                nodes.push(
                    Node::branch(INTERNAL, NodeKind::Folder)
                        .label("Internal topics")
                        .detail(internal.len().to_string()),
                );
            }
            Ok(nodes)
        },
        [TOPICS, INTERNAL] => {
            let topology = client.topology(None).await?;
            Ok(admin::sorted_topics(&topology)
                .into_iter()
                .filter(|(name, t)| is_internal(name, t))
                .map(|(name, t)| topic_node(name, t))
                .collect())
        },
        [TOPICS, topic] | [TOPICS, INTERNAL, topic] => partitions(client, topic).await,
        [GROUPS] => Ok(admin::list_groups(client).await?.0.iter().map(group_node).collect()),
        [BROKERS] => {
            let topology = client.topology(None).await?;
            Ok(broker_nodes(&topology))
        },
        _ => Err(Error::other(format!("no such node: {}", path.join(" / ")))),
    }
}

async fn roots(client: &Client) -> Result<Vec<Node>> {
    let topology = client.topology(None).await?;
    let user = topology.topics.iter().filter(|(name, t)| !is_internal(name, t)).count();
    // Listing groups asks every broker; leave the count out if that fails.
    let groups = admin::list_groups(client).await.ok().map(|(g, _)| g.len());
    let mut groups_node = Node::branch(GROUPS, NodeKind::Folder).label("Consumer groups").query("groups");
    if let Some(n) = groups {
        groups_node = groups_node.detail(n.to_string());
    }
    Ok(vec![
        Node::branch(TOPICS, NodeKind::Folder).label("Topics").detail(user.to_string()).query("topics"),
        groups_node,
        Node::branch(BROKERS, NodeKind::Folder)
            .label("Brokers")
            .detail(topology.brokers.len().to_string())
            .query("brokers"),
    ])
}

fn is_internal(name: &str, t: &Topic) -> bool {
    t.internal || name.starts_with("__")
}

fn topic_node(name: &str, t: &Topic) -> Node {
    Node::branch(name, NodeKind::Topic)
        .detail(admin::plural(t.partitions.len(), "partition"))
        .query(format!("consume {} --from -50", quote(name)))
        .action("Describe", format!("describe {}", quote(name)))
        .action("Tail", format!("consume {} --from -10 --follow", quote(name)))
        .action("From beginning", format!("consume {} --from beginning", quote(name)))
        .action("Config", format!("config {}", quote(name)))
}

async fn partitions(client: &Client, topic: &str) -> Result<Vec<Node>> {
    let topology = client.topology(Some(&[topic.to_owned()])).await?;
    let t = topology.topic(topic)?;
    let parts: Vec<(String, i32)> = t.partitions.keys().map(|p| (topic.to_owned(), *p)).collect();
    let marks = client.watermarks(&topology, &parts).await?;
    let q = quote(topic);
    Ok(t.partitions
        .iter()
        .map(|(p, info)| {
            let (low, high) = marks.get(&(topic.to_owned(), *p)).copied().unwrap_or((0, 0));
            let leader = if info.leader >= 0 { info.leader.to_string() } else { "none".to_owned() };
            Node::leaf(p.to_string(), NodeKind::Partition)
                .label(format!("partition {p}"))
                .detail(format!("offsets {low}..{high} ({} messages), leader {leader}", high - low))
                .query(format!("consume {q} --partition {p} --from -50"))
                .action("Tail", format!("consume {q} --partition {p} --from -10 --follow"))
                .action("From beginning", format!("consume {q} --partition {p} --from beginning"))
        })
        .collect())
}

fn group_node(g: &GroupRow) -> Node {
    let mut detail = g.state.clone();
    if let Some(n) = g.members {
        detail.push_str(&format!(", {n} member{}", if n == 1 { "" } else { "s" }));
    }
    let q = format!("group {}", quote(&g.id));
    Node::leaf(&g.id, NodeKind::ConsumerGroup).detail(detail).query(&q).action("Lag", q)
}

fn broker_nodes(topology: &Topology) -> Vec<Node> {
    topology
        .brokers
        .iter()
        .map(|(id, b)| {
            let mut detail = Vec::new();
            if *id == topology.controller {
                detail.push("controller".to_owned());
            }
            if let Some(rack) = &b.rack {
                detail.push(format!("rack {rack}"));
            }
            let mut node = Node::leaf(id.to_string(), NodeKind::Server)
                .label(format!("{id}  {}", b.addr()))
                .query(format!("config --broker {id}"))
                .action("Config", format!("config --broker {id}"))
                .action("Brokers", "brokers");
            if !detail.is_empty() {
                node = node.detail(detail.join(", "));
            }
            node
        })
        .collect()
}

/// `s` as one word for [`crate::core::split::words`]: as is when it is
/// plain, else double-quoted with escapes.
pub(crate) fn quote(s: &str) -> String {
    let plain = !s.is_empty()
        && !s.starts_with('-')
        && s.chars().all(|c| !c.is_whitespace() && !c.is_control() && c != '"' && c != '\'' && c != '\\');
    if plain {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use crate::core::split::words;

    use super::*;

    #[test]
    fn quoting_round_trips() {
        for s in ["orders", "my group", "a\"b", "back\\slash", "-dash", "", "tab\there", "it's", "ünï"] {
            let line = format!("group {}", quote(s));
            assert_eq!(words(&line).unwrap(), ["group", s], "{s:?}");
        }
        assert_eq!(quote("orders.v1_x-y"), "orders.v1_x-y");
    }
}
