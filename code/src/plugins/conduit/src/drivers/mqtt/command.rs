//! The MQTT command language: one line, one command.

use std::time::Duration;

use crate::core::{Error, Result, split};

use crate::drivers::mqtt::{
    args::{Args, usage_error},
    read::ReadOpts,
};

/// Each command's syntax, as `help` and parse errors show it.
pub mod usage {
    pub const PUBLISH: &str = "pub <topic> [payload…] [--qos 0|1|2] [--retain] [--header k=v]… [--content-type <type>]";
    pub const SUBSCRIBE: &str = "sub <filter>… [--qos 0|1|2] [--limit N] [--timeout <dur>] [--follow]";
    pub const RETAINED: &str = "retained <filter>… [--limit N] [--timeout <dur>]";
    pub const TOPICS: &str = "topics [filter] [--timeout <dur>]";
    pub const SYS: &str = "sys [--timeout <dur>]";
}

/// One parsed command.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Publish(crate::drivers::mqtt::session::Outgoing),
    /// Read subscriptions to `filters`.
    Subscribe {
        filters: Vec<String>,
        qos: u8,
        read: ReadOpts,
    },
    /// The retained messages under `filters`.
    Retained {
        filters: Vec<String>,
        read: ReadOpts,
    },
    /// The topics seen on `filter` during `window`.
    Topics {
        filter: String,
        window: Duration,
    },
    /// The broker's `$SYS` topics seen during `window`.
    Sys {
        window: Duration,
    },
}

/// How long `topics` and `sys` listen when no `--timeout` is given.
pub const DISCOVERY_WINDOW: Duration = Duration::from_secs(2);
/// How long `retained` waits for the next retained message when no
/// `--timeout` is given.
pub const RETAINED_TIMEOUT: Duration = Duration::from_secs(1);

/// The verbs, with their syntax (for completion).
pub const VERBS: &[(&str, &str)] = &[
    ("pub", usage::PUBLISH),
    ("publish", usage::PUBLISH),
    ("sub", usage::SUBSCRIBE),
    ("subscribe", usage::SUBSCRIBE),
    ("retained", usage::RETAINED),
    ("topics", usage::TOPICS),
    ("sys", usage::SYS),
];

/// Parse one line.
pub fn parse(line: &str) -> Result<Command> {
    let words = split::words(line)?;
    let Some((verb, rest)) = words.split_first() else {
        return Err(Error::parse("empty command"));
    };
    match verb.as_str() {
        "pub" | "publish" | "produce" => {
            let u = usage::PUBLISH;
            let a = Args::parse(rest, &["retain"], &["qos", "header", "content-type"], u)?;
            a.arity(1, usize::MAX, u)?;
            let topic = a.pos[0].clone();
            if topic.contains(['+', '#']) {
                return Err(usage_error(format!("can't publish to a wildcard topic {topic:?}"), u));
            }
            Ok(Command::Publish(crate::drivers::mqtt::session::Outgoing {
                topic,
                payload: a.rest(1).into_bytes(),
                qos: qos(&a, u)?,
                retain: a.flag("retain"),
                headers: a.headers(u)?,
                content_type: a.value("content-type").map(str::to_owned),
            }))
        },
        "sub" | "subscribe" | "consume" => {
            let u = usage::SUBSCRIBE;
            let a = Args::parse(rest, &["follow"], &["qos", "limit", "timeout"], u)?;
            a.arity(1, usize::MAX, u)?;
            Ok(Command::Subscribe { filters: filters(&a.pos, u)?, qos: qos(&a, u)?, read: ReadOpts::from_args(&a, u)? })
        },
        "retained" => {
            let u = usage::RETAINED;
            let a = Args::parse(rest, &[], &["limit", "timeout"], u)?;
            a.arity(1, usize::MAX, u)?;
            let mut read = ReadOpts::from_args(&a, u)?;
            read.timeout.get_or_insert(RETAINED_TIMEOUT);
            Ok(Command::Retained { filters: filters(&a.pos, u)?, read })
        },
        "topics" => {
            let u = usage::TOPICS;
            let a = Args::parse(rest, &[], &["timeout"], u)?;
            a.arity(0, 1, u)?;
            let filter = a.pos.first().cloned().unwrap_or_else(|| "#".to_owned());
            filters(std::slice::from_ref(&filter), u)?;
            Ok(Command::Topics { filter, window: a.duration("timeout", u)?.unwrap_or(DISCOVERY_WINDOW) })
        },
        "sys" | "$sys" => {
            let u = usage::SYS;
            let a = Args::parse(rest, &[], &["timeout"], u)?;
            a.arity(0, 0, u)?;
            Ok(Command::Sys { window: a.duration("timeout", u)?.unwrap_or(DISCOVERY_WINDOW) })
        },
        other => Err(Error::parse(format!(
            "unknown command {other:?} (pub, sub, retained, topics, sys; :DB help lists them)"
        ))),
    }
}

