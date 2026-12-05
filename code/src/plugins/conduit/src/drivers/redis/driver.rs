//! The Redis driver: a redis-cli style console (any command, plus `show`,
//! `find`, live subscriptions and `@db` / `@node` targets), the key tree,
//! and completions.

use std::{
    collections::HashSet,
    sync::atomic::{AtomicI64, Ordering},
};

use crate::core::{Completion, CompletionKind, ConnUrl, Driver, Error, Exec, Node, Output, Result, async_trait, split};
use redis::{Cmd, Value as R};

use crate::drivers::redis::{
    cluster, commands,
    config::Config,
    conn::{Backend, Conn},
    keys::{self, Filter},
    reply, show,
    stream::{self, Subscription},
    tree,
};

/// How many keys `completions` offers.
const COMPLETION_KEYS: usize = 500;
/// The most `SCAN` calls `find` sends (per node).
const FIND_CALLS: usize = 100_000;

/// A connection to a Redis server, a cluster, or a master found through
/// Sentinels.
pub struct RedisDriver {
    backend: Backend,
    /// The console's database (`SELECT n` switches it).
    db: AtomicI64,
    /// The key tree's delimiter.
    delimiter: String,
}

/// Where one command goes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// The console's database (or the cluster, routed by key).
    Current,
    /// `@n`: database `n`, without switching to it.
    Db(i64),
    /// `@host:port`: one node of the cluster.
    Node(String, u16),
}

/// Take a leading `@n` or `@host:port` off `words`.
fn take_target(words: &mut Vec<String>) -> Result<Target> {
    let Some(first) = words.first() else { return Ok(Target::Current) };
    let Some(spec) = first.strip_prefix('@').filter(|s| !s.is_empty()).map(str::to_owned) else {
        return Ok(Target::Current);
    };
    let target = if let Ok(db) = spec.parse::<i64>() {
        Target::Db(db)
    } else {
        let (host, port) = spec
            .rsplit_once(':')
            .ok_or_else(|| Error::parse(format!("@{spec}: expected @<db> or @<host>:<port>")))?;
        let port = port.parse().map_err(|_| Error::parse(format!("@{spec}: bad port")))?;
        Target::Node(host.trim_start_matches('[').trim_end_matches(']').to_owned(), port)
    };
    words.remove(0);
    if words.is_empty() {
        return Err(Error::parse(format!("@{spec}: a command must follow")));
    }
    Ok(target)
}

/// `words` as a command: its name (and a container's subcommand)
/// uppercase, as the cluster router expects.
fn build(words: &[String]) -> Cmd {
    let name = commands::name(words);
    let mut cmd = Cmd::new();
    let mut taken = 0;
    for part in name.split(' ') {
        cmd.arg(part);
        taken += 1;
    }
    for w in &words[taken..] {
        cmd.arg(w.as_bytes());
    }
    cmd
}

/// `find pattern [TYPE type]`.
fn find_args(words: &[String]) -> Result<(String, Option<String>)> {
    match words {
        [_, pattern] => Ok((pattern.clone(), None)),
        [_, pattern, t, kind] if t.eq_ignore_ascii_case("TYPE") => Ok((pattern.clone(), Some(kind.clone()))),
        [_] => Ok(("*".to_owned(), None)),
        _ => Err(Error::parse("find <pattern> [TYPE <type>]")),
    }
}

/// `SCAN cursor [MATCH p] [COUNT n] [TYPE t]`'s pattern and type.
fn scan_args(words: &[String]) -> (Option<String>, Option<String>) {
    let mut pattern = None;
    let mut kind = None;
    let mut it = words.iter().skip(2);
    while let Some(w) = it.next() {
        if w.eq_ignore_ascii_case("MATCH") {
            pattern = it.next().cloned();
        } else if w.eq_ignore_ascii_case("TYPE") {
            kind = it.next().cloned();
        } else if w.eq_ignore_ascii_case("COUNT") {
            it.next();
        }
    }
    (pattern, kind)
}

