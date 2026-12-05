//! What the MQTT driver is and how it connects.

use crate::core::{ConnUrl, ConnectFuture, Driver, DriverInfo, Kind, StatementStyle};

use crate::drivers::mqtt::{driver::MqttDriver, options::SCHEMES};

/// The MQTT driver.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "MQTT",
    schemes: SCHEMES,
    kind: Kind::Broker,
    filetype: "mqtt",
    statements: StatementStyle::Line,
    example: "mqtt://user:pass@localhost:1883?client_id=conduit",
    help: HELP,
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move { Ok(Box::new(MqttDriver::connect(url).await?) as Box<dyn Driver>) })
}

/// The command reference (a test checks it lists every usage line).
const HELP: &str = "MQTT (3.1.1, or 5 with ?protocol=5) — one command per line, each on its own short connection.
Payloads are the rest of the line (quote with \"…\" or '…' to keep spacing). Durations: 500ms, 5s, 2m.
Reads stop at --limit (default 100, at most the row limit) or after --timeout without a message (default 5s);
--follow reads until stopped (or an explicit --limit / --timeout).

  pub <topic> [payload…] [--qos 0|1|2] [--retain] [--header k=v]… [--content-type <type>]
                                  publish (also: publish, produce); waits for the broker's ack at QoS 1/2;
                                  --header (user properties) and --content-type need MQTT 5;
                                  an empty retained publish clears the topic's retained message
  sub <filter>… [--qos 0|1|2] [--limit N] [--timeout <dur>] [--follow]
                                  subscribe (also: subscribe, consume); wildcards + and #
  retained <filter>… [--limit N] [--timeout <dur>]
                                  only the retained messages (stops 1s after the last one by default)
  topics [filter] [--timeout <dur>]
                                  the topics seen on filter (default #) within 2s: count, retained, last payload
  sys [--timeout <dur>]           the broker's $SYS topics seen within 2s (# doesn't match them)";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::mqtt::command::usage;

    #[test]
    fn help_lists_every_usage() {
        for u in [usage::PUBLISH, usage::SUBSCRIBE, usage::RETAINED, usage::TOPICS, usage::SYS] {
            assert!(HELP.contains(u), "help lacks {u:?}");
        }
    }

    #[test]
    fn info() {
        assert_eq!(DRIVER.kind, Kind::Broker);
        assert_eq!(DRIVER.filetype, "mqtt");
        assert!(ConnUrl::parse(DRIVER.example).is_ok());
    }
}
