//! The NATS command language: one line, one command.

use std::time::Duration;

use crate::core::{Error, Result, split};

use crate::drivers::nats::{
    args::{Args, parse_duration, usage_error},
    read::ReadOpts,
    time::parse_rfc3339,
};

/// Each command's syntax, as `help` and parse errors show it.
pub mod usage {
    pub const PUBLISH: &str = "pub <subject> [payload…] [--header k=v]… [--reply <subject>] [--js]";
    pub const JS_PUBLISH: &str = "js pub <subject> [payload…] [--header k=v]…";
    pub const SUBSCRIBE: &str = "sub <subject> [--queue <group>] [--limit N] [--timeout <dur>] [--follow]";
    pub const REQUEST: &str = "req <subject> [payload…] [--header k=v]… [--timeout <dur>]";
    pub const SERVER: &str = "server";
    pub const ACCOUNT: &str = "account";
    pub const STREAMS: &str = "streams";
    pub const STREAM: &str = "stream <name>";
    pub const SUBJECTS: &str = "subjects <stream> [filter]";
    pub const CONSUMERS: &str = "consumers <stream>";
    pub const CONSUME: &str = "consume <stream> [--from first|last|new|last-per-subject|<seq>|-<n>|<time>|<dur>] \
                               [--subject <filter>] [--limit N] [--timeout <dur>] [--follow]";
    pub const GET: &str = "get <stream> <seq>|last [--subject <subject>]";
    pub const KV: &str = "kv";
    pub const KV_GET: &str = "kv get <bucket> <key> [--revision N]";
    pub const KV_PUT: &str = "kv put <bucket> <key> <value…>";
    pub const KV_DEL: &str = "kv del <bucket> <key>";
    pub const KV_KEYS: &str = "kv keys <bucket>";
    pub const KV_HISTORY: &str = "kv history <bucket> <key>";
    pub const KV_INFO: &str = "kv info <bucket>";
}

/// One parsed command.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Publish a message (to JetStream, waiting for its ack, with `js`).
    Publish {
        subject: String,
        payload: Vec<u8>,
        headers: Vec<(String, String)>,
        reply: Option<String>,
        js: bool,
    },
    /// Read a core NATS subscription.
    Subscribe {
        subject: String,
        queue: Option<String>,
        read: ReadOpts,
    },
    /// Send a request and wait for the reply.
    Request {
        subject: String,
        payload: Vec<u8>,
        headers: Vec<(String, String)>,
        timeout: Option<Duration>,
    },
    /// The connected server's INFO.
    Server,
    /// The JetStream account info.
    Account,
    /// List streams.
    Streams,
    /// One stream's info.
    Stream {
        name: String,
    },
    /// A stream's subjects and their message counts.
    Subjects {
        stream: String,
        filter: Option<String>,
    },
    /// A stream's consumers.
    Consumers {
        stream: String,
    },
    /// Read a stream through an ephemeral ordered consumer.
    Consume {
        stream: String,
        from: From,
        subject: Option<String>,
        read: ReadOpts,
    },
    /// One stored message.
    Get {
        stream: String,
        at: At,
        subject: Option<String>,
    },
    /// List KV buckets.
    KvList,
    KvGet {
        bucket: String,
        key: String,
        revision: Option<u64>,
    },
    KvPut {
        bucket: String,
        key: String,
        value: Vec<u8>,
    },
    KvDel {
        bucket: String,
        key: String,
    },
    KvKeys {
        bucket: String,
    },
    KvHistory {
        bucket: String,
        key: String,
    },
    KvInfo {
        bucket: String,
    },
}

/// Where `consume` starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum From {
    /// The first stored message.
    #[default]
    First,
    /// The last stored message.
    Last,
    /// Only messages stored from now on.
    New,
    /// The last message of each subject.
    LastPerSubject,
    /// A stream sequence.
    Seq(u64),
    /// The last `n` messages.
    Tail(u64),
    /// The first message stored at or after this time (ns since the epoch).
    Time(i128),
    /// The first message stored at most this long ago.
    Ago(Duration),
}

impl std::str::FromStr for From {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, String> {
        Ok(match s {
            "first" | "all" | "earliest" | "beginning" => Self::First,
            "last" => Self::Last,
            "new" | "latest" | "end" => Self::New,
            "last-per-subject" => Self::LastPerSubject,
            _ if s.starts_with('-') => match s[1..].parse::<u64>() {
                Ok(n) if n > 0 => Self::Tail(n),
                _ => return Err(format!("{s}: expected -<n> with n ≥ 1")),
            },
            _ if s.bytes().all(|b| b.is_ascii_digit()) => match s.parse::<u64>() {
                Ok(n) if n > 0 => Self::Seq(n),
                _ => return Err(format!("{s}: sequences start at 1")),
            },
            _ => match parse_rfc3339(s) {
                Some(ns) => Self::Time(ns),
                None => Self::Ago(parse_duration(s).map_err(|_| {
                    format!("{s}: expected first, last, new, last-per-subject, a sequence, -<n>, a time or a duration")
                })?),
            },
        })
    }
}

