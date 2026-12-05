//! The sidebar: databases (or a cluster's nodes and its keys), then keys
//! grouped into folders by a delimiter (`user:1:name` under `user` › `1`),
//! like RedisInsight.

use crate::core::{Error, Node, NodeKind, Result};
use futures::{StreamExt, stream};
use redis::Value as R;

use crate::drivers::redis::{
    cluster,
    commands::{glob_escape, quote},
    conn::{Backend, Conn},
    keys::{self, Filter, Scanned},
    reply, show,
};

/// The most keys one level fetches.
pub const LEVEL_KEYS: usize = 2000;
/// The most `SCAN` calls one level sends (per node).
const LEVEL_CALLS: usize = 500;

/// A folder of keys sharing a prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// The prefix, delimiter included (`"user:1:"`).
    pub prefix: String,
    /// The part shown (`"1"`).
    pub label: String,
    /// How many of the keys fetched are under it.
    pub count: usize,
}

/// A key at this level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub key: String,
    /// The part after the parent's prefix.
    pub label: String,
}

/// One level of the tree under a prefix.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Level {
    pub groups: Vec<Group>,
    pub keys: Vec<Leaf>,
}

/// Shown for an empty segment (`a::b`, or a key that is just the prefix).
const EMPTY: &str = "(empty)";