/// `--qos`, 0 when not given.
fn qos(a: &Args, u: &str) -> Result<u8> {
    match a.parsed::<u8>("qos", u)? {
        None => Ok(0),
        Some(q @ 0..=2) => Ok(q),
        Some(q) => Err(usage_error(format!("--qos {q}: expected 0, 1 or 2"), u)),
    }
}

/// Topic filters, checked: `#` only as the whole last level, `+` only as a
/// whole level.
fn filters(words: &[String], u: &str) -> Result<Vec<String>> {
    for f in words {
        let levels: Vec<&str> = f.split('/').collect();
        let bad = f.is_empty()
            || levels.iter().enumerate().any(|(i, l)| {
                (l.contains('#') && (*l != "#" || i + 1 != levels.len())) || (l.contains('+') && *l != "+")
            });
        if bad {
            return Err(usage_error(format!("invalid topic filter {f:?}"), u));
        }
    }
    Ok(words.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::mqtt::session::Outgoing;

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
            p(r#"pub sensors/t1 {"c": 21.5} --qos 1 --retain --header unit=C --content-type application/json"#),
            Command::Publish(Outgoing {
                topic: "sensors/t1".into(),
                payload: br#"{"c": 21.5}"#.to_vec(),
                qos: 1,
                retain: true,
                headers: vec![("unit".into(), "C".into())],
                content_type: Some("application/json".into()),
            })
        );
        assert!(matches!(p("publish 'a topic' x"), Command::Publish(o) if o.topic == "a topic" && o.qos == 0));
        assert!(matches!(p("produce t"), Command::Publish(o) if o.payload.is_empty()));
        assert!(err("pub").contains("usage: pub"));
        assert!(err("pub a/# x").contains("wildcard"));
        assert!(err("pub a x --qos 3").contains("expected 0, 1 or 2"));
        assert!(err("pub a x --qos x").contains("--qos"));
    }

    #[test]
    fn subscribe() {
        assert_eq!(
            p("sub sensors/# a/+/b --qos 2 --limit 5 --timeout 2s"),
            Command::Subscribe {
                filters: vec!["sensors/#".into(), "a/+/b".into()],
                qos: 2,
                read: ReadOpts { limit: Some(5), timeout: Some(Duration::from_secs(2)), follow: false },
            }
        );
        assert!(matches!(p("consume x --follow"), Command::Subscribe { read: ReadOpts { follow: true, .. }, .. }));
        assert!(err("sub").contains("usage: sub"));
        assert!(err("sub a/#/b").contains("invalid topic filter"));
        assert!(err("sub a/b#").contains("invalid topic filter"));
        assert!(err("sub a+/b").contains("invalid topic filter"));
        assert!(err("sub a --limit 0").contains("at least 1"));
    }

    #[test]
    fn discovery() {
        assert_eq!(
            p("retained sensors/#"),
            Command::Retained {
                filters: vec!["sensors/#".into()],
                read: ReadOpts { timeout: Some(RETAINED_TIMEOUT), ..Default::default() },
            }
        );
        assert!(
            matches!(p("retained a --timeout 3s"), Command::Retained { read, .. } if read.timeout == Some(Duration::from_secs(3)))
        );
        assert!(err("retained").contains("usage: retained"));
        assert!(err("retained a --follow").contains("unknown option"));
        assert_eq!(p("topics"), Command::Topics { filter: "#".into(), window: DISCOVERY_WINDOW });
        assert_eq!(
            p("topics a/# --timeout 1s"),
            Command::Topics { filter: "a/#".into(), window: Duration::from_secs(1) }
        );
        assert!(err("topics a b").contains("unexpected"));
        assert_eq!(p("sys"), Command::Sys { window: DISCOVERY_WINDOW });
        assert!(err("sys x").contains("unexpected"));
        assert!(err("nope").contains("unknown command"));
        assert!(err("").contains("empty"));
    }
}