/// Which message `get` fetches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    Seq(u64),
    Last,
}

/// The verbs, with their syntax (for completion).
pub const VERBS: &[(&str, &str)] = &[
    ("pub", usage::PUBLISH),
    ("publish", usage::PUBLISH),
    ("sub", usage::SUBSCRIBE),
    ("subscribe", usage::SUBSCRIBE),
    ("req", usage::REQUEST),
    ("request", usage::REQUEST),
    ("server", usage::SERVER),
    ("account", usage::ACCOUNT),
    ("streams", usage::STREAMS),
    ("stream", usage::STREAM),
    ("subjects", usage::SUBJECTS),
    ("consumers", usage::CONSUMERS),
    ("consume", usage::CONSUME),
    ("get", usage::GET),
    ("js", usage::JS_PUBLISH),
    ("kv", usage::KV),
];

/// Parse one line.
pub fn parse(line: &str) -> Result<Command> {
    let words = split::words(line)?;
    let Some((verb, rest)) = words.split_first() else {
        return Err(Error::parse("empty command"));
    };
    match verb.as_str() {
        "pub" | "publish" | "produce" => publish(rest, false, usage::PUBLISH),
        "sub" | "subscribe" => {
            let u = usage::SUBSCRIBE;
            let a = Args::parse(rest, &["follow"], &["queue", "limit", "timeout"], u)?;
            a.arity(1, 1, u)?;
            Ok(Command::Subscribe {
                subject: a.pos[0].clone(),
                queue: a.value("queue").map(str::to_owned),
                read: ReadOpts::from_args(&a, u)?,
            })
        },
        "req" | "request" => {
            let u = usage::REQUEST;
            let a = Args::parse(rest, &[], &["header", "timeout"], u)?;
            a.arity(1, usize::MAX, u)?;
            Ok(Command::Request {
                subject: a.pos[0].clone(),
                payload: a.rest(1).into_bytes(),
                headers: a.headers(u)?,
                timeout: a.duration("timeout", u)?,
            })
        },
        "server" | "info" => no_args(rest, usage::SERVER, Command::Server),
        "account" => no_args(rest, usage::ACCOUNT, Command::Account),
        "streams" => no_args(rest, usage::STREAMS, Command::Streams),
        "stream" => one(rest, usage::STREAM).map(|name| Command::Stream { name }),
        "subjects" => {
            let a = Args::parse(rest, &[], &[], usage::SUBJECTS)?;
            a.arity(1, 2, usage::SUBJECTS)?;
            Ok(Command::Subjects { stream: a.pos[0].clone(), filter: a.pos.get(1).cloned() })
        },
        "consumers" => one(rest, usage::CONSUMERS).map(|stream| Command::Consumers { stream }),
        "consume" => {
            let u = usage::CONSUME;
            let a = Args::parse(rest, &["follow"], &["from", "subject", "limit", "timeout"], u)?;
            a.arity(1, 1, u)?;
            let from = match a.value("from") {
                Some(f) => f.parse::<From>().map_err(|e| usage_error(format!("--from {e}"), u))?,
                None => From::First,
            };
            Ok(Command::Consume {
                stream: a.pos[0].clone(),
                from,
                subject: a.value("subject").map(str::to_owned),
                read: ReadOpts::from_args(&a, u)?,
            })
        },
        "get" => {
            let u = usage::GET;
            let a = Args::parse(rest, &[], &["subject"], u)?;
            a.arity(2, 2, u)?;
            let at = match a.pos[1].as_str() {
                "last" => At::Last,
                s => At::Seq(s.parse().map_err(|_| usage_error(format!("{s}: not a sequence"), u))?),
            };
            Ok(Command::Get { stream: a.pos[0].clone(), at, subject: a.value("subject").map(str::to_owned) })
        },
        "js" => match rest.split_first() {
            Some((sub, rest)) if sub == "pub" || sub == "publish" => publish(rest, true, usage::JS_PUBLISH),
            _ => Err(usage_error("expected js pub", usage::JS_PUBLISH)),
        },
        "kv" => kv(rest),
        other => Err(Error::parse(format!(
            "unknown command {other:?} (try pub, sub, req, server, streams, stream, consume, get, kv; :DB help lists them)"
        ))),
    }
}

