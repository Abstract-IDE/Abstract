//! The command language: one command per line, a lowercase verb, its
//! arguments, then `--flag value` options (`--flag=value` works too; `--`
//! ends the options).

use std::time::Duration;

use crate::core::{Error, Result, split};

use crate::drivers::kafka::{offset::OffsetSpec, time};

/// Every command: its verb, its syntax, what it does. The help text, the
/// completions and the usage hints in errors come from here.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    ("topics", "topics", "list topics: partitions, replication, internal"),
    (
        "describe",
        "describe <topic>",
        "partitions of a topic: leader, replicas, ISR, offsets, message count (alias: partitions)",
    ),
    (
        "consume",
        "consume <topic> [--from beginning|end|<offset>|-N|<time>] [--partition P] [--limit N] [--follow] [--timeout D]",
        "read messages (aliases: subscribe, sub)",
    ),
    (
        "produce",
        "produce <topic> <payload> [--key K] [--partition P] [--header k=v]... [--timeout D]",
        "write one message (aliases: publish, pub)",
    ),
    ("brokers", "brokers", "brokers of the cluster: id, host, port, rack, controller (alias: cluster)"),
    ("groups", "groups", "consumer groups: state, protocol, members"),
    ("group", "group <id>", "a consumer group's committed offsets and lag per partition, and members"),
    ("config", "config <topic> | config --broker <id>", "a topic's (or broker's) configuration"),
    (
        "create",
        "create topic <name> [--partitions N] [--replication R] [--config k=v]...",
        "create a topic (broker defaults when not given)",
    ),
    ("delete", "delete topic <name> | delete group <id>", "delete a topic, or an empty consumer group"),
    (
        "commit",
        "commit <group> <topic> --to beginning|end|<offset>|-N|<time> [--partition P]",
        "set a consumer group's committed offsets (the group must have no active members)",
    ),
    ("help", "help", "this list"),
];

/// A parsed command.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Help,
    Topics,
    Describe(String),
    Config(ConfigTarget),
    Brokers,
    Groups,
    Group(String),
    Consume(Consume),
    Produce(Produce),
    CreateTopic(CreateTopic),
    DeleteTopic(String),
    DeleteGroup(String),
    Commit(Commit),
}

/// Whose configuration `config` shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigTarget {
    Topic(String),
    Broker(i32),
}

/// `consume`.
#[derive(Clone, Debug, PartialEq)]
pub struct Consume {
    pub topic: String,
    /// `None`: the last `limit` messages, or only new ones with `--follow`.
    pub from: Option<OffsetSpec>,
    pub partition: Option<i32>,
    /// `None`: 50, or unlimited with `--follow`.
    pub limit: Option<usize>,
    pub follow: bool,
    /// Stop after this long.
    pub timeout: Option<Duration>,
}

/// `produce`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Produce {
    pub topic: String,
    pub payload: String,
    pub key: Option<String>,
    /// `None`: by the key's hash (like Kafka's default partitioner), or
    /// round-robin without a key.
    pub partition: Option<i32>,
    pub headers: Vec<(String, String)>,
    /// How long the broker may take to replicate it.
    pub timeout: Option<Duration>,
}

/// `create topic`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateTopic {
    pub name: String,
    pub partitions: Option<i32>,
    pub replication: Option<i16>,
    pub configs: Vec<(String, String)>,
}

/// `commit`.
#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub group: String,
    pub topic: String,
    pub to: OffsetSpec,
    pub partition: Option<i32>,
}

/// The syntax of `verb`, for usage hints.
pub fn syntax(verb: &str) -> &'static str {
    COMMANDS.iter().find(|(v, ..)| *v == verb).map_or("help", |(_, s, _)| s)
}

