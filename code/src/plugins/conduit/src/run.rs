//! A run: statements sent to one connection, one after another, and what
//! each produced. The statements execute on the runtime ([`execute`]); the
//! main loop folds the [`Event`]s they send into the [`Run`] the results
//! window shows.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::core::{Error, Exec, Output, Sink};

use crate::connections::Connection;
use crate::pool;

/// What a running statement reports.
#[derive(Debug)]
pub enum Event {
    /// Connected (or the connection was open already).
    Connected,
    ConnectFailed(String),
    /// Statement `i` started.
    Started(usize),
    Output(usize, Output),
    /// Statement `i` finished after the duration, with its error if it failed.
    Finished(usize, Duration, Option<String>),
}

/// How the statements run.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_rows: usize,
    pub timeout: Option<Duration>,
    pub stop_on_error: bool,
}

/// Run `statements` against `url` in order, reporting to `tx`.
pub async fn execute(url: String, statements: Vec<String>, limits: Limits, tx: Sender<Event>) {
    let driver = match pool::get(&url).await {
        Ok(d) => d,
        Err(e) => {
            pool::evict(&url);
            let _ = tx.send(Event::ConnectFailed(e.to_string()));
            return;
        },
    };
    let _ = tx.send(Event::Connected);
    for (i, statement) in statements.iter().enumerate() {
        if tx.send(Event::Started(i)).is_err() {
            return;
        }
        let out = tx.clone();
        let exec = Exec { sink: Sink::new(move |o| out.send(Event::Output(i, o)).is_ok()), max_rows: limits.max_rows };
        let started = Instant::now();
        let res = match limits.timeout {
            Some(t) => tokio::time::timeout(t, driver.execute(statement, &exec))
                .await
                .unwrap_or_else(|_| Err(Error::other(format!("timed out after {}s", t.as_secs())))),
            None => driver.execute(statement, &exec).await,
        };
        let failed = res.as_ref().err().map(|e| e.to_string());
        if let Err(e) = &res
            && e.is_connection()
        {
            pool::evict(&url);
        }
        let stop = failed.is_some() && limits.stop_on_error;
        let _ = tx.send(Event::Finished(i, started.elapsed(), failed));
        if stop {
            return;
        }
    }
}

/// Where a statement is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockState {
    Waiting,
    Running,
    Done,
    Failed,
    /// Stopped by the user, or never ran (an earlier one failed).
    Stopped,
}

/// One statement and what it produced.
#[derive(Clone, Debug)]
pub struct Block {
    pub statement: String,
    pub outputs: Vec<Output>,
    pub state: BlockState,
    pub elapsed: Option<Duration>,
    pub error: Option<String>,
    started: Option<Instant>,
}

impl Block {
    /// Running for so long (or how long it ran).
    pub fn duration(&self) -> Option<Duration> {
        self.elapsed.or_else(|| self.started.map(|s| s.elapsed()))
    }

    /// Add `output`; a batch of messages joins the listing before it,
    /// keeping the newest `max_messages`.
    fn push(&mut self, output: Output, max_messages: usize) {
        if let Output::Messages(new) = output {
            if let Some(Output::Messages(list)) = self.outputs.last_mut() {
                list.extend(new);
                let extra = list.len().saturating_sub(max_messages);
                list.drain(..extra);
            } else {
                let extra = new.len().saturating_sub(max_messages);
                self.outputs.push(Output::Messages(new.into_iter().skip(extra).collect()));
            }
        } else {
            self.outputs.push(output);
        }
    }
}

/// Where the whole run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Connecting,
    Running,
    Done,
    Failed,
    Stopped,
}

/// Statements run against one connection.
#[derive(Clone, Debug)]
pub struct Run {
    pub conn: Connection,
    pub blocks: Vec<Block>,
    pub state: RunState,
    pub connect_error: Option<String>,
    /// Whether the statements came as one (`:DB!`), not split.
    pub whole: bool,
    /// When it started.
    pub at: chrono::DateTime<chrono::Local>,
}