fn publish(rest: &[String], js: bool, u: &str) -> Result<Command> {
    let (flags, valued): (&[&str], &[&str]) = if js { (&[], &["header"]) } else { (&["js"], &["header", "reply"]) };
    let a = Args::parse(rest, flags, valued, u)?;
    a.arity(1, usize::MAX, u)?;
    let js = js || a.flag("js");
    let reply = a.value("reply").map(str::to_owned);
    if js && reply.is_some() {
        return Err(usage_error("--reply can't be used with --js", u));
    }
    Ok(Command::Publish {
        subject: a.pos[0].clone(),
        payload: a.rest(1).into_bytes(),
        headers: a.headers(u)?,
        reply,
        js,
    })
}

fn kv(rest: &[String]) -> Result<Command> {
    let Some((sub, rest)) = rest.split_first() else { return Ok(Command::KvList) };
    match sub.as_str() {
        "ls" | "list" | "buckets" => no_args(rest, usage::KV, Command::KvList),
        "get" => {
            let u = usage::KV_GET;
            let a = Args::parse(rest, &[], &["revision"], u)?;
            a.arity(2, 2, u)?;
            Ok(Command::KvGet { bucket: a.pos[0].clone(), key: a.pos[1].clone(), revision: a.parsed("revision", u)? })
        },
        "put" => {
            let u = usage::KV_PUT;
            let a = Args::parse(rest, &[], &[], u)?;
            a.arity(3, usize::MAX, u)?;
            Ok(Command::KvPut { bucket: a.pos[0].clone(), key: a.pos[1].clone(), value: a.rest(2).into_bytes() })
        },
        "del" | "delete" | "rm" => two(rest, usage::KV_DEL).map(|(bucket, key)| Command::KvDel { bucket, key }),
        "keys" => one(rest, usage::KV_KEYS).map(|bucket| Command::KvKeys { bucket }),
        "history" => two(rest, usage::KV_HISTORY).map(|(bucket, key)| Command::KvHistory { bucket, key }),
        "info" | "status" => one(rest, usage::KV_INFO).map(|bucket| Command::KvInfo { bucket }),
        other => Err(Error::parse(format!("unknown kv command {other:?} (get, put, del, keys, history, info)"))),
    }
}

fn no_args(rest: &[String], u: &str, cmd: Command) -> Result<Command> {
    Args::parse(rest, &[], &[], u)?.arity(0, 0, u)?;
    Ok(cmd)
}

fn one(rest: &[String], u: &str) -> Result<String> {
    let a = Args::parse(rest, &[], &[], u)?;
    a.arity(1, 1, u)?;
    Ok(a.pos[0].clone())
}