impl Command {
    /// Parse one line. `now` (milliseconds since the epoch) resolves
    /// relative times (`--from 15m`).
    pub fn parse(line: &str, now: i64) -> Result<Self> {
        let words = split::words(line)?;
        let Some((verb, rest)) = words.split_first() else {
            return Err(Error::parse("empty command (try help)"));
        };
        let verb = verb.to_ascii_lowercase();
        match verb.as_str() {
            "help" | "?" => Ok(Self::Help),
            "topics" => {
                Args::parse(rest, "topics", &[], &[])?.positionals(0)?;
                Ok(Self::Topics)
            },
            "describe" | "partitions" => {
                let args = Args::parse(rest, "describe", &[], &[])?;
                Ok(Self::Describe(args.positionals(1)?.remove(0)))
            },
            "brokers" | "cluster" => {
                Args::parse(rest, "brokers", &[], &[])?.positionals(0)?;
                Ok(Self::Brokers)
            },
            "groups" => {
                Args::parse(rest, "groups", &[], &[])?.positionals(0)?;
                Ok(Self::Groups)
            },
            "group" => {
                let args = Args::parse(rest, "group", &[], &[])?;
                Ok(Self::Group(args.positionals(1)?.remove(0)))
            },
            "config" | "configs" => {
                let args = Args::parse(rest, "config", &["--broker"], &[])?;
                match args.value("--broker") {
                    Some(id) => {
                        args.positionals(0)?;
                        Ok(Self::Config(ConfigTarget::Broker(args.number("--broker", id)?)))
                    },
                    None => Ok(Self::Config(ConfigTarget::Topic(args.positionals(1)?.remove(0)))),
                }
            },
            "consume" | "subscribe" | "sub" => {
                let args =
                    Args::parse(rest, "consume", &["--from", "--partition", "--limit", "--timeout"], &["--follow"])?;
                let topic = args.positionals(1)?.remove(0);
                let from =
                    args.value("--from").map(|s| OffsetSpec::parse(s, now)).transpose().map_err(|e| args.err(e))?;
                let limit = match args.value("--limit") {
                    Some(n) => Some(args.number::<usize>("--limit", n).and_then(|n| match n {
                        0 => Err(args.err("--limit must be at least 1")),
                        n => Ok(n),
                    })?),
                    None => None,
                };
                Ok(Self::Consume(Consume {
                    topic,
                    from,
                    partition: args.partition()?,
                    limit,
                    follow: args.switch("--follow"),
                    timeout: args.duration("--timeout")?,
                }))
            },
            "produce" | "publish" | "pub" => {
                let args = Args::parse(rest, "produce", &["--key", "--partition", "--header", "--timeout"], &[])?;
                let mut pos = args
                    .positionals(2)
                    .map_err(|_| args.err("expected a topic and ONE payload (quote it: produce t '{\"id\": 1}')"))?;
                let payload = pos.remove(1);
                Ok(Self::Produce(Produce {
                    topic: pos.remove(0),
                    payload,
                    key: args.value("--key").map(str::to_owned),
                    partition: args.partition()?,
                    headers: args.pairs("--header")?,
                    timeout: args.duration("--timeout")?,
                }))
            },
            "create" => {
                let args = Args::parse(rest, "create", &["--partitions", "--replication", "--config"], &[])?;
                let mut pos = args.positionals(2)?;
                if pos[0] != "topic" {
                    return Err(args.err(format!("can't create {:?}", pos[0])));
                }
                let partitions =
                    args.value("--partitions").map(|n| args.number::<i32>("--partitions", n)).transpose()?;
                let replication =
                    args.value("--replication").map(|n| args.number::<i16>("--replication", n)).transpose()?;
                if partitions == Some(0) || replication == Some(0) {
                    return Err(args.err("--partitions and --replication must be at least 1"));
                }
                Ok(Self::CreateTopic(CreateTopic {
                    name: pos.remove(1),
                    partitions,
                    replication,
                    configs: args.pairs("--config")?,
                }))
            },
            "delete" => {
                let args = Args::parse(rest, "delete", &[], &[])?;
                let mut pos = args.positionals(2)?;
                let name = pos.remove(1);
                match pos[0].as_str() {
                    "topic" => Ok(Self::DeleteTopic(name)),
                    "group" => Ok(Self::DeleteGroup(name)),
                    other => Err(args.err(format!("can't delete {other:?}"))),
                }
            },
            "commit" => {
                let args = Args::parse(rest, "commit", &["--to", "--partition"], &[])?;
                let mut pos = args.positionals(2)?;
                let to = args.value("--to").ok_or_else(|| args.err("--to is required"))?;
                let to = OffsetSpec::parse(to, now).map_err(|e| args.err(e))?;
                let topic = pos.remove(1);
                Ok(Self::Commit(Commit { group: pos.remove(0), topic, to, partition: args.partition()? }))
            },
            other => Err(Error::parse(format!("unknown command {other:?} (try help)"))),
        }
    }
}

