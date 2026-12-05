//! The MQTT driver: each command runs on its own short-lived connection.

use std::{collections::BTreeMap, time::Duration};

use crate::core::{Completion, ConnUrl, Driver, Exec, Node, Output, Result, Table, Value, async_trait};
use futures::StreamExt as _;
use tokio::sync::{Mutex, MutexGuard};

use crate::drivers::mqtt::{
    command::{self, Command},
    options::Settings,
    read::{self, ReadOpts},
    session::{Incoming, Session},
    tree,
};

/// A broker to connect to. MQTT client ids must be unique, so each command
/// opens its own connection (a fresh `conduit-<random>` id), and the event
/// loop runs only while the command does. With a fixed `?client_id=`,
/// commands take turns (the broker would drop a second connection with the
/// same id).
pub struct MqttDriver {
    pub(crate) settings: Settings,
    turns: Option<Mutex<()>>,
}

impl MqttDriver {
    /// Check that the broker takes the URL's settings (connect, then
    /// disconnect).
    pub async fn connect(url: ConnUrl) -> Result<Self> {
        let settings = Settings::from_url(&url)?;
        Session::open(&settings).await?.close().await;
        let turns = settings.client_id.is_some().then(|| Mutex::new(()));
        Ok(Self { settings, turns })
    }

    /// Wait for this command's turn when the client id is fixed.
    pub(crate) async fn turn(&self) -> Option<MutexGuard<'_, ()>> {
        match &self.turns {
            Some(m) => Some(m.lock().await),
            None => None,
        }
    }

    async fn run(&self, cmd: Command, exec: &Exec) -> Result<()> {
        let _turn = self.turn().await;
        let sink = &exec.sink;
        match cmd {
            Command::Publish(msg) => {
                let (topic, size, qos, retain) = (msg.topic.clone(), msg.payload.len(), msg.qos, msg.retain);
                let mut s = Session::open(&self.settings).await?;
                s.publish(msg).await?;
                s.close().await;
                let retained = if retain { ", retained" } else { "" };
                sink.emit(Output::status(format!("published {size} bytes to {topic} (QoS {qos}{retained})")));
            },
            Command::Subscribe { filters, qos, read } => self.read(&filters, qos, read, false, exec).await?,
            Command::Retained { filters, read } => self.read(&filters, 0, read, true, exec).await?,
            Command::Topics { filter, window } => {
                let seen = self.listen(&filter, window, usize::MAX).await?;
                sink.emit(topics_table(&seen, exec.max_rows));
            },
            Command::Sys { window } => {
                let seen = self.listen("$SYS/#", window, usize::MAX).await?;
                let mut last: BTreeMap<&str, &Value> = BTreeMap::new();
                for i in &seen {
                    last.insert(&i.message.source, &i.message.payload);
                }
                let mut t = Table::new(["topic", "value"]).titled("$SYS");
                t.truncated = last.len() > exec.max_rows;
                for (topic, value) in last.into_iter().take(exec.max_rows) {
                    t.push(vec![Value::text(topic), value.clone()]);
                }
                if t.rows.is_empty() {
                    sink.emit(Output::status(format!(
                        "no $SYS messages within {} (the broker may not publish them, or not to this user)",
                        read::show_duration(window)
                    )));
                } else {
                    sink.emit(t);
                }
            },
        }
        Ok(())
    }

    /// Subscribe and read into the sink (only retained messages with
    /// `retained_only`).
    async fn read(&self, filters: &[String], qos: u8, opts: ReadOpts, retained_only: bool, exec: &Exec) -> Result<()> {
        let mut s = Session::open(&self.settings).await?;
        s.subscribe(filters, qos).await?;
        let bound = opts.bound(exec.max_rows);
        let incoming = futures::stream::unfold(&mut s, |s| async move {
            let next = s.next().await;
            Some((next, s))
        });
        let messages = incoming.filter_map(|r| async move {
            match r {
                Ok(i) if retained_only && !i.retain => None,
                Ok(i) => Some(Ok(i.message)),
                Err(e) => Some(Err(e)),
            }
        });
        let result = read::pump(messages, bound, &exec.sink).await;
        s.close().await;
        let (count, end) = result?;
        read::report(&exec.sink, bound, count, end);
        Ok(())
    }

    /// The messages on `filter` during `window` (at most `cap`).
    pub(crate) async fn listen(&self, filter: &str, window: Duration, cap: usize) -> Result<Vec<Incoming>> {
        let mut s = Session::open(&self.settings).await?;
        s.subscribe(&[filter.to_owned()], 0).await?;
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + window;
        let mut failed = None;
        while seen.len() < cap {
            match tokio::time::timeout_at(deadline, s.next()).await {
                Err(_) => break,
                Ok(Ok(i)) => seen.push(i),
                Ok(Err(e)) => {
                    failed = Some(e);
                    break;
                },
            }
        }
        s.close().await;
        match failed {
            Some(e) => Err(e),
            None => Ok(seen),
        }
    }
}

#[async_trait]
impl Driver for MqttDriver {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let cmd = command::parse(statement)?;
        self.run(cmd, exec).await
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        tree::children(self, path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        tree::completions(self).await
    }
}

/// The `topics` table: each topic seen, how many messages, whether one was
/// retained, and the last payload; sorted by topic.
pub(crate) fn topics_table(seen: &[Incoming], max_rows: usize) -> Table {
    let mut by_topic: BTreeMap<&str, (u64, bool, &Value)> = BTreeMap::new();
    for i in seen {
        let e = by_topic.entry(&i.message.source).or_insert((0, false, &i.message.payload));
        e.0 += 1;
        e.1 |= i.retain;
        e.2 = &i.message.payload;
    }
    let mut t = Table::new(["topic", "messages", "retained", "last_payload"]).titled("topics");
    t.truncated = by_topic.len() > max_rows;
    for (topic, (n, retained, last)) in by_topic.into_iter().take(max_rows) {
        t.push(vec![Value::text(topic), Value::UInt(n), Value::Bool(retained), last.clone()]);
    }
    t
}

#[cfg(test)]
mod tests {
    use crate::core::Message;

    use super::*;

    fn inc(topic: &str, payload: &str, retain: bool) -> Incoming {
        Incoming { message: Message::new(topic, payload.as_bytes().to_vec()), retain }
    }

    #[test]
    fn topics() {
        let seen = [inc("b", "1", true), inc("a", "x", false), inc("b", "2", false)];
        let t = topics_table(&seen, 10);
        assert_eq!(
            t.rows,
            vec![
                vec![Value::text("a"), Value::UInt(1), Value::Bool(false), Value::text("x")],
                vec![Value::text("b"), Value::UInt(2), Value::Bool(true), Value::text("2")],
            ]
        );
        assert!(topics_table(&seen, 1).truncated);
    }
}