impl RedisDriver {
    /// Connect to `url`.
    pub async fn connect(url: ConnUrl) -> Result<Self> {
        let config = Config::from_url(&url)?;
        let (db, delimiter) = (config.db, config.delimiter.clone());
        let backend = Backend::connect(config).await.map_err(|e| match e {
            Error::Url(_) | Error::Connection(_) => e,
            other => Error::Connection(other.to_string()),
        })?;
        Ok(Self { backend, db: AtomicI64::new(db), delimiter })
    }

    /// Whether this connection is to a cluster.
    pub fn is_cluster(&self) -> bool {
        matches!(self.backend, Backend::Cluster(_))
    }

    /// The console's database.
    pub fn current_db(&self) -> i64 {
        self.db.load(Ordering::Relaxed)
    }

    /// Run `words`; streams emit as they go and return nothing.
    async fn run(&self, words: &[String], target: Target, exec: &Exec) -> Result<Vec<Output>> {
        if let Some(why) = commands::refused(words) {
            return Err(Error::unsupported(why));
        }
        let first = words[0].to_ascii_uppercase();
        let sub = match first.as_str() {
            "SUBSCRIBE" => Some(Subscription::Channels),
            "PSUBSCRIBE" => Some(Subscription::Patterns),
            "SSUBSCRIBE" => Some(Subscription::Shards),
            _ => None,
        };
        if let Some(kind) = sub {
            stream::subscribe(&self.backend, kind, &words[1..], &exec.sink).await?;
            return Ok(Vec::new());
        }
        if first == "MONITOR" {
            stream::monitor(&self.backend, &exec.sink).await?;
            return Ok(Vec::new());
        }
        let max = exec.max_rows;
        match &self.backend {
            Backend::Single(s) => {
                let db = match target {
                    Target::Current => self.current_db(),
                    Target::Db(n) => n,
                    Target::Node(..) => {
                        return Err(Error::parse("@host:port targets a cluster node; this isn't a cluster"));
                    },
                };
                match first.as_str() {
                    "SELECT" => {
                        let n = match words {
                            [_, n] => n.parse::<i64>().map_err(|_| Error::parse("SELECT <index>"))?,
                            _ => return Err(Error::parse("SELECT <index>")),
                        };
                        // Opening its connection checks the index.
                        s.console(n).await?;
                        self.db.store(n, Ordering::Relaxed);
                        return Ok(vec![Output::status("OK")]);
                    },
                    "SHOW" => return show::show(&mut s.console(db).await?, show_key(words)?, max).await,
                    "FIND" => {
                        let (pattern, kind) = find_args(words)?;
                        let f = Filter { pattern: Some(&pattern), kind: kind.as_deref(), cap: max, calls: FIND_CALLS };
                        let found = keys::scan(&s.console(db).await?, &f).await?;
                        return Ok(vec![keys::table(found, &pattern)]);
                    },
                    _ => {},
                }
                let mut conn = if commands::is_blocking(words) { s.own(db).await? } else { s.console(db).await? };
                let reply = conn.send(&build(words)).await;
                let out = reply.and_then(|v| reply::render(words, v, max));
                out.map_err(|e| match e {
                    Error::Query(msg) if s.via_sentinel && msg.starts_with("READONLY") => Error::Connection(format!(
                        "{msg} (the master moved? reconnecting asks the sentinels for the new one)"
                    )),
                    Error::Query(msg) if msg.starts_with("MOVED") || msg.starts_with("ASK ") => {
                        Error::Query(format!("{msg} (this server is a cluster node: connect with redis+cluster://)"))
                    },
                    e => e,
                })
            },
            Backend::Cluster(c) => {
                if let Target::Node(host, port) = &target {
                    let v = cluster::on_node(&mut c.cluster(), host, *port, build(words)).await?;
                    return reply::render(words, v, max);
                }
                if matches!(target, Target::Db(n) if n != 0) {
                    return Err(Error::unsupported("Redis Cluster has only database 0"));
                }
                match first.as_str() {
                    "SELECT" => {
                        return match words {
                            [_, n] if n == "0" => Ok(vec![Output::status("OK")]),
                            _ => Err(Error::unsupported("Redis Cluster has only database 0")),
                        };
                    },
                    "MULTI" | "EXEC" | "DISCARD" | "WATCH" | "UNWATCH" => {
                        return Err(Error::unsupported(
                            "a transaction needs one connection across commands: not in cluster mode",
                        ));
                    },
                    "SHOW" => return show::show(&mut c.conn(), show_key(words)?, max).await,
                    "FIND" => {
                        let (pattern, kind) = find_args(words)?;
                        let f = Filter { pattern: Some(&pattern), kind: kind.as_deref(), cap: max, calls: FIND_CALLS };
                        return Ok(vec![keys::table(keys::scan_cluster(c, &f).await?, &pattern)]);
                    },
                    "KEYS" if words.len() == 2 => {
                        let mut found = keys::Scanned::default();
                        for (node, reply) in cluster::on_masters(c, &build(words)).await? {
                            if let R::Array(ks) = reply? {
                                let addr = node.address();
                                found.keys.extend(ks.into_iter().filter_map(|k| match k {
                                    R::BulkString(k) => Some((Some(addr.clone()), k)),
                                    _ => None,
                                }));
                            }
                        }
                        if found.keys.len() > max {
                            found.keys.truncate(max);
                            found.more = true;
                        }
                        return Ok(vec![keys::table(found, &words[1])]);
                    },
                    "SCAN" => {
                        let (pattern, kind) = scan_args(words);
                        let f =
                            Filter { pattern: pattern.as_deref(), kind: kind.as_deref(), cap: max, calls: FIND_CALLS };
                        let found = keys::scan_cluster(c, &f).await?;
                        return Ok(vec![
                            Output::notice("cluster: every master scanned to the end (the cursor is ignored)"),
                            keys::table(found, pattern.as_deref().unwrap_or("*")),
                        ]);
                    },
                    "DBSIZE" => return cluster::dbsize(c).await,
                    "INFO" => return cluster::info(c, &words[1..]).await,
                    "PING" => return cluster::ping(c, &words[1..]).await,
                    _ => {},
                }
                let mut conn = if commands::is_blocking(words) { c.own().await? } else { c.conn() };
                let v = conn.send(&build(words)).await?;
                reply::render(words, v, max)
            },
        }
    }

