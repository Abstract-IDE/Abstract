//! The AMQP command language: one line, one command.

use std::time::Duration;

use crate::core::{Error, Result, split};

use crate::drivers::amqp::{
    args::{Args, usage_error},
    read::ReadOpts,
};

/// Each command's syntax, as `help` and parse errors show it.
pub mod usage {
    pub const PUBLISH: &str = "publish <exchange|\"\"> <routing_key> [payload…] [--header k=v]… [--content-type <type>] \
                               [--persistent] [--priority N] [--expiration <ms>] [--message-id <id>] \
                               [--correlation-id <id>] [--reply-to <queue>]";
    pub const CONSUME: &str = "consume <queue> [--limit N] [--timeout <dur>] [--follow] [--ack|--requeue]";
    pub const GET: &str = "get <queue> [--ack]";
    pub const DECLARE_QUEUE: &str = "declare queue <name> [--durable] [--auto-delete] [--arg k=v]…";
    pub const DECLARE_EXCHANGE: &str = "declare exchange <name> direct|fanout|topic|headers|<type> [--durable] [--auto-delete] [--internal] [--arg k=v]…";
    pub const BIND: &str = "bind <queue> <exchange> [routing_key] [--arg k=v]…";
    pub const UNBIND: &str = "unbind <queue> <exchange> [routing_key] [--arg k=v]…";
    pub const PURGE: &str = "purge <queue>";
    pub const DELETE: &str = "delete queue|exchange <name> [--if-empty] [--if-unused]";
    pub const QUEUES: &str = "queues";
    pub const EXCHANGES: &str = "exchanges";
    pub const BINDINGS: &str = "bindings [queue] [--exchange <exchange>]";
    pub const CONNECTIONS: &str = "connections";
    pub const OVERVIEW: &str = "overview";
}

/// A message to publish.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Publish {
    pub exchange: String,
    pub routing_key: String,
    pub payload: Vec<u8>,
    pub headers: Vec<(String, String)>,
    pub content_type: Option<String>,
    pub persistent: bool,
    pub priority: Option<u8>,
    pub expiration: Option<String>,
    pub message_id: Option<String>,
    pub correlation_id: Option<String>,
    pub reply_to: Option<String>,
}

/// What `consume` does with what it read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Settle {
    /// Put back (nack with requeue): the queue keeps them.
    #[default]
    Requeue,
    /// Acknowledge: they leave the queue.
    Ack,
}

/// A queue or exchange.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entity {
    Queue,
    Exchange,
}

/// One parsed command.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Publish(Publish),
    Consume {
        queue: String,
        read: ReadOpts,
        settle: Settle,
    },
    DeclareQueue {
        name: String,
        durable: bool,
        auto_delete: bool,
        args: Vec<(String, String)>,
    },
    DeclareExchange {
        name: String,
        kind: String,
        durable: bool,
        auto_delete: bool,
        internal: bool,
        args: Vec<(String, String)>,
    },
    Bind {
        queue: String,
        exchange: String,
        routing_key: String,
        args: Vec<(String, String)>,
    },
    Unbind {
        queue: String,
        exchange: String,
        routing_key: String,
        args: Vec<(String, String)>,
    },
    Purge {
        queue: String,
    },
    Delete {
        what: Entity,
        name: String,
        if_empty: bool,
        if_unused: bool,
    },
    Queues,
    Exchanges,
    /// All bindings, a queue's, or those from an exchange.
    Bindings {
        queue: Option<String>,
        exchange: Option<String>,
    },
    Connections,
    Overview,
}

/// The verbs, with their syntax (for completion).
pub const VERBS: &[(&str, &str)] = &[
    ("publish", usage::PUBLISH),
    ("pub", usage::PUBLISH),
    ("consume", usage::CONSUME),
    ("sub", usage::CONSUME),
    ("get", usage::GET),
    ("declare", usage::DECLARE_QUEUE),
    ("bind", usage::BIND),
    ("unbind", usage::UNBIND),
    ("purge", usage::PURGE),
    ("delete", usage::DELETE),
    ("queues", usage::QUEUES),
    ("exchanges", usage::EXCHANGES),
    ("bindings", usage::BINDINGS),
    ("connections", usage::CONNECTIONS),
    ("overview", usage::OVERVIEW),
];

