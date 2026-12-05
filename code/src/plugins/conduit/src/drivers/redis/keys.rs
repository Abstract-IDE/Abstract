//! Finding keys with `SCAN`: on one server, or on every master of a cluster.

use std::collections::HashSet;

use crate::core::{Output, Result, Table, Value};
use futures::future::join_all;
use redis::{Cmd, Value as R, cluster_async::ClusterConnection};

use crate::drivers::redis::{
    cluster,
    conn::{Cluster, Conn},
    reply,
};

/// Keys found, and whether there were more than were kept.
#[derive(Debug, Default)]
pub struct Scanned {
    /// The node each came from (cluster), and the key.
    pub keys: Vec<(Option<String>, Vec<u8>)>,
    pub more: bool,
}

/// What to look for.
#[derive(Clone, Copy, Debug)]
pub struct Filter<'a> {
    /// A `MATCH` glob.
    pub pattern: Option<&'a str>,
    /// A `TYPE` (`hash`, `stream`…).
    pub kind: Option<&'a str>,
    /// Keep at most this many keys.
    pub cap: usize,
    /// Send at most this many `SCAN`s per node (a sparse pattern over a big
    /// keyspace stops here, marked `more`).
    pub calls: usize,
}

/// `SCAN … COUNT 1000` from `cursor`.
fn scan_cmd(cursor: &str, f: &Filter<'_>) -> Cmd {
    let mut cmd = redis::cmd("SCAN");
    cmd.arg(cursor);
    if let Some(p) = f.pattern {
        cmd.arg("MATCH").arg(p);
    }
    if let Some(k) = f.kind {
        cmd.arg("TYPE").arg(k);
    }
    cmd.arg("COUNT").arg(1000);
    cmd
}

/// Where a scan's commands go.
enum Via {
    /// One server's connection.
    Conn(Conn),
    /// One cluster node.
    Node(ClusterConnection, String, u16),
}

impl Via {
    async fn send(&mut self, cmd: Cmd) -> Result<R> {
        match self {
            Self::Conn(c) => c.query(&cmd).await,
            Self::Node(c, host, port) => cluster::on_node(c, host, *port, cmd).await,
        }
    }
}

/// Scan through `via` until the cursor comes back to 0, `cap` keys, or
/// `calls` calls.
async fn scan_with(mut via: Via, f: &Filter<'_>) -> Result<(Vec<Vec<u8>>, bool)> {
    let mut seen = HashSet::new();
    let mut keys = Vec::new();
    let mut cursor = "0".to_owned();
    for _ in 0..f.calls.max(1) {
        let R::Array(mut parts) = via.send(scan_cmd(&cursor, f)).await? else {
            return Ok((keys, false));
        };
        let page = parts.pop().unwrap_or(R::Nil);
        cursor = parts.pop().as_ref().and_then(reply::text).unwrap_or_else(|| "0".to_owned());
        if let R::Array(page) | R::Set(page) = page {
            for k in page {
                if let R::BulkString(k) = k
                    && seen.insert(k.clone())
                {
                    keys.push(k);
                }
            }
        }
        if keys.len() > f.cap {
            keys.truncate(f.cap);
            return Ok((keys, true));
        }
        if cursor == "0" {
            return Ok((keys, false));
        }
    }
    Ok((keys, true))
}

/// Scan one server's database.
pub async fn scan(conn: &Conn, f: &Filter<'_>) -> Result<Scanned> {
    let (keys, more) = scan_with(Via::Conn(conn.clone()), f).await?;
    Ok(Scanned { keys: keys.into_iter().map(|k| (None, k)).collect(), more })
}

/// Scan every master of a cluster, at once.
pub async fn scan_cluster(c: &Cluster, f: &Filter<'_>) -> Result<Scanned> {
    let masters = cluster::masters(c).await?;
    // Built first: an iterator borrowing `c` and `f` held across the await
    // would make the future not `Send`.
    let scans: Vec<_> = masters.iter().map(|m| scan_with(Via::Node(c.cluster(), m.host.clone(), m.port), f)).collect();
    let per_node = join_all(scans).await;
    let mut out = Scanned::default();
    for (m, found) in masters.iter().zip(per_node) {
        let (keys, more) = found?;
        out.more |= more;
        let addr = m.address();
        out.keys.extend(keys.into_iter().map(|k| (Some(addr.clone()), k)));
    }
    if out.keys.len() > f.cap {
        out.keys.truncate(f.cap);
        out.more = true;
    }
    Ok(out)
}

/// What was found as a table: `key`, with `node` first in a cluster.
pub fn table(found: Scanned, title: &str) -> Output {
    let cluster = found.keys.iter().any(|(n, _)| n.is_some());
    let mut t = if cluster { Table::new(["node", "key"]) } else { Table::new(["key"]) }.titled(title);
    let mut keys = found.keys;
    keys.sort();
    for (node, key) in keys {
        let key = Value::from_bytes(key);
        t.push(if cluster { vec![Value::text(node.unwrap_or_default()), key] } else { vec![key] });
    }
    t.truncated = found.more;
    t.into()
}