impl Run {
    pub fn new(conn: Connection, statements: Vec<String>, whole: bool) -> Self {
        let blocks = statements
            .into_iter()
            .map(|statement| Block {
                statement,
                outputs: Vec::new(),
                state: BlockState::Waiting,
                elapsed: None,
                error: None,
                started: None,
            })
            .collect();
        Self { conn, blocks, state: RunState::Connecting, connect_error: None, whole, at: chrono::Local::now() }
    }

    pub fn statements(&self) -> Vec<String> {
        self.blocks.iter().map(|b| b.statement.clone()).collect()
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, RunState::Connecting | RunState::Running)
    }

    /// Fold `event` in.
    pub fn apply(&mut self, event: Event, max_messages: usize) {
        match event {
            Event::Connected => self.state = RunState::Running,
            Event::ConnectFailed(e) => {
                self.state = RunState::Failed;
                self.connect_error = Some(e);
                self.stop_waiting();
            },
            Event::Started(i) => {
                if let Some(b) = self.blocks.get_mut(i) {
                    b.state = BlockState::Running;
                    b.started = Some(Instant::now());
                }
            },
            Event::Output(i, o) => {
                if let Some(b) = self.blocks.get_mut(i) {
                    b.push(o, max_messages);
                }
            },
            Event::Finished(i, elapsed, error) => {
                if let Some(b) = self.blocks.get_mut(i) {
                    b.state = if error.is_some() { BlockState::Failed } else { BlockState::Done };
                    b.elapsed = Some(elapsed);
                    b.error = error;
                }
            },
        }
    }

    /// The runtime is done with it (all statements ran, one failed, or it
    /// was stopped). Returns whether it was still running.
    pub fn end(&mut self, stopped: bool) -> bool {
        if !self.is_running() {
            return false;
        }
        let failed = self.blocks.iter().any(|b| b.state == BlockState::Failed);
        for b in &mut self.blocks {
            if b.state == BlockState::Running {
                b.elapsed = b.duration();
                b.state = BlockState::Stopped;
            }
        }
        self.stop_waiting();
        self.state = if stopped {
            RunState::Stopped
        } else if failed {
            RunState::Failed
        } else {
            RunState::Done
        };
        true
    }

    fn stop_waiting(&mut self) {
        for b in &mut self.blocks {
            if b.state == BlockState::Waiting {
                b.state = BlockState::Stopped;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::core::Message;

    use super::*;
    use crate::connections::Origin;

    fn run(n: usize) -> Run {
        let conn = Connection::new("t", "sqlite::memory:", Origin::Url);
        Run::new(conn, (0..n).map(|i| format!("s{i}")).collect(), false)
    }

    #[test]
    fn messages_join_and_keep_the_newest() {
        let mut r = run(1);
        r.apply(Event::Connected, 3);
        r.apply(Event::Started(0), 3);
        let msgs = |ids: &[i64]| {
            Output::Messages(ids.iter().map(|&o| Message { offset: Some(o), ..Message::default() }).collect())
        };
        r.apply(Event::Output(0, msgs(&[1, 2])), 3);
        r.apply(Event::Output(0, msgs(&[3, 4])), 3);
        let Output::Messages(list) = &r.blocks[0].outputs[0] else { panic!() };
        assert_eq!(list.iter().map(|m| m.offset.unwrap()).collect::<Vec<_>>(), vec![2, 3, 4]);
        assert_eq!(r.blocks[0].outputs.len(), 1);
    }

    #[test]
    fn a_failure_stops_the_rest() {
        let mut r = run(3);
        r.apply(Event::Connected, 10);
        r.apply(Event::Started(0), 10);
        r.apply(Event::Finished(0, Duration::from_millis(1), Some("boom".into())), 10);
        r.end(false);
        assert_eq!(r.state, RunState::Failed);
        assert_eq!(r.blocks[1].state, BlockState::Stopped);
        assert_eq!(r.blocks[0].error.as_deref(), Some("boom"));
    }
}