    /// The command names the server documents (`COMMAND DOCS`), else the
    /// ones it lists (`COMMAND`), else [`commands::STATIC`].
    async fn command_completions(&self, conn: &mut Conn) -> Vec<Completion> {
        if let Ok(docs) = conn.query(redis::cmd("COMMAND").arg("DOCS")).await {
            let out = docs_completions(docs);
            if !out.is_empty() {
                return out;
            }
        }
        if let Ok(R::Array(list)) = conn.query(&redis::cmd("COMMAND")).await {
            let out: Vec<Completion> = list
                .iter()
                .filter_map(|c| match c {
                    R::Array(f) => {
                        let name = reply::text(f.first()?)?.to_ascii_uppercase();
                        let arity = f.get(1).and_then(reply::text).unwrap_or_default();
                        Some(Completion::new(name, CompletionKind::Command).detail(format!("arity {arity}")))
                    },
                    _ => None,
                })
                .collect();
            if !out.is_empty() {
                return out;
            }
        }
        commands::STATIC
            .iter()
            .map(|(name, syntax)| Completion::new(*name, CompletionKind::Command).detail(format!("{name} {syntax}")))
            .collect()
    }
}

/// `show <key>`'s key.
fn show_key(words: &[String]) -> Result<&str> {
    match words {
        [_, key] => Ok(key),
        _ => Err(Error::parse("show <key>")),
    }
}

