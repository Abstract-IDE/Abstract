//! What the NATS driver is and how it connects.

use crate::core::{ConnUrl, ConnectFuture, Driver, DriverInfo, Kind, StatementStyle};

use crate::drivers::nats::{driver::NatsDriver, options::SCHEMES};

/// The NATS driver.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "NATS",
    schemes: SCHEMES,
    kind: Kind::Broker,
    filetype: "nats",
    statements: StatementStyle::Line,
    example: "nats://user:pass@localhost:4222",
    help: HELP,
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move { Ok(Box::new(NatsDriver::connect(url).await?) as Box<dyn Driver>) })
}

const HELP: &str = const_format_help();

/// The help text (each usage line comes from [`usage`], so help and parse
/// errors agree).
const fn const_format_help() -> &'static str {
    // `concat!` only takes literals: the lines are repeated from `usage` and
    // a test checks they match.
    "NATS — one command per line. Payloads are the rest of the line (quote with \"…\" or '…' to keep spacing).
Reads stop at --limit (default 100, at most the row limit) or after --timeout without a message (default 5s);
--follow reads until stopped (or an explicit --limit / --timeout). Durations: 500ms, 5s, 2m, 1h.

Core NATS
  pub <subject> [payload…] [--header k=v]… [--reply <subject>] [--js]
                                  publish (also: publish, produce); --js waits for the JetStream ack
  sub <subject> [--queue <group>] [--limit N] [--timeout <dur>] [--follow]
                                  subscribe (also: subscribe); wildcards * and >
  req <subject> [payload…] [--header k=v]… [--timeout <dur>]
                                  request/reply (also: request); default timeout from ?timeout= (10s)
  server                          the server's INFO (also: info)

JetStream
  account                         JetStream account info (limits, usage)
  streams                         streams: subjects, messages, bytes, consumers, sequences
  stream <name>                   a stream's info (JSON)
  subjects <stream> [filter]      a stream's subjects and message counts
  consumers <stream>              a stream's consumers
  consume <stream> [--from first|last|new|last-per-subject|<seq>|-<n>|<time>|<dur>] [--subject <filter>] [--limit N] [--timeout <dur>] [--follow]
                                  read stored messages through an ephemeral ordered consumer (deleted afterwards);
                                  --from -50: the last 50; <time>: RFC 3339; <dur>: that long ago (10m)
  get <stream> <seq>|last [--subject <subject>]
                                  one stored message (with --subject: the next / last one on that subject)
  js pub <subject> [payload…] [--header k=v]…
                                  publish to JetStream (same as pub --js)

KV
  kv                              buckets (also: kv ls)
  kv get <bucket> <key> [--revision N]
  kv put <bucket> <key> <value…>
  kv del <bucket> <key>
  kv keys <bucket>
  kv history <bucket> <key>
  kv info <bucket>                the bucket's stream info (JSON)"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::nats::command::usage;

    #[test]
    fn help_lists_every_usage() {
        for u in [
            usage::PUBLISH,
            usage::JS_PUBLISH,
            usage::SUBSCRIBE,
            usage::REQUEST,
            usage::SERVER,
            usage::ACCOUNT,
            usage::STREAMS,
            usage::STREAM,
            usage::SUBJECTS,
            usage::CONSUMERS,
            usage::CONSUME,
            usage::GET,
            usage::KV,
            usage::KV_GET,
            usage::KV_PUT,
            usage::KV_DEL,
            usage::KV_KEYS,
            usage::KV_HISTORY,
            usage::KV_INFO,
        ] {
            assert!(HELP.contains(u), "help lacks {u:?}");
        }
    }

    #[test]
    fn info() {
        assert_eq!(DRIVER.kind, Kind::Broker);
        assert_eq!(DRIVER.filetype, "nats");
        assert!(DRIVER.schemes.contains(&"nats"));
        assert!(ConnUrl::parse(DRIVER.example).is_ok());
    }
}