/// Parse one line.
pub fn parse(line: &str) -> Result<Command> {
    let words = split::words(line)?;
    let Some((verb, rest)) = words.split_first() else {
        return Err(Error::parse("empty command"));
    };
    match verb.as_str() {
        "publish" | "pub" | "produce" => {
            let u = usage::PUBLISH;
            let a = Args::parse(
                rest,
                &["persistent"],
                &["header", "content-type", "priority", "expiration", "message-id", "correlation-id", "reply-to"],
                u,
            )?;
            a.arity(2, usize::MAX, u)?;
            let expiration = a.value("expiration").map(str::to_owned);
            if let Some(e) = &expiration
                && e.parse::<u64>().is_err()
            {
                return Err(usage_error(format!("--expiration {e}: milliseconds expected"), u));
            }
            Ok(Command::Publish(Publish {
                exchange: a.pos[0].clone(),
                routing_key: a.pos[1].clone(),
                payload: a.rest(2).into_bytes(),
                headers: a.headers(u)?,
                content_type: a.value("content-type").map(str::to_owned),
                persistent: a.flag("persistent"),
                priority: a.parsed("priority", u)?,
                expiration,
                message_id: a.value("message-id").map(str::to_owned),
                correlation_id: a.value("correlation-id").map(str::to_owned),
                reply_to: a.value("reply-to").map(str::to_owned),
            }))
        },
        "consume" | "sub" | "subscribe" => {
            let u = usage::CONSUME;
            let a = Args::parse(rest, &["follow", "ack", "requeue"], &["limit", "timeout"], u)?;
            a.arity(1, 1, u)?;
            Ok(Command::Consume { queue: a.pos[0].clone(), read: ReadOpts::from_args(&a, u)?, settle: settle(&a, u)? })
        },
        "get" => {
            let u = usage::GET;
            let a = Args::parse(rest, &["ack", "requeue"], &[], u)?;
            a.arity(1, 1, u)?;
            let read = ReadOpts { limit: Some(1), ..ReadOpts::default() };
            Ok(Command::Consume { queue: a.pos[0].clone(), read, settle: settle(&a, u)? })
        },
        "declare" => match rest.split_first() {
            Some((what, rest)) if what == "queue" => {
                let u = usage::DECLARE_QUEUE;
                let a = Args::parse(rest, &["durable", "auto-delete"], &["arg"], u)?;
                a.arity(1, 1, u)?;
                Ok(Command::DeclareQueue {
                    name: a.pos[0].clone(),
                    durable: a.flag("durable"),
                    auto_delete: a.flag("auto-delete"),
                    args: kv_args(&a, u)?,
                })
            },
            Some((what, rest)) if what == "exchange" => {
                let u = usage::DECLARE_EXCHANGE;
                let a = Args::parse(rest, &["durable", "auto-delete", "internal"], &["arg"], u)?;
                a.arity(2, 2, u)?;
                Ok(Command::DeclareExchange {
                    name: a.pos[0].clone(),
                    kind: a.pos[1].clone(),
                    durable: a.flag("durable"),
                    auto_delete: a.flag("auto-delete"),
                    internal: a.flag("internal"),
                    args: kv_args(&a, u)?,
                })
            },
            _ => Err(usage_error(
                "declare what?",
                &format!("{}\n       {}", usage::DECLARE_QUEUE, usage::DECLARE_EXCHANGE),
            )),
        },
        "bind" | "unbind" => {
            let u = if verb == "bind" { usage::BIND } else { usage::UNBIND };
            let a = Args::parse(rest, &[], &["arg"], u)?;
            a.arity(2, 3, u)?;
            let (queue, exchange) = (a.pos[0].clone(), a.pos[1].clone());
            let routing_key = a.pos.get(2).cloned().unwrap_or_default();
            let args = kv_args(&a, u)?;
            Ok(if verb == "bind" {
                Command::Bind { queue, exchange, routing_key, args }
            } else {
                Command::Unbind { queue, exchange, routing_key, args }
            })
        },
        "purge" => {
            let a = Args::parse(rest, &[], &[], usage::PURGE)?;
            a.arity(1, 1, usage::PURGE)?;
            Ok(Command::Purge { queue: a.pos[0].clone() })
        },
        "delete" => {
            let u = usage::DELETE;
            let a = Args::parse(rest, &["if-empty", "if-unused"], &[], u)?;
            a.arity(2, 2, u)?;
            let what = match a.pos[0].as_str() {
                "queue" => Entity::Queue,
                "exchange" => Entity::Exchange,
                other => return Err(usage_error(format!("delete {other:?}? (queue or exchange)"), u)),
            };
            if what == Entity::Exchange && a.flag("if-empty") {
                return Err(usage_error("--if-empty is for queues", u));
            }
            Ok(Command::Delete {
                what,
                name: a.pos[1].clone(),
                if_empty: a.flag("if-empty"),
                if_unused: a.flag("if-unused"),
            })
        },
        "queues" => no_args(rest, usage::QUEUES, Command::Queues),
        "exchanges" => no_args(rest, usage::EXCHANGES, Command::Exchanges),
        "bindings" => {
            let u = usage::BINDINGS;
            let a = Args::parse(rest, &[], &["exchange"], u)?;
            a.arity(0, 1, u)?;
            let (queue, exchange) = (a.pos.first().cloned(), a.value("exchange").map(str::to_owned));
            if queue.is_some() && exchange.is_some() {
                return Err(usage_error("a queue or --exchange, not both", u));
            }
            Ok(Command::Bindings { queue, exchange })
        },
        "connections" => no_args(rest, usage::CONNECTIONS, Command::Connections),
        "overview" => no_args(rest, usage::OVERVIEW, Command::Overview),
        other => Err(Error::parse(format!(
            "unknown command {other:?} (publish, consume, get, declare, bind, purge, delete, queues, exchanges; :DB help lists them)"
        ))),
    }
}

