//! What the plugin needs to know about this driver ([`DRIVER`]) and its
//! command reference ([`HELP`]).

use crate::core::{ConnUrl, ConnectFuture, Driver, DriverInfo, Kind, StatementStyle};

use crate::drivers::kafka::{config::Config, driver::Kafka};

/// Apache Kafka and Redpanda.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "Kafka",
    schemes: &["kafka", "kafkas", "kafka+ssl", "kafka+tls", "redpanda", "redpanda+ssl", "redpanda+tls"],
    kind: Kind::Broker,
    filetype: "kafka",
    statements: StatementStyle::Line,
    example: "kafka://localhost:9092",
    help: HELP,
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move {
        let cfg = Config::from_url(&url)?;
        Ok(Box::new(Kafka::connect(&cfg).await?) as Box<dyn Driver>)
    })
}

/// The command reference shown by `:DB help` and the `help` command.
pub const HELP: &str = "\
Kafka commands (one per line; quote words with spaces: '...' or \"...\")

topics
    List topics: partitions, replication factor, internal.
describe <topic>
    Partitions of a topic: leader, replicas, ISR, offline replicas, low and high
    watermarks, message count. Alias: partitions <topic>.
consume <topic> [--from beginning|end|<offset>|-N|<time>] [--partition P] [--limit N] [--follow] [--timeout D]
    Read messages. Aliases: subscribe, sub.
    --from      beginning (earliest), end (latest: only new messages), an offset
                (in every partition read), -N (the newest N messages across the
                partitions), or a time: 2024-05-01T12:00:00Z, 2024-05-01 12:00
                (UTC), 2024-05-01, @<epoch millis>, 15m / 2h / 1d (ago).
                Default: -N with N = the limit; with --follow, end.
    --partition read only this partition.
    --limit     stop after N messages (default 50, at most the result row limit;
                unlimited with --follow unless given).
    --follow    keep reading new messages until the run is stopped.
    --timeout   stop after this long (30, 10s, 500ms, 2m).
produce <topic> <payload> [--key K] [--partition P] [--header k=v]... [--timeout D]
    Write one message (quote the payload: produce t '{\"id\": 1}'). Without
    --partition, a keyed message goes where Kafka's default partitioner puts the
    key; an unkeyed one round-robin. Waits for all in-sync replicas.
    Aliases: publish, pub.
brokers
    Brokers: id, host, port, rack, controller. Alias: cluster.
groups
    Consumer groups: state, protocol, assignor, member count.
group <id>
    A consumer group: per partition the committed offset, end offset, lag and
    the member assigned to it.
config <topic> | config --broker <id>
    Every setting of a topic (or broker): value, source, read-only, sensitive.
create topic <name> [--partitions N] [--replication R] [--config k=v]...
    Create a topic (the broker's defaults for what is not given).
delete topic <name> | delete group <id>
    Delete a topic, or a consumer group with no active members.
commit <group> <topic> --to beginning|end|<offset>|-N|<time> [--partition P]
    Set a consumer group's committed offsets (-N: N before the end of each
    partition). The group must have no active members.
help
    This list.

Options also take --flag=value; short forms: -n (--limit), -f (--follow),
-p (--partition), -k (--key), -H (--header). `--` ends the options.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::kafka::command::COMMANDS;

    #[test]
    fn help_lists_every_command() {
        for (_, syntax, _) in COMMANDS {
            assert!(HELP.lines().any(|l| l == *syntax), "missing from HELP: {syntax}");
        }
    }

    #[test]
    fn describes_itself() {
        assert_eq!(DRIVER.kind, Kind::Broker);
        assert_eq!(DRIVER.filetype, "kafka");
        assert_eq!(DRIVER.statements, StatementStyle::Line);
        assert!(DRIVER.schemes.iter().all(|s| s.chars().all(|c| c.is_ascii_lowercase() || c == '+')));
        assert!(Config::from_url(&ConnUrl::parse(DRIVER.example).unwrap()).is_ok());
    }
}