/// Group `keys` (those under `prefix`) into the level below `prefix`, by
/// `delim`: folders by name, then keys by name.
pub fn level(prefix: &str, keys: impl IntoIterator<Item = String>, delim: &str) -> Level {
    let mut out = Level::default();
    for key in keys {
        let Some(rest) = key.strip_prefix(prefix) else { continue };
        match rest.find(delim) {
            Some(i) => {
                let group = format!("{prefix}{}", &rest[..i + delim.len()]);
                match out.groups.iter_mut().find(|g| g.prefix == group) {
                    Some(g) => g.count += 1,
                    None => {
                        let label = if i == 0 { EMPTY.to_owned() } else { rest[..i].to_owned() };
                        out.groups.push(Group { prefix: group, label, count: 1 });
                    },
                }
            },
            None => {
                let label = if rest.is_empty() { EMPTY.to_owned() } else { rest.to_owned() };
                out.keys.push(Leaf { label, key });
            },
        }
    }
    out.groups.sort_by(|a, b| a.label.cmp(&b.label));
    out.keys.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

/// `INFO keyspace` as (database, keys): `db0:keys=3,expires=0,avg_ttl=0`.
pub fn parse_keyspace(text: &str) -> Vec<(i64, i64)> {
    text.lines()
        .filter_map(|l| {
            let (db, fields) = l.trim().split_once(':')?;
            let db = db.strip_prefix("db")?.parse().ok()?;
            let keys = fields.split(',').find_map(|f| f.strip_prefix("keys="))?.parse().ok()?;
            Some((db, keys))
        })
        .collect()
}

/// A short TTL (`PTTL` milliseconds): `"42s"`, `"3m"`, `"5h"`, `"2d"`.
fn short_ttl(ms: i64) -> String {
    let s = ms / 1000;
    match s {
        0 => format!("{ms}ms"),
        1..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

/// A key's node: `<CR>` shows it; actions read its TTL, type, size,
/// encoding, length (nothing destructive). `at` prefixes every query
/// (`"@2 "` for database 2).
pub fn key_node(leaf: &Leaf, kind: &str, ttl: i64, at: &str) -> Node {
    let k = quote(&leaf.key);
    let mut detail = kind.to_owned();
    if ttl >= 0 {
        detail.push_str(&format!(" · ttl {}", short_ttl(ttl)));
    }
    let node_kind = if kind == "stream" { NodeKind::Stream } else { NodeKind::Key };
    let mut node = Node::leaf(leaf.key.as_str(), node_kind)
        .label(leaf.label.as_str())
        .detail(detail)
        .query(format!("{at}show {k}"))
        .action("TTL", format!("{at}TTL {k}"))
        .action("TYPE", format!("{at}TYPE {k}"))
        .action("MEMORY USAGE", format!("{at}MEMORY USAGE {k}"))
        .action("OBJECT ENCODING", format!("{at}OBJECT ENCODING {k}"));
    let length = match kind {
        "string" => Some("STRLEN"),
        "list" => Some("LLEN"),
        "hash" => Some("HLEN"),
        "set" => Some("SCARD"),
        "zset" => Some("ZCARD"),
        "stream" => Some("XLEN"),
        _ => None,
    };
    if let Some(cmd) = length {
        node = node.action(cmd, format!("{at}{cmd} {k}"));
    }
    if kind == "stream" {
        node = node
            .action("XINFO STREAM", format!("{at}XINFO STREAM {k}"))
            .action("XINFO GROUPS", format!("{at}XINFO GROUPS {k}"));
    }
    node.action("DUMP", format!("{at}DUMP {k}"))
}

/// A folder's node: `<CR>` finds every key under it.
pub fn group_node(g: &Group, more: bool, at: &str) -> Node {
    let plus = if more { "+" } else { "" };
    let s = if g.count == 1 && !more { "" } else { "s" };
    Node::branch(g.prefix.as_str(), NodeKind::Folder)
        .label(g.label.as_str())
        .detail(format!("{}{plus} key{s}", g.count))
        .query(format!("{at}find {}", quote(&under(&g.prefix))))
}

/// The children of `path` (see [`crate::core::Driver::children`]).
pub async fn children(backend: &Backend, delim: &str, current_db: i64, path: &[String]) -> Result<Vec<Node>> {
    match backend {
        Backend::Single(s) => match path {
            [] => {
                let mut conn = s.browse(0).await?;
                let mut nodes = vec![server_node(&mut conn, s.via_sentinel, &s.address()).await];
                let ks = conn.query(redis::cmd("INFO").arg("keyspace")).await?;
                let mut dbs = parse_keyspace(&reply::text(&ks).unwrap_or_default());
                for db in [0, current_db] {
                    if !dbs.iter().any(|(d, _)| *d == db) {
                        dbs.push((db, 0));
                    }
                }
                dbs.sort();
                nodes.extend(dbs.into_iter().map(|(db, n)| db_node(db, n, true)));
                Ok(nodes)
            },
            [db, rest @ ..] => {
                let n = parse_db(db)?;
                let conn = s.browse(n).await?;
                let prefix = rest.last().map_or("", String::as_str);
                let found = keys::scan(&conn, &filter(&under(prefix))).await?;
                key_level(Target::Single(conn), prefix, found, delim, &format!("@{n} ")).await
            },
        },
        Backend::Cluster(c) => match path {
            [] => {
                let mut conn = c.conn();
                let server = server_node(&mut conn, false, "").await;
                let nodes = cluster::nodes(c).await?;
                let masters = nodes.iter().filter(|n| n.has("master")).count();
                let folder = Node::branch("nodes", NodeKind::Folder)
                    .label("nodes")
                    .detail(format!("{masters} masters, {} replicas", nodes.len() - masters))
                    .query("CLUSTER NODES")
                    .action("CLUSTER INFO", "CLUSTER INFO")
                    .action("CLUSTER SHARDS", "CLUSTER SHARDS")
                    .action("CLUSTER SLOTS", "CLUSTER SLOTS");
                let total = cluster::total_keys(c).await.unwrap_or(0);
                Ok(vec![server, folder, db_node(0, total, false)])
            },
            [nodes] if nodes == "nodes" => {
                let all = cluster::nodes(c).await?;
                let by_id = |id: &str| all.iter().find(|n| n.id == id).map(cluster::NodeLine::address);
                let mut out: Vec<(String, Node)> = all
                    .iter()
                    .map(|n| {
                        let addr = n.address();
                        let detail = if n.has("master") {
                            format!("master · slots {}", n.slots.join(" "))
                        } else {
                            format!("replica of {}", n.master.as_deref().and_then(by_id).unwrap_or_default())
                        };
                        let detail = if n.has("fail") { format!("{detail} · FAIL") } else { detail };
                        let at = format!("@{addr} ");
                        let node = Node::leaf(addr.as_str(), NodeKind::Server)
                            .detail(detail)
                            .query(format!("{at}INFO"))
                            .action("DBSIZE", format!("{at}DBSIZE"))
                            .action("INFO memory", format!("{at}INFO memory"))
                            .action("CLIENT LIST", format!("{at}CLIENT LIST"))
                            .action("SLOWLOG GET", format!("{at}SLOWLOG GET 20"));
                        let order = n
                            .master
                            .as_deref()
                            .and_then(by_id)
                            .map_or(format!("{addr} 0"), |m| format!("{m} 1 {addr}"));
                        (order, node)
                    })
                    .collect();
                out.sort_by(|a, b| a.0.cmp(&b.0));
                Ok(out.into_iter().map(|(_, n)| n).collect())
            },
            [db, rest @ ..] => {
                parse_db(db)?;
                let prefix = rest.last().map_or("", String::as_str);
                let found = keys::scan_cluster(c, &filter(&under(prefix))).await?;
                key_level(Target::Cluster(c.conn()), prefix, found, delim, "").await
            },
        },
    }
}

/// The `MATCH` pattern of keys under `prefix`.
fn under(prefix: &str) -> String {
    format!("{}*", glob_escape(prefix))
}

/// A level's scan: keys matching `pattern`.
fn filter(pattern: &str) -> Filter<'_> {
    Filter { pattern: Some(pattern), kind: None, cap: LEVEL_KEYS, calls: LEVEL_CALLS }
}

/// `"db3"` as 3.
fn parse_db(id: &str) -> Result<i64> {
    id.strip_prefix("db")
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| Error::other(format!("no database {id:?}")))
}

/// A database's node. `select`: `<CR>` switches the console to it.
fn db_node(db: i64, keys: i64, select: bool) -> Node {
    let at = if select { format!("@{db} ") } else { String::new() };
    let node = Node::branch(format!("db{db}"), NodeKind::Database)
        .detail(format!("{keys} key{}", if keys == 1 { "" } else { "s" }))
        .action("DBSIZE", format!("{at}DBSIZE"))
        .action("INFO keyspace", "INFO keyspace")
        .action("find *", format!("{at}find *"));
    if select { node.query(format!("SELECT {db}")) } else { node.query("DBSIZE") }
}

/// The server's name and version (`INFO server`), as an info node.
async fn server_node(conn: &mut Conn, sentinel: bool, address: &str) -> Node {
    let info = conn
        .query(redis::cmd("INFO").arg("server"))
        .await
        .ok()
        .and_then(|v| reply::text(&v))
        .unwrap_or_default();
    let field = |name: &str| {
        info.lines()
            .find_map(|l| l.trim().strip_prefix(name).and_then(|r| r.strip_prefix(':')).map(str::to_owned))
    };
    let label = match (field("valkey_version"), field("redis_version")) {
        (Some(v), _) => format!("Valkey {v}"),
        (None, Some(v)) => format!("Redis {v}"),
        (None, None) => "Redis".to_owned(),
    };
    let mode = field("redis_mode").unwrap_or_else(|| "standalone".to_owned());
    let mut detail = if sentinel { format!("{mode} via sentinel") } else { mode };
    if !address.is_empty() {
        detail.push_str(&format!(" · {address}"));
    }
    Node::leaf("server", NodeKind::Info).label(label).detail(detail).query("INFO server")
}

/// Where a level's keys are typed.
enum Target {
    Single(Conn),
    Cluster(Conn),
}

/// Keys found under `prefix` as folders and keys (typed, with TTLs), and a
/// note when there were more.
async fn key_level(target: Target, prefix: &str, found: Scanned, delim: &str, at: &str) -> Result<Vec<Node>> {
    let more = found.more;
    let mut binary = 0;
    let keys: Vec<String> = found
        .keys
        .into_iter()
        .filter_map(|(_, k)| match String::from_utf8(k) {
            Ok(k) => Some(k),
            Err(_) => {
                binary += 1;
                None
            },
        })
        .collect();
    let level = level(prefix, keys, delim);
    let types = types(target, &level.keys).await?;
    let mut nodes: Vec<Node> = level.groups.iter().map(|g| group_node(g, more, at)).collect();
    nodes.extend(level.keys.iter().zip(types).map(|(leaf, (kind, ttl))| key_node(leaf, &kind, ttl, at)));
    if more {
        nodes.push(
            Node::leaf("more", NodeKind::Info)
                .label(format!("… more keys: showing the first {LEVEL_KEYS}"))
                .detail("refine with find <pattern>"),
        );
    }
    if binary > 0 {
        nodes.push(Node::leaf("binary", NodeKind::Info).label(format!("{binary} binary keys not shown")));
    }
    Ok(nodes)
}

/// The type and `PTTL` of each key: one pipeline on one server, a
/// pipeline per key (routed by its slot) in a cluster.
async fn types(target: Target, leaves: &[Leaf]) -> Result<Vec<(String, i64)>> {
    match target {
        Target::Single(mut conn) => {
            let mut out = Vec::with_capacity(leaves.len());
            for chunk in leaves.chunks(500) {
                let mut pipe = redis::pipe();
                for l in chunk {
                    pipe.cmd("TYPE").arg(&l.key).cmd("PTTL").arg(&l.key);
                }
                let replies: Vec<R> = pipe.query_async(&mut conn).await.map_err(crate::drivers::redis::error::query)?;
                let mut it = replies.into_iter();
                while let (Some(kind), Some(ttl)) = (it.next(), it.next()) {
                    let ttl = match ttl {
                        R::Int(n) => n,
                        _ => -1,
                    };
                    out.push((reply::text(&kind).unwrap_or_default(), ttl));
                }
            }
            Ok(out)
        },
        Target::Cluster(conn) => {
            let lookups: Vec<_> = leaves
                .iter()
                .map(|l| {
                    let (mut conn, key) = (conn.clone(), l.key.clone());
                    async move { show::type_and_ttl(&mut conn, &key).await.unwrap_or_else(|_| ("?".to_owned(), -1)) }
                })
                .collect();
            let typed: Vec<(String, i64)> = stream::iter(lookups).buffered(32).collect().await;
            Ok(typed)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(ks: &[&str]) -> Vec<String> {
        ks.iter().map(|k| (*k).to_owned()).collect()
    }

    #[test]
    fn groups_by_delimiter() {
        let ks = keys(&["user:1:name", "user:1:email", "user:2:name", "session:x", "plain", "user:", "a::b"]);
        let top = level("", ks.clone(), ":");
        let groups: Vec<(&str, &str, usize)> =
            top.groups.iter().map(|g| (g.prefix.as_str(), g.label.as_str(), g.count)).collect();
        assert_eq!(groups, vec![("a:", "a", 1), ("session:", "session", 1), ("user:", "user", 4)]);
        assert_eq!(top.keys, vec![Leaf { key: "plain".into(), label: "plain".into() }]);

        let user = level("user:", ks.clone(), ":");
        let groups: Vec<(&str, usize)> = user.groups.iter().map(|g| (g.label.as_str(), g.count)).collect();
        assert_eq!(groups, vec![("1", 2), ("2", 1)]);
        // The key that is just the prefix.
        assert_eq!(user.keys, vec![Leaf { key: "user:".into(), label: EMPTY.into() }]);

        let one = level("user:1:", ks.clone(), ":");
        let labels: Vec<&str> = one.keys.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(labels, vec!["email", "name"]);
        assert!(one.groups.is_empty());

        let a = level("a:", ks, ":");
        assert_eq!(a.groups[0].label, EMPTY);
        assert_eq!(a.groups[0].prefix, "a::");

        let slash = level("", keys(&["x/y/z", "x/w"]), "/");
        assert_eq!(slash.groups[0].count, 2);
    }

    #[test]
    fn nodes() {
        let leaf = Leaf { key: "user:1 name".into(), label: "1 name".into() };
        let n = key_node(&leaf, "hash", 42_000, "@2 ");
        assert_eq!(n.query.as_deref(), Some("@2 show \"user:1 name\""));
        assert_eq!(n.detail.as_deref(), Some("hash · ttl 42s"));
        assert!(n.actions.iter().any(|a| a.query == "@2 HLEN \"user:1 name\""));
        assert!(!n.actions.iter().any(|a| a.query.contains("DEL")));
        assert_eq!(key_node(&leaf, "stream", -1, "").kind, NodeKind::Stream);
        let g = group_node(&Group { prefix: "user:*:".into(), label: "*".into(), count: 3 }, true, "");
        assert_eq!(g.query.as_deref(), Some("find user:\\*:*"));
        assert_eq!(g.detail.as_deref(), Some("3+ keys"));
        assert_eq!(
            parse_keyspace("# Keyspace\r\ndb0:keys=3,expires=1,avg_ttl=0\r\ndb5:keys=10,expires=0\r\n"),
            vec![(0, 3), (5, 10)]
        );
    }
}