fn two(rest: &[String], u: &str) -> Result<(String, String)> {
    let a = Args::parse(rest, &[], &[], u)?;
    a.arity(2, 2, u)?;
    Ok((a.pos[0].clone(), a.pos[1].clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Command {
        parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    fn err(s: &str) -> String {
        match parse(s) {
            Err(Error::Parse(m)) => m,
            other => panic!("{s}: expected a parse error, got {other:?}"),
        }
    }

    #[test]
    fn publish() {
        assert_eq!(
            p(r#"pub orders.new {"id": 1} --header a=b --header c=d"#),
            Command::Publish {
                subject: "orders.new".into(),
                payload: br#"{"id": 1}"#.to_vec(),
                headers: vec![("a".into(), "b".into()), ("c".into(), "d".into())],
                reply: None,
                js: false,
            }
        );
        assert!(matches!(p("publish s 'hello world'"), Command::Publish { payload, .. } if payload == b"hello world"));
        assert!(matches!(p("produce s"), Command::Publish { payload, .. } if payload.is_empty()));
        assert!(matches!(p("pub s x --reply r"), Command::Publish { reply: Some(r), .. } if r == "r"));
        assert!(matches!(p("pub s x --js"), Command::Publish { js: true, .. }));
        assert!(
            matches!(p("js pub s x --header k=v"), Command::Publish { js: true, headers, .. } if headers.len() == 1)
        );
        assert!(err("pub").contains("usage: pub <subject>"));
        assert!(err("pub s --header nokv").contains("key=value"));
        assert!(err("pub s --js --reply r").contains("--reply"));
        assert!(err("js pub s --reply r").contains("unknown option --reply"));
        assert!(err("js sub s").contains("js pub"));
    }

    #[test]
    fn subscribe_and_request() {
        assert_eq!(
            p("sub orders.> --queue q --limit 5 --timeout 2s"),
            Command::Subscribe {
                subject: "orders.>".into(),
                queue: Some("q".into()),
                read: ReadOpts { limit: Some(5), timeout: Some(Duration::from_secs(2)), follow: false },
            }
        );
        assert!(matches!(p("subscribe a --follow"), Command::Subscribe { read: ReadOpts { follow: true, .. }, .. }));
        assert!(err("sub").contains("missing argument"));
        assert!(err("sub a b").contains("unexpected argument"));
        assert!(err("sub a --limit 0").contains("at least 1"));
        assert!(err("sub a --timeout 5x").contains("--timeout"));
        assert_eq!(
            p("req svc.time ping --timeout 500ms --header x=y"),
            Command::Request {
                subject: "svc.time".into(),
                payload: b"ping".to_vec(),
                headers: vec![("x".into(), "y".into())],
                timeout: Some(Duration::from_millis(500)),
            }
        );
        assert!(err("request").contains("usage: req"));
    }

    #[test]
    fn jetstream() {
        assert_eq!(p("server"), Command::Server);
        assert_eq!(p("info"), Command::Server);
        assert_eq!(p("account"), Command::Account);
        assert_eq!(p("streams"), Command::Streams);
        assert!(err("streams x").contains("unexpected"));
        assert_eq!(p("stream ORDERS"), Command::Stream { name: "ORDERS".into() });
        assert!(err("stream").contains("usage: stream <name>"));
        assert_eq!(p("subjects S a.*"), Command::Subjects { stream: "S".into(), filter: Some("a.*".into()) });
        assert_eq!(p("consumers S"), Command::Consumers { stream: "S".into() });
        assert_eq!(
            p("consume S --from -50 --subject a.b --limit 50"),
            Command::Consume {
                stream: "S".into(),
                from: From::Tail(50),
                subject: Some("a.b".into()),
                read: ReadOpts { limit: Some(50), ..Default::default() },
            }
        );
        assert!(matches!(p("consume S"), Command::Consume { from: From::First, .. }));
        assert!(err("consume S --from nonsense").contains("--from"));
        assert!(err("consume").contains("usage: consume"));
        assert_eq!(p("get S 5"), Command::Get { stream: "S".into(), at: At::Seq(5), subject: None });
        assert_eq!(
            p("get S last --subject a"),
            Command::Get { stream: "S".into(), at: At::Last, subject: Some("a".into()) }
        );
        assert!(err("get S x").contains("not a sequence"));
        assert!(err("get S").contains("usage: get"));
    }

    #[test]
    fn from_values() {
        assert_eq!("first".parse::<From>(), Ok(From::First));
        assert_eq!("last".parse::<From>(), Ok(From::Last));
        assert_eq!("new".parse::<From>(), Ok(From::New));
        assert_eq!("last-per-subject".parse::<From>(), Ok(From::LastPerSubject));
        assert_eq!("42".parse::<From>(), Ok(From::Seq(42)));
        assert_eq!("-10".parse::<From>(), Ok(From::Tail(10)));
        assert_eq!("10m".parse::<From>(), Ok(From::Ago(Duration::from_secs(600))));
        assert_eq!("1970-01-01T00:00:01Z".parse::<From>(), Ok(From::Time(1_000_000_000)));
        assert!("0".parse::<From>().is_err());
        assert!("-0".parse::<From>().is_err());
        assert!("-x".parse::<From>().is_err());
        assert!("soon".parse::<From>().is_err());
    }

    #[test]
    fn kv() {
        assert_eq!(p("kv"), Command::KvList);
        assert_eq!(p("kv ls"), Command::KvList);
        assert_eq!(p("kv get b k"), Command::KvGet { bucket: "b".into(), key: "k".into(), revision: None });
        assert_eq!(
            p("kv get b k --revision 3"),
            Command::KvGet { bucket: "b".into(), key: "k".into(), revision: Some(3) }
        );
        assert_eq!(
            p("kv put b k some value"),
            Command::KvPut { bucket: "b".into(), key: "k".into(), value: b"some value".to_vec() }
        );
        assert_eq!(p("kv del b k"), Command::KvDel { bucket: "b".into(), key: "k".into() });
        assert_eq!(p("kv keys b"), Command::KvKeys { bucket: "b".into() });
        assert_eq!(p("kv history b k"), Command::KvHistory { bucket: "b".into(), key: "k".into() });
        assert_eq!(p("kv info b"), Command::KvInfo { bucket: "b".into() });
        assert!(err("kv put b k").contains("usage: kv put"));
        assert!(err("kv get b").contains("usage: kv get"));
        assert!(err("kv frob").contains("unknown kv command"));
    }

    #[test]
    fn unknown_and_quoting() {
        assert!(err("frobnicate").contains("unknown command"));
        assert!(err("").contains("empty"));
        assert!(err("pub s \"unclosed").contains("unclosed"));
    }
}
