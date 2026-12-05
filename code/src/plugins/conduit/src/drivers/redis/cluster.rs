//! Cluster specifics: the topology reports as tables, and the commands that
//! mean "every node" (`KEYS`, `SCAN`, `DBSIZE`, `INFO`, `PING`) sent to each
//! master and merged, with the node each row came from.

use crate::core::{Output, Result, Table, Value};
use futures::future::join_all;
use redis::{
    Cmd, Value as R,
    cluster_async::ClusterConnection,
    cluster_routing::{RoutingInfo, SingleNodeRoutingInfo},
};

use crate::drivers::redis::{conn::Cluster, error, reply};

/// One line of `CLUSTER NODES`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeLine {
    pub id: String,
    pub host: String,
    pub port: u16,
    pub flags: Vec<String>,
    /// The master's id, for a replica.
    pub master: Option<String>,
    pub link: String,
    /// Slot ranges (`0-5460`), for a master.
    pub slots: Vec<String>,
}

impl NodeLine {
    /// `host:port`.
    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// A reachable master.
    pub fn is_master(&self) -> bool {
        self.has("master") && !self.has("fail") && !self.has("noaddr") && !self.has("handshake")
    }

    pub fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }
}

/// `CLUSTER NODES` lines: `<id> <ip:port@cport[,hostname]> <flags> <master>
/// <ping-sent> <pong-recv> <epoch> <link-state> <slot>…`.
pub fn parse_nodes(text: &str) -> Vec<NodeLine> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 8 {
                return None;
            }
            let addr = f[1].split(['@', ',']).next().unwrap_or_default();
            let (host, port) = addr.rsplit_once(':')?;
            let host = host.trim_start_matches('[').trim_end_matches(']').to_owned();
            Some(NodeLine {
                id: f[0].to_owned(),
                host,
                port: port.parse().ok()?,
                flags: f[2].split(',').map(str::to_owned).collect(),
                master: (f[3] != "-").then(|| f[3].to_owned()),
                link: f[7].to_owned(),
                slots: f[8..].iter().map(|s| (*s).to_owned()).collect(),
            })
        })
        .collect()
}

/// `CLUSTER NODES` as a table, masters first then their replicas.
pub fn nodes_table(text: &str) -> Table {
    let nodes = parse_nodes(text);
    let mut t = Table::new(["address", "role", "flags", "master", "link", "slots", "id"]);
    let by_id = |id: &str| nodes.iter().find(|n| n.id == id).map(NodeLine::address);
    let mut sorted: Vec<&NodeLine> = nodes.iter().collect();
    sorted.sort_by_key(|n| (n.master.clone().unwrap_or_else(|| n.id.clone()), n.master.is_some(), n.address()));
    for n in sorted {
        let role = if n.has("master") {
            "master"
        } else if n.has("slave") || n.has("replica") {
            "replica"
        } else {
            "?"
        };
        t.push(vec![
            Value::text(n.address()),
            Value::text(role),
            Value::text(n.flags.join(",")),
            n.master.as_deref().map_or(Value::Null, |m| Value::text(by_id(m).unwrap_or_else(|| m.to_owned()))),
            Value::text(n.link.as_str()),
            if n.slots.is_empty() { Value::Null } else { Value::text(n.slots.join(" ")) },
            Value::text(n.id.as_str()),
        ]);
    }
    t
}

/// `host:port` of a `CLUSTER SLOTS` node (`[ip, port, id, …]`).
fn slot_node(v: &R) -> Option<String> {
    let R::Array(f) = v else { return None };
    let host = reply::text(f.first()?)?;
    let port = reply::text(f.get(1)?)?;
    Some(format!("{host}:{port}"))
}

/// `CLUSTER SLOTS` as start, end, master, replicas.
pub fn slots_table(items: Vec<R>) -> Table {
    let mut t = Table::new(["start", "end", "master", "replicas"]);
    for item in items {
        let R::Array(f) = item else { continue };
        let num = |i: usize| f.get(i).map_or(Value::Null, |v| reply::value(v.clone()));
        let master = f.get(2).and_then(slot_node).map_or(Value::Null, Value::Text);
        let replicas: Vec<String> = f.iter().skip(3).filter_map(slot_node).collect();
        t.push(vec![num(0), num(1), master, Value::text(replicas.join(", "))]);
    }
    t.rows.sort_by_key(|r| match r[0] {
        Value::Int(n) => n,
        _ => 0,
    });
    t
}