/// How long a peek waits for messages on an empty queue, when asked to
/// (`--timeout`); otherwise it returns as soon as the queue is empty.
pub fn waits_when_empty(read: &ReadOpts) -> Option<Duration> {
    if read.follow { None } else { read.timeout }
}

fn settle(a: &Args, u: &str) -> Result<Settle> {
    match (a.flag("ack"), a.flag("requeue")) {
        (true, true) => Err(usage_error("--ack and --requeue exclude each other", u)),
        (true, false) => Ok(Settle::Ack),
        _ => Ok(Settle::Requeue),
    }
}

fn kv_args(a: &Args, u: &str) -> Result<Vec<(String, String)>> {
    a.values("arg")
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) if !k.is_empty() => Ok((k.to_owned(), v.to_owned())),
            _ => Err(usage_error(format!("--arg {kv}: expected key=value"), u)),
        })
        .collect()
}

fn no_args(rest: &[String], u: &str, cmd: Command) -> Result<Command> {
    Args::parse(rest, &[], &[], u)?.arity(0, 0, u)?;
    Ok(cmd)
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
            p(
                r#"publish amq.topic orders.new {"id": 1} --header a=b --content-type application/json --persistent --priority 5 --expiration 60000 --message-id m1 --correlation-id c1 --reply-to r"#
            ),
            Command::Publish(Publish {
                exchange: "amq.topic".into(),
                routing_key: "orders.new".into(),
                payload: br#"{"id": 1}"#.to_vec(),
                headers: vec![("a".into(), "b".into())],
                content_type: Some("application/json".into()),
                persistent: true,
                priority: Some(5),
                expiration: Some("60000".into()),
                message_id: Some("m1".into()),
                correlation_id: Some("c1".into()),
                reply_to: Some("r".into()),
            })
        );
        assert!(
            matches!(p(r#"pub "" myq hello"#), Command::Publish(m) if m.exchange.is_empty() && m.routing_key == "myq")
        );
        assert!(matches!(p("produce x k"), Command::Publish(m) if m.payload.is_empty()));
        assert!(err("publish x").contains("usage: publish"));
        assert!(err("publish x k --priority 300").contains("--priority"));
        assert!(err("publish x k --expiration 5s").contains("milliseconds"));
    }

    #[test]
    fn consume() {
        assert_eq!(
            p("consume jobs --limit 5 --timeout 2s --ack"),
            Command::Consume {
                queue: "jobs".into(),
                read: ReadOpts { limit: Some(5), timeout: Some(Duration::from_secs(2)), follow: false },
                settle: Settle::Ack,
            }
        );
        assert!(matches!(
            p("sub jobs --follow"),
            Command::Consume { read: ReadOpts { follow: true, .. }, settle: Settle::Requeue, .. }
        ));
        assert!(matches!(p("consume jobs --requeue"), Command::Consume { settle: Settle::Requeue, .. }));
        assert_eq!(
            p("get jobs"),
            Command::Consume {
                queue: "jobs".into(),
                read: ReadOpts { limit: Some(1), ..Default::default() },
                settle: Settle::Requeue
            }
        );
        assert!(matches!(p("get jobs --ack"), Command::Consume { settle: Settle::Ack, .. }));
        assert!(err("consume").contains("usage: consume"));
        assert!(err("consume q --ack --requeue").contains("exclude"));
        assert!(err("get q --limit 3").contains("unknown option"));
        let r = ReadOpts { timeout: Some(Duration::from_secs(1)), ..Default::default() };
        assert_eq!(waits_when_empty(&r), Some(Duration::from_secs(1)));
        assert_eq!(waits_when_empty(&ReadOpts::default()), None);
    }

    #[test]
    fn topology() {
        assert_eq!(
            p("declare queue jobs --durable --arg x-queue-type=quorum --arg x-max-length=10"),
            Command::DeclareQueue {
                name: "jobs".into(),
                durable: true,
                auto_delete: false,
                args: vec![("x-queue-type".into(), "quorum".into()), ("x-max-length".into(), "10".into())],
            }
        );
        assert_eq!(
            p("declare exchange ev topic --durable --internal"),
            Command::DeclareExchange {
                name: "ev".into(),
                kind: "topic".into(),
                durable: true,
                auto_delete: false,
                internal: true,
                args: vec![]
            }
        );
        assert!(err("declare").contains("declare what"));
        assert!(err("declare exchange ev").contains("usage: declare exchange"));
        assert!(err("declare queue q --arg nokv").contains("key=value"));
        assert_eq!(
            p("bind q ex rk"),
            Command::Bind { queue: "q".into(), exchange: "ex".into(), routing_key: "rk".into(), args: vec![] }
        );
        assert_eq!(
            p("unbind q ex"),
            Command::Unbind { queue: "q".into(), exchange: "ex".into(), routing_key: String::new(), args: vec![] }
        );
        assert!(err("bind q").contains("usage: bind"));
        assert_eq!(p("purge q"), Command::Purge { queue: "q".into() });
        assert_eq!(
            p("delete queue q --if-empty"),
            Command::Delete { what: Entity::Queue, name: "q".into(), if_empty: true, if_unused: false }
        );
        assert_eq!(
            p("delete exchange e --if-unused"),
            Command::Delete { what: Entity::Exchange, name: "e".into(), if_empty: false, if_unused: true }
        );
        assert!(err("delete exchange e --if-empty").contains("for queues"));
        assert!(err("delete topic t").contains("queue or exchange"));
    }

    #[test]
    fn listings() {
        assert_eq!(p("queues"), Command::Queues);
        assert_eq!(p("exchanges"), Command::Exchanges);
        assert_eq!(p("bindings"), Command::Bindings { queue: None, exchange: None });
        assert_eq!(p("bindings q"), Command::Bindings { queue: Some("q".into()), exchange: None });
        assert_eq!(p("bindings --exchange e"), Command::Bindings { queue: None, exchange: Some("e".into()) });
        assert!(err("bindings q --exchange e").contains("not both"));
        assert_eq!(p("connections"), Command::Connections);
        assert_eq!(p("overview"), Command::Overview);
        assert!(err("queues x").contains("unexpected"));
        assert!(err("frob").contains("unknown command"));
        assert!(err("").contains("empty"));
    }
}
