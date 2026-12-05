//! What the AMQP driver is and how it connects.

use crate::core::{ConnUrl, ConnectFuture, Driver, DriverInfo, Kind, StatementStyle};

use crate::drivers::amqp::{driver::AmqpDriver, options::SCHEMES};

/// The AMQP driver.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "RabbitMQ (AMQP 0-9-1)",
    schemes: SCHEMES,
    kind: Kind::Broker,
    filetype: "amqp",
    statements: StatementStyle::Line,
    example: "amqp://guest:guest@localhost:5672/%2f",
    help: HELP,
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move { Ok(Box::new(AmqpDriver::connect(url).await?) as Box<dyn Driver>) })
}

/// The command reference (a test checks it lists every usage line).
const HELP: &str = "RabbitMQ / AMQP 0-9-1 — one command per line. Payloads are the rest of the line (quote with \"…\" or '…').
Listings use the management HTTP API (?management=<url>, default http://<host>:15672, same user).

Messages
  publish <exchange|\"\"> <routing_key> [payload…] [--header k=v]… [--content-type <type>] [--persistent] [--priority N] [--expiration <ms>] [--message-id <id>] [--correlation-id <id>] [--reply-to <queue>]
                                  publish (also: pub, produce) with publisher confirms; \"\" is the default exchange
                                  (routing key = queue name); an unroutable message is reported
  consume <queue> [--limit N] [--timeout <dur>] [--follow] [--ack|--requeue]
                                  read (also: sub). Default: a PEEK — messages stay unacknowledged while read, then
                                  all go back to the queue (nack + requeue: this can reorder them and marks them
                                  redelivered). --ack removes what was shown. Without --follow: up to --limit
                                  (default 100, at most the row limit), returning when the queue is empty, or waiting
                                  up to --timeout for more; --follow reads new deliveries until stopped
  get <queue> [--ack]             one message (requeued unless --ack)

Topology (explicit, may be destructive)
  declare queue <name> [--durable] [--auto-delete] [--arg k=v]…
  declare exchange <name> direct|fanout|topic|headers|<type> [--durable] [--auto-delete] [--internal] [--arg k=v]…
  bind <queue> <exchange> [routing_key] [--arg k=v]…
  unbind <queue> <exchange> [routing_key] [--arg k=v]…
  purge <queue>
  delete queue|exchange <name> [--if-empty] [--if-unused]
                                  --arg values: integers and true/false are typed, the rest strings

Listings (management API)
  queues                          name, vhost, messages, ready, unacked, consumers, state, type
  exchanges
  bindings [queue] [--exchange <exchange>]
  connections
  overview                        the broker overview (JSON)";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::amqp::command::usage;

    #[test]
    fn help_lists_every_usage() {
        for u in [
            usage::PUBLISH,
            usage::CONSUME,
            usage::GET,
            usage::DECLARE_QUEUE,
            usage::DECLARE_EXCHANGE,
            usage::BIND,
            usage::UNBIND,
            usage::PURGE,
            usage::DELETE,
            usage::QUEUES,
            usage::EXCHANGES,
            usage::BINDINGS,
            usage::CONNECTIONS,
            usage::OVERVIEW,
        ] {
            assert!(HELP.contains(u), "help lacks {u:?}");
        }
    }

    #[test]
    fn info() {
        assert_eq!(DRIVER.kind, Kind::Broker);
        assert_eq!(DRIVER.filetype, "amqp");
        assert!(ConnUrl::parse(DRIVER.example).is_ok());
    }
}