/// The fields of a `CLUSTER SHARDS` map (a RESP3 map or a flat array).
fn fields(v: R) -> Vec<(String, R)> {
    let pairs = match v {
        R::Map(m) => m,
        R::Array(a) => {
            let mut it = a.into_iter();
            let mut out = Vec::new();
            while let (Some(k), Some(v)) = (it.next(), it.next()) {
                out.push((k, v));
            }
            out
        },
        _ => Vec::new(),
    };
    pairs.into_iter().map(|(k, v)| (reply::text(&k).unwrap_or_default(), v)).collect()
}

/// `CLUSTER SHARDS`: one row per node, with its shard's slots.
pub fn shards_table(items: Vec<R>) -> Table {
    let mut t = Table::new(["shard", "slots", "endpoint", "port", "role", "health", "offset", "id"]);
    for (i, shard) in items.into_iter().enumerate() {
        let shard = fields(shard);
        let slots = shard
            .iter()
            .find(|(k, _)| k == "slots")
            .and_then(|(_, v)| match v {
                R::Array(s) => {
                    let s: Vec<String> = s.iter().filter_map(reply::text).collect();
                    Some(s.chunks(2).map(|c| c.join("-")).collect::<Vec<_>>().join(" "))
                },
                _ => None,
            })
            .unwrap_or_default();
        let nodes = shard.into_iter().find(|(k, _)| k == "nodes").map(|(_, v)| v);
        let Some(R::Array(nodes)) = nodes else { continue };
        for node in nodes {
            let node = fields(node);
            let get = |k: &str| node.iter().find(|(n, _)| n == k).map_or(Value::Null, |(_, v)| reply::value(v.clone()));
            let endpoint = match get("endpoint") {
                Value::Null => get("ip"),
                e => e,
            };
            t.push(vec![
                Value::Int(i as i64 + 1),
                Value::text(slots.as_str()),
                endpoint,
                get("port"),
                get("role"),
                get("health"),
                get("replication-offset"),
                get("id"),
            ]);
        }
    }
    t
}

/// Send `cmd` to the node at `host:port`.
pub async fn on_node(conn: &mut ClusterConnection, host: &str, port: u16, cmd: Cmd) -> Result<R> {
    let routing = RoutingInfo::SingleNode(SingleNodeRoutingInfo::ByAddress { host: host.to_owned(), port });
    match conn.route_command(cmd, routing).await.map_err(error::query)? {
        R::ServerError(e) => Err(error::server_error(e)),
        v => Ok(v),
    }
}

/// Every node the cluster knows (`CLUSTER NODES`).
pub async fn nodes(cluster: &Cluster) -> Result<Vec<NodeLine>> {
    let v = cluster.conn().query(redis::cmd("CLUSTER").arg("NODES")).await?;
    Ok(parse_nodes(&reply::text(&v).unwrap_or_default()))
}

/// The reachable masters.
pub async fn masters(cluster: &Cluster) -> Result<Vec<NodeLine>> {
    let mut masters: Vec<NodeLine> = nodes(cluster).await?.into_iter().filter(NodeLine::is_master).collect();
    masters.sort_by_key(NodeLine::address);
    Ok(masters)
}

/// `cmd` on every master, in address order, with each one's reply.
pub async fn on_masters(cluster: &Cluster, cmd: &Cmd) -> Result<Vec<(NodeLine, Result<R>)>> {
    let masters = masters(cluster).await?;
    let sends: Vec<_> = masters
        .iter()
        .map(|m| {
            let (mut conn, cmd, host, port) = (cluster.cluster(), cmd.clone(), m.host.clone(), m.port);
            async move { on_node(&mut conn, &host, port, cmd).await }
        })
        .collect();
    let replies = join_all(sends).await;
    Ok(masters.into_iter().zip(replies).collect())
}

/// `DBSIZE` per master, and their total.
pub async fn dbsize(cluster: &Cluster) -> Result<Vec<Output>> {
    let mut t = Table::new(["node", "keys"]);
    let mut total = 0;
    for (node, reply) in on_masters(cluster, &redis::cmd("DBSIZE")).await? {
        let n = match reply? {
            R::Int(n) => n,
            other => reply::text(&other).and_then(|s| s.parse().ok()).unwrap_or(0),
        };
        total += n;
        t.push(vec![Value::text(node.address()), Value::Int(n)]);
    }
    t.push(vec![Value::text("total"), Value::Int(total)]);
    Ok(vec![t.into()])
}