/// The pairs of a map reply (RESP3 map or flat RESP2 array).
fn map_pairs(v: R) -> Vec<(String, R)> {
    let pairs = match v {
        R::Map(m) => m,
        R::Array(a) => {
            let mut out = Vec::new();
            let mut it = a.into_iter();
            while let (Some(k), Some(v)) = (it.next(), it.next()) {
                out.push((k, v));
            }
            out
        },
        _ => Vec::new(),
    };
    pairs.into_iter().map(|(k, v)| (reply::text(&k).unwrap_or_default(), v)).collect()
}

/// A command's syntax from its `COMMAND DOCS` arguments.
fn syntax(args: R) -> String {
    let (R::Array(args) | R::Set(args)) = args else { return String::new() };
    args.into_iter().map(argument).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

fn argument(arg: R) -> String {
    let f = map_pairs(arg);
    let get = |k: &str| f.iter().find(|(n, _)| n == k).and_then(|(_, v)| reply::text(v));
    let flags: Vec<String> = match f.iter().find(|(n, _)| n == "flags") {
        Some((_, R::Array(fl) | R::Set(fl))) => fl.iter().filter_map(reply::text).collect(),
        _ => Vec::new(),
    };
    let kind = get("type").unwrap_or_default();
    let children = f.iter().find(|(n, _)| n == "arguments").map(|(_, v)| v.clone());
    let mut body = match kind.as_str() {
        "oneof" => match children {
            Some(R::Array(c)) => c.into_iter().map(argument).collect::<Vec<_>>().join("|"),
            _ => String::new(),
        },
        "block" => children.map(syntax).unwrap_or_default(),
        "pure-token" => String::new(),
        _ => get("display_text").or_else(|| get("name")).unwrap_or_default(),
    };
    if let Some(token) = get("token") {
        body = if body.is_empty() { token } else { format!("{token} {body}") };
    }
    if flags.iter().any(|f| f == "multiple") {
        body = format!("{body} [{body} ...]");
    }
    if flags.iter().any(|f| f == "optional") { format!("[{body}]") } else { body }
}

/// Completions from a `COMMAND DOCS` reply, subcommands included.
fn docs_completions(docs: R) -> Vec<Completion> {
    let mut out = Vec::new();
    for (name, doc) in map_pairs(docs) {
        let doc = map_pairs(doc);
        let label = name.replace('|', " ").to_ascii_uppercase();
        let summary = doc.iter().find(|(k, _)| k == "summary").and_then(|(_, v)| reply::text(v)).unwrap_or_default();
        let args = doc.iter().find(|(k, _)| k == "arguments").map(|(_, v)| syntax(v.clone())).unwrap_or_default();
        let detail = match (args.is_empty(), summary.is_empty()) {
            (true, _) => format!("{label} — {summary}"),
            (false, true) => format!("{label} {args}"),
            (false, false) => format!("{label} {args} — {summary}"),
        };
        let subs = doc.into_iter().find(|(k, _)| k == "subcommands").map(|(_, v)| v);
        let has_subs = subs.is_some();
        if let Some(subs) = subs {
            out.extend(docs_completions(subs));
        }
        // A container is completed through its subcommands.
        if !has_subs || label.contains(' ') {
            out.push(Completion::new(label, CompletionKind::Command).detail(detail));
        } else {
            out.push(Completion::new(label, CompletionKind::Command).detail(summary));
        }
    }
    out
}

#[async_trait]
impl Driver for RedisDriver {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let mut words = split::words(statement)?;
        if words.is_empty() {
            return Ok(());
        }
        let target = take_target(&mut words)?;
        for out in self.run(&words, target, exec).await? {
            if !exec.sink.emit(out) {
                break;
            }
        }
        Ok(())
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        tree::children(&self.backend, &self.delimiter, self.current_db(), path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        let (mut conn, found) = match &self.backend {
            Backend::Single(s) => {
                let conn = s.browse(self.current_db()).await?;
                let f = Filter { pattern: None, kind: None, cap: COMPLETION_KEYS, calls: 20 };
                let found = keys::scan(&conn, &f).await;
                (conn, found)
            },
            Backend::Cluster(c) => {
                let f = Filter { pattern: None, kind: None, cap: COMPLETION_KEYS, calls: 20 };
                (c.conn(), keys::scan_cluster(c, &f).await)
            },
        };
        let mut out = self.command_completions(&mut conn).await;
        out.extend(commands::SPECIAL.iter().map(|(name, syntax, what)| {
            Completion::new(*name, CompletionKind::Command).detail(format!("{name} {syntax} — {what}"))
        }));
        let mut seen = HashSet::new();
        out.retain(|c| seen.insert(c.label.clone()));
        if let Ok(found) = found {
            let mut ks: Vec<String> = found.keys.into_iter().filter_map(|(_, k)| String::from_utf8(k).ok()).collect();
            ks.sort();
            ks.dedup();
            out.extend(ks.into_iter().map(|k| Completion::new(k, CompletionKind::Key)));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        split::words(s).unwrap()
    }

    #[test]
    fn targets() {
        let mut words = w("@3 GET k");
        assert_eq!(take_target(&mut words).unwrap(), Target::Db(3));
        assert_eq!(words, w("GET k"));
        let mut words = w("@127.0.0.1:7000 INFO");
        assert_eq!(take_target(&mut words).unwrap(), Target::Node("127.0.0.1".into(), 7000));
        let mut words = w("@[::1]:7000 PING");
        assert_eq!(take_target(&mut words).unwrap(), Target::Node("::1".into(), 7000));
        let mut words = w("GET @x");
        assert_eq!(take_target(&mut words).unwrap(), Target::Current);
        assert!(take_target(&mut w("@nonsense GET k")).is_err());
        assert!(take_target(&mut w("@2")).is_err());
    }

    #[test]
    fn commands_are_built_uppercase() {
        let cmd = build(&w("config get maxmemory"));
        let args: Vec<Vec<u8>> = cmd
            .args_iter()
            .map(|a| match a {
                redis::Arg::Simple(b) => b.to_vec(),
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(args, vec![b"CONFIG".to_vec(), b"GET".to_vec(), b"maxmemory".to_vec()]);
        assert_eq!(scan_args(&w("SCAN 0 MATCH u:* COUNT 10 TYPE hash")), (Some("u:*".into()), Some("hash".into())));
        assert_eq!(find_args(&w("find a* type set")).unwrap(), ("a*".into(), Some("set".into())));
        assert!(find_args(&w("find a b")).is_err());
    }

    #[test]
    fn command_docs() {
        let b = |s: &str| R::BulkString(s.as_bytes().to_vec());
        let arg = |pairs: Vec<(&str, R)>| R::Array(pairs.into_iter().flat_map(|(k, v)| [b(k), v]).collect());
        let set_doc = arg(vec![
            ("summary", b("Sets the string value of a key")),
            (
                "arguments",
                R::Array(vec![
                    arg(vec![("name", b("key")), ("type", b("key"))]),
                    arg(vec![("name", b("value")), ("type", b("string"))]),
                    arg(vec![
                        ("name", b("condition")),
                        ("type", b("oneof")),
                        ("flags", R::Array(vec![b("optional")])),
                        (
                            "arguments",
                            R::Array(vec![
                                arg(vec![("name", b("nx")), ("type", b("pure-token")), ("token", b("NX"))]),
                                arg(vec![("name", b("xx")), ("type", b("pure-token")), ("token", b("XX"))]),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]);
        let config = arg(vec![
            ("summary", b("container")),
            ("subcommands", arg(vec![("config|get", arg(vec![("summary", b("Gets config"))]))])),
        ]);
        let out = docs_completions(R::Array(vec![b("set"), set_doc, b("config"), config]));
        let set = out.iter().find(|c| c.label == "SET").unwrap();
        assert_eq!(set.detail.as_deref(), Some("SET key value [NX|XX] — Sets the string value of a key"));
        assert!(out.iter().any(|c| c.label == "CONFIG GET"));
    }
}