/// A command's arguments split into positionals, `--flag value` options and
/// `--switch`es.
struct Args {
    verb: &'static str,
    positional: Vec<String>,
    values: Vec<(&'static str, String)>,
    switches: Vec<&'static str>,
}

/// Short spellings of options.
const SHORT: &[(&str, &str)] =
    &[("-n", "--limit"), ("-f", "--follow"), ("-p", "--partition"), ("-k", "--key"), ("-H", "--header")];

impl Args {
    fn parse(words: &[String], verb: &'static str, valued: &[&'static str], switches: &[&'static str]) -> Result<Self> {
        let mut args = Self { verb, positional: Vec::new(), values: Vec::new(), switches: Vec::new() };
        let mut words = words.iter();
        while let Some(word) = words.next() {
            if word == "--" {
                args.positional.extend(words.by_ref().cloned());
                break;
            }
            let short = SHORT.iter().find(|(s, _)| s == word).map(|(_, long)| *long);
            let (name, inline) = match short {
                Some(long) => (long, None),
                None if word.starts_with("--") => match word.split_once('=') {
                    Some((n, v)) => (n, Some(v)),
                    None => (word.as_str(), None),
                },
                None => {
                    args.positional.push(word.clone());
                    continue;
                },
            };
            if let Some(flag) = valued.iter().find(|f| **f == name) {
                let value = match inline {
                    Some(v) => v.to_owned(),
                    None => words.next().cloned().ok_or_else(|| args.err(format!("{flag} needs a value")))?,
                };
                args.values.push((flag, value));
            } else if let Some(flag) = switches.iter().find(|f| **f == name) {
                if inline.is_some() {
                    return Err(args.err(format!("{flag} takes no value")));
                }
                args.switches.push(flag);
            } else if short.is_some() || word.starts_with("--") {
                return Err(args.err(format!("unknown option {word}")));
            }
        }
        Ok(args)
    }

    /// [`Error::Parse`] with the command's usage.
    fn err(&self, msg: impl std::fmt::Display) -> Error {
        Error::parse(format!("{msg}\nusage: {}", syntax(self.verb)))
    }

    /// Exactly `n` positional arguments.
    fn positionals(&self, n: usize) -> Result<Vec<String>> {
        match self.positional.len() {
            len if len == n => Ok(self.positional.clone()),
            len if len < n => Err(self.err("missing argument")),
            _ => Err(self.err(format!("unexpected argument {:?}", self.positional[n]))),
        }
    }

    /// The last value of `flag`.
    fn value(&self, flag: &str) -> Option<&str> {
        self.values.iter().rev().find(|(f, _)| *f == flag).map(|(_, v)| v.as_str())
    }

    fn switch(&self, flag: &str) -> bool {
        self.switches.contains(&flag)
    }

    fn number<T: std::str::FromStr>(&self, flag: &str, value: &str) -> Result<T> {
        value.parse().map_err(|_| self.err(format!("{flag} {value:?}: not a valid number")))
    }