/// The total key count (the sidebar's database detail).
pub async fn total_keys(cluster: &Cluster) -> Result<i64> {
    let mut total = 0;
    for (_, reply) in on_masters(cluster, &redis::cmd("DBSIZE")).await? {
        if let Ok(R::Int(n)) = reply {
            total += n;
        }
    }
    Ok(total)
}

/// `INFO [sections]` of every master, one after the other.
pub async fn info(cluster: &Cluster, args: &[String]) -> Result<Vec<Output>> {
    let mut cmd = redis::cmd("INFO");
    cmd.arg(args);
    let mut text = String::new();
    for (node, reply) in on_masters(cluster, &cmd).await? {
        let body = reply?;
        text.push_str(&format!("# Node {}\r\n", node.address()));
        text.push_str(&reply::text(&body).unwrap_or_default());
        if !text.ends_with('\n') {
            text.push_str("\r\n");
        }
        text.push_str("\r\n");
    }
    Ok(vec![Output::text(text)])
}

/// `PING [message]` on every master.
pub async fn ping(cluster: &Cluster, args: &[String]) -> Result<Vec<Output>> {
    let mut cmd = redis::cmd("PING");
    cmd.arg(args);
    let mut t = Table::new(["node", "reply"]);
    for (node, reply) in on_masters(cluster, &cmd).await? {
        let cell = match reply {
            Ok(v) => reply::value(v),
            Err(e) => Value::text(format!("(error) {e}")),
        };
        t.push(vec![Value::text(node.address()), cell]);
    }
    Ok(vec![t.into()])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODES: &str = "\
07c37 127.0.0.1:30004@31004,host-4 slave e7d1e 0 1426238317239 4 connected
67ed2 127.0.0.1:30002@31002 master - 0 1426238316232 2 connected 5461-10922
292f8 127.0.0.1:30003@31003 master - 0 1426238318243 3 connected 10923-16383
e7d1e 127.0.0.1:30001@31001 myself,master - 0 0 1 connected 0-5460
9a1b2 [::1]:30009@31009 master,fail - 0 0 9 disconnected
";

    #[test]
    fn parses_cluster_nodes() {
        let nodes = parse_nodes(NODES);
        assert_eq!(nodes.len(), 5);
        assert_eq!(nodes[0].address(), "127.0.0.1:30004");
        assert_eq!(nodes[0].master.as_deref(), Some("e7d1e"));
        assert!(!nodes[0].is_master());
        assert_eq!(nodes[3].slots, vec!["0-5460"]);
        assert!(nodes[3].is_master());
        assert_eq!(nodes[4].address(), "[::1]:30009");
        assert!(!nodes[4].is_master());

        let t = nodes_table(NODES);
        let addr: Vec<String> = t.rows.iter().map(|r| r[0].cell()).collect();
        // Each master then its replicas.
        let m = addr.iter().position(|a| a == "127.0.0.1:30001").unwrap();
        assert_eq!(addr[m + 1], "127.0.0.1:30004");
        assert_eq!(t.rows[m + 1][3], Value::text("127.0.0.1:30001"));
    }

    #[test]
    fn slots_and_shards() {
        let b = |s: &str| R::BulkString(s.as_bytes().to_vec());
        let node = |p: i64| R::Array(vec![b("127.0.0.1"), R::Int(p), b("id")]);
        let t = slots_table(vec![
            R::Array(vec![R::Int(5461), R::Int(10922), node(30002), node(30005)]),
            R::Array(vec![R::Int(0), R::Int(5460), node(30001)]),
        ]);
        assert_eq!(t.rows[0][0], Value::Int(0));
        assert_eq!(t.rows[1][2], Value::text("127.0.0.1:30002"));
        assert_eq!(t.rows[1][3], Value::text("127.0.0.1:30005"));

        let shard = R::Array(vec![
            b("slots"),
            R::Array(vec![R::Int(0), R::Int(5460)]),
            b("nodes"),
            R::Array(vec![R::Array(vec![
                b("id"),
                b("e7"),
                b("port"),
                R::Int(30001),
                b("ip"),
                b("127.0.0.1"),
                b("role"),
                b("master"),
            ])]),
        ]);
        let t = shards_table(vec![shard]);
        assert_eq!(t.rows[0][1], Value::text("0-5460"));
        assert_eq!(t.rows[0][2], Value::text("127.0.0.1"));
        assert_eq!(t.rows[0][4], Value::text("master"));
    }
}
