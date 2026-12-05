//! Reading messages into the sink: bounded reads and `--follow`.

use std::time::Duration;

use crate::core::{Message, Output, Result, Sink};
use futures::{FutureExt as _, Stream, StreamExt as _};

use super::args::{Args, usage_error};

/// How many messages a bounded read keeps when no `--limit` is given.
pub const DEFAULT_LIMIT: usize = 100;
/// How long a bounded read waits for a message when no `--timeout` is
/// given.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
/// The most messages emitted in one [`Output::Messages`] batch.
const BATCH: usize = 500;

/// When a read stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bound {
    /// After this many messages.
    pub limit: Option<usize>,
    /// After waiting this long without a message.
    pub idle: Option<Duration>,
    /// Whether `limit` was cut down to the result row limit.
    pub capped: bool,
}

/// The read options a command was given (`--limit`, `--timeout`,
/// `--follow`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadOpts {
    pub limit: Option<usize>,
    pub timeout: Option<Duration>,
    pub follow: bool,
}

impl ReadOpts {
    /// The read options in `args` (which must allow `follow`, `limit` and
    /// `timeout`).
    pub fn from_args(args: &Args, usage: &str) -> Result<Self> {
        let limit = args.parsed::<usize>("limit", usage)?;
        if limit == Some(0) {
            return Err(usage_error("--limit must be at least 1", usage));
        }
        Ok(Self { limit, timeout: args.duration("timeout", usage)?, follow: args.flag("follow") })
    }

    /// When a read with these options stops: with `--follow`, only at an
    /// explicit `--limit` or `--timeout`; otherwise at `--limit` (default
    /// [`DEFAULT_LIMIT`], at most `max_rows`) or after `--timeout` (default
    /// [`DEFAULT_TIMEOUT`]) without a message.
    pub fn bound(&self, max_rows: usize) -> Bound {
        if self.follow {
            return Bound { limit: self.limit, idle: self.timeout, capped: false };
        }
        let wanted = self.limit.unwrap_or(DEFAULT_LIMIT);
        let limit = wanted.min(max_rows.max(1));
        Bound { limit: Some(limit), idle: Some(self.timeout.unwrap_or(DEFAULT_TIMEOUT)), capped: limit < wanted }
    }
}

/// How a read ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The limit was reached.
    Limit,
    /// Nothing arrived in time.
    Idle,
    /// The source ended.
    Closed,
    /// The sink stopped listening.
    Cancelled,
}

/// Read `messages` into `sink` until `bound` says stop, the source ends or
/// the sink stops listening; each batch is what had arrived when the
/// previous one was sent. Returns how many were read and why it stopped.
pub async fn pump<S>(messages: S, bound: Bound, sink: &Sink) -> Result<(usize, End)>
where
    S: Stream<Item = Result<Message>>,
{
    let mut messages = std::pin::pin!(messages);
    let mut count = 0usize;
    let room = |count: usize| bound.limit.map_or(usize::MAX, |l| l.saturating_sub(count));
    loop {
        if room(count) == 0 {
            return Ok((count, End::Limit));
        }
        let first = match bound.idle {
            Some(idle) => match tokio::time::timeout(idle, messages.next()).await {
                Ok(next) => next,
                Err(_) => return Ok((count, End::Idle)),
            },
            None => messages.next().await,
        };
        let Some(first) = first else { return Ok((count, End::Closed)) };
        let mut batch = vec![first?];
        let mut closed = false;
        while batch.len() < BATCH.min(room(count)) {
            match messages.next().now_or_never() {
                Some(Some(next)) => batch.push(next?),
                Some(None) => {
                    closed = true;
                    break;
                },
                None => break,
            }
        }
        count += batch.len();
        if !sink.emit(Output::Messages(batch)) {
            return Ok((count, End::Cancelled));
        }
        if closed {
            return Ok((count, End::Closed));
        }
    }
}

/// After a bounded read: a status when nothing came, a notice when the row
/// limit cut it short.
pub fn report(sink: &Sink, bound: Bound, count: usize, end: End) {
    match end {
        End::Cancelled => {},
        _ if count == 0 => {
            let why = match (end, bound.idle) {
                (End::Idle, Some(idle)) => format!("no messages (waited {})", show_duration(idle)),
                _ => "no messages".to_owned(),
            };
            sink.emit(Output::status(why));
        },
        End::Limit if bound.capped => {
            sink.emit(Output::notice(format!("stopped at the row limit ({count} messages)")));
        },
        _ => {},
    }
}

/// `5s`, `500ms`, `1.5s`.
pub fn show_duration(d: Duration) -> String {
    if d.subsec_millis() == 0 && d.as_secs() > 0 {
        format!("{}s", d.as_secs())
    } else if d.as_secs() == 0 {
        format!("{}ms", d.as_millis())
    } else {
        format!("{:.1}s", d.as_secs_f64())
    }
}

#[cfg(test)]
mod tests {
    use futures::stream;

    use super::*;

    fn msgs(n: usize) -> Vec<Result<Message>> {
        (0..n).map(|i| Ok(Message::new("s", i.to_string().into_bytes()))).collect()
    }

    #[test]
    fn bounds() {
        let b = ReadOpts::default().bound(1000);
        assert_eq!(b, Bound { limit: Some(DEFAULT_LIMIT), idle: Some(DEFAULT_TIMEOUT), capped: false });
        let b = ReadOpts { limit: Some(5000), ..Default::default() }.bound(1000);
        assert_eq!(b.limit, Some(1000));
        assert!(b.capped);
        let b = ReadOpts { follow: true, ..Default::default() }.bound(10);
        assert_eq!(b, Bound { limit: None, idle: None, capped: false });
        let b = ReadOpts { follow: true, limit: Some(3), timeout: Some(Duration::from_secs(1)) }.bound(1);
        assert_eq!(b.limit, Some(3));
    }

    #[tokio::test]
    async fn pump_stops_at_limit_and_close() {
        let (sink, kept) = Sink::collect();
        let bound = Bound { limit: Some(3), idle: None, capped: false };
        let (n, end) = pump(stream::iter(msgs(10)), bound, &sink).await.unwrap();
        assert_eq!((n, end), (3, End::Limit));
        assert!(matches!(&kept.lock().unwrap()[0], Output::Messages(m) if m.len() == 3));

        let bound = Bound { limit: None, idle: None, capped: false };
        let (n, end) = pump(stream::iter(msgs(2)), bound, &sink).await.unwrap();
        assert_eq!((n, end), (2, End::Closed));
    }

    #[tokio::test]
    async fn pump_idles_and_cancels() {
        let (sink, _) = Sink::collect();
        let bound = Bound { limit: None, idle: Some(Duration::from_millis(20)), capped: false };
        let (n, end) = pump(stream::pending::<Result<Message>>(), bound, &sink).await.unwrap();
        assert_eq!((n, end), (0, End::Idle));

        let refuse = Sink::new(|_| false);
        let bound = Bound { limit: None, idle: None, capped: false };
        let (n, end) = pump(stream::iter(msgs(1)).chain(stream::pending()), bound, &refuse).await.unwrap();
        assert_eq!((n, end), (1, End::Cancelled));
    }

    #[test]
    fn durations_shown() {
        assert_eq!(show_duration(Duration::from_secs(5)), "5s");
        assert_eq!(show_duration(Duration::from_millis(500)), "500ms");
        assert_eq!(show_duration(Duration::from_millis(1500)), "1.5s");
    }
}