    fn partition(&self) -> Result<Option<i32>> {
        match self.value("--partition") {
            None => Ok(None),
            Some(p) => match self.number::<i32>("--partition", p)? {
                p if p >= 0 => Ok(Some(p)),
                _ => Err(self.err("--partition must be 0 or more")),
            },
        }
    }

    fn duration(&self, flag: &str) -> Result<Option<Duration>> {
        self.value(flag)
            .map(|d| {
                time::parse_duration(d, true)
                    .filter(|d| !d.is_zero())
                    .ok_or_else(|| self.err(format!("{flag} {d:?}: expected seconds or a duration (10s, 500ms, 2m)")))
            })
            .transpose()
    }

    /// Every `k=v` given to `flag`, in order.
    fn pairs(&self, flag: &str) -> Result<Vec<(String, String)>> {
        self.values
            .iter()
            .filter(|(f, _)| *f == flag)
            .map(|(_, kv)| match kv.split_once('=') {
                Some((k, v)) if !k.is_empty() => Ok((k.to_owned(), v.to_owned())),
                _ => Err(self.err(format!("{flag} {kv:?}: expected key=value"))),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_714_564_800_000;

    fn parse(line: &str) -> Result<Command> {
        Command::parse(line, NOW)
    }

    fn parse_err(line: &str) -> String {
        match parse(line) {
            Err(Error::Parse(m)) => m,
            other => panic!("{line}: expected a parse error, got {other:?}"),
        }
    }

    #[test]
    fn simple_commands() {
        assert_eq!(parse("help").unwrap(), Command::Help);
        assert_eq!(parse("topics").unwrap(), Command::Topics);
        assert_eq!(parse("TOPICS").unwrap(), Command::Topics);
        assert_eq!(parse("brokers").unwrap(), Command::Brokers);
        assert_eq!(parse("cluster").unwrap(), Command::Brokers);
        assert_eq!(parse("groups").unwrap(), Command::Groups);
        assert_eq!(parse("describe orders").unwrap(), Command::Describe("orders".into()));
        assert_eq!(parse("partitions orders").unwrap(), Command::Describe("orders".into()));
        assert_eq!(parse("group 'my group'").unwrap(), Command::Group("my group".into()));
        assert_eq!(parse("config orders").unwrap(), Command::Config(ConfigTarget::Topic("orders".into())));
        assert_eq!(parse("configs --broker 1").unwrap(), Command::Config(ConfigTarget::Broker(1)));
        assert_eq!(parse("delete topic t").unwrap(), Command::DeleteTopic("t".into()));
        assert_eq!(parse("delete group g").unwrap(), Command::DeleteGroup("g".into()));
    }

    #[test]
    fn consume() {
        let base =
            Consume { topic: "t".into(), from: None, partition: None, limit: None, follow: false, timeout: None };
        assert_eq!(parse("consume t").unwrap(), Command::Consume(base.clone()));
        assert_eq!(
            parse("sub t --from -10 --partition 2 --limit 5 --follow --timeout 30s").unwrap(),
            Command::Consume(Consume {
                from: Some(OffsetSpec::Last(10)),
                partition: Some(2),
                limit: Some(5),
                follow: true,
                timeout: Some(Duration::from_secs(30)),
                ..base.clone()
            })
        );
        assert_eq!(
            parse("subscribe t --from=beginning -n 3 -f -p 0").unwrap(),
            Command::Consume(Consume {
                from: Some(OffsetSpec::Beginning),
                limit: Some(3),
                follow: true,
                partition: Some(0),
                ..base.clone()
            })
        );
        assert_eq!(
            parse("consume t --from 2024-05-01T12:00:00Z").unwrap(),
            Command::Consume(Consume { from: Some(OffsetSpec::Time(NOW)), ..base.clone() })
        );
        assert_eq!(
            parse("consume t --from 17").unwrap(),
            Command::Consume(Consume { from: Some(OffsetSpec::Offset(17)), ..base })
        );
    }

    #[test]
    fn produce() {
        assert_eq!(
            parse(r#"produce t '{"id": 1}' --key k1 --partition 1 --header a=1 -H b= --timeout 5"#).unwrap(),
            Command::Produce(Produce {
                topic: "t".into(),
                payload: r#"{"id": 1}"#.into(),
                key: Some("k1".into()),
                partition: Some(1),
                headers: vec![("a".into(), "1".into()), ("b".into(), String::new())],
                timeout: Some(Duration::from_secs(5)),
            })
        );
        let Command::Produce(p) = parse("pub t -- --not-a-flag").unwrap() else { panic!() };
        assert_eq!(p.payload, "--not-a-flag");
        let Command::Produce(p) = parse("publish t -5").unwrap() else { panic!() };
        assert_eq!(p.payload, "-5");
    }

    #[test]
    fn create_and_commit() {
        assert_eq!(
            parse("create topic t --partitions 3 --replication 1 --config retention.ms=1000 --config cleanup.policy=compact")
                .unwrap(),
            Command::CreateTopic(CreateTopic {
                name: "t".into(),
                partitions: Some(3),
                replication: Some(1),
                configs: vec![("retention.ms".into(), "1000".into()), ("cleanup.policy".into(), "compact".into())],
            })
        );
        assert_eq!(
            parse("create topic t").unwrap(),
            Command::CreateTopic(CreateTopic {
                name: "t".into(),
                partitions: None,
                replication: None,
                configs: vec![]
            })
        );
        assert_eq!(
            parse("commit g t --to -5 --partition 0").unwrap(),
            Command::Commit(Commit {
                group: "g".into(),
                topic: "t".into(),
                to: OffsetSpec::Last(5),
                partition: Some(0)
            })
        );
    }

    #[test]
    fn errors_carry_usage() {
        assert!(parse_err("").contains("empty"));
        assert!(parse_err("frobnicate").contains("unknown command"));
        assert!(parse_err("describe").contains("usage: describe <topic>"));
        assert!(parse_err("describe a b").contains("unexpected argument \"b\""));
        assert!(parse_err("topics extra").contains("usage: topics"));
        assert!(parse_err("consume").contains("missing argument"));
        assert!(parse_err("consume t --limit").contains("--limit needs a value"));
        assert!(parse_err("consume t --limit 0").contains("at least 1"));
        assert!(parse_err("consume t --limit x").contains("not a valid number"));
        assert!(parse_err("consume t --from soon").contains("bad offset"));
        assert!(parse_err("consume t --partition -1").contains("0 or more"));
        assert!(parse_err("consume t --follow=yes").contains("takes no value"));
        assert!(parse_err("consume t --bogus").contains("unknown option --bogus"));
        assert!(parse_err("consume t --timeout never").contains("duration"));
        assert!(parse_err("produce t").contains("ONE payload"));
        assert!(parse_err("produce t a b").contains("ONE payload"));
        assert!(parse_err("produce t a --header nokv").contains("key=value"));
        assert!(parse_err("produce t a --header =v").contains("key=value"));
        assert!(parse_err("create table t").contains("can't create"));
        assert!(parse_err("create topic t --partitions 0").contains("at least 1"));
        assert!(parse_err("create topic t --replication 99999").contains("not a valid number"));
        assert!(parse_err("delete database d").contains("can't delete"));
        assert!(parse_err("delete topic").contains("missing argument"));
        assert!(parse_err("commit g t").contains("--to is required"));
        assert!(parse_err("config --broker x").contains("not a valid number"));
        assert!(parse_err("produce t \"unclosed").contains("unclosed"));
    }

    #[test]
    fn every_verb_has_syntax() {
        for (verb, syntax, _) in COMMANDS {
            assert!(syntax.starts_with(verb), "{verb}");
        }
    }
}
