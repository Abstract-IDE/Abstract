//! What the broker drivers (NATS, RabbitMQ, MQTT) share: their command
//! options (`--limit`, `--follow`, `--timeout`, `--header k=v`…) and the
//! loop that reads messages until a limit, a timeout or the user stops it.

pub mod args;
pub mod read;
