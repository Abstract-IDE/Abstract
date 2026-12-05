//! Where to start reading a partition (`consume --from`) or which offset to
//! commit (`commit --to`).

use crate::core::{Error, Result};

use crate::drivers::kafka::time;

/// A position in each partition, before it is resolved against the
/// partition's offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffsetSpec {
    /// The oldest message still kept (`beginning`, `earliest`).
    Beginning,
    /// After the newest message (`end`, `latest`): only new messages.
    End,
    /// This offset (clamped to what the partition holds).
    Offset(i64),
    /// The last N messages (`-N`): per partition when committing; across
    /// all partitions (the newest N by timestamp) when consuming.
    Last(i64),
    /// The first message at or after this time (milliseconds since the
    /// epoch).
    Time(i64),
}

/// What `--from` / `--to` take, for usage hints.
pub const SYNTAX: &str = "beginning|end|<offset>|-N|<time>";

impl OffsetSpec {
    /// Parse `s`: `beginning`/`earliest`, `end`/`latest`, an offset, `-N`,
    /// or a time ([`crate::drivers::kafka::time`]: `@millis`, RFC 3339, `YYYY-MM-DD`,
    /// `15m` ago). `now` is the current time in milliseconds.
    pub fn parse(s: &str, now: i64) -> Result<Self> {
        let bad = || Error::parse(format!("bad offset {s:?}: expected {SYNTAX}"));
        match s.to_ascii_lowercase().as_str() {
            "beginning" | "earliest" | "start" | "oldest" => return Ok(Self::Beginning),
            "end" | "latest" | "newest" => return Ok(Self::End),
            _ => {},
        }
        if let Some(n) = s.strip_prefix('-') {
            return match n.parse::<i64>() {
                Ok(n) if n > 0 => Ok(Self::Last(n)),
                _ => Err(bad()),
            };
        }
        if s.bytes().all(|b| b.is_ascii_digit()) {
            return s.parse().map(Self::Offset).map_err(|_| bad());
        }
        time::parse_time(s, now).map(Self::Time).ok_or_else(bad)
    }

    /// The offset in a partition holding `low..high` (`low` the oldest kept
    /// offset, `high` the next to be written). `Time` needs a lookup on the
    /// broker, so it gives `None`; `Last` counts back in this partition.
    pub fn resolve(self, low: i64, high: i64) -> Option<i64> {
        match self {
            Self::Beginning => Some(low),
            Self::End => Some(high),
            Self::Offset(o) => Some(o.clamp(low, high.max(low))),
            Self::Last(n) => Some(high.saturating_sub(n).max(low)),
            Self::Time(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_714_564_800_000;

    #[test]
    fn parses_every_form() {
        assert_eq!(OffsetSpec::parse("beginning", NOW).unwrap(), OffsetSpec::Beginning);
        assert_eq!(OffsetSpec::parse("EARLIEST", NOW).unwrap(), OffsetSpec::Beginning);
        assert_eq!(OffsetSpec::parse("end", NOW).unwrap(), OffsetSpec::End);
        assert_eq!(OffsetSpec::parse("latest", NOW).unwrap(), OffsetSpec::End);
        assert_eq!(OffsetSpec::parse("42", NOW).unwrap(), OffsetSpec::Offset(42));
        assert_eq!(OffsetSpec::parse("0", NOW).unwrap(), OffsetSpec::Offset(0));
        assert_eq!(OffsetSpec::parse("-50", NOW).unwrap(), OffsetSpec::Last(50));
        assert_eq!(OffsetSpec::parse("@1000", NOW).unwrap(), OffsetSpec::Time(1000));
        assert_eq!(OffsetSpec::parse("2024-05-01T12:00:00Z", NOW).unwrap(), OffsetSpec::Time(NOW));
        assert_eq!(OffsetSpec::parse("2024-05-01", NOW).unwrap(), OffsetSpec::Time(NOW - 43_200_000));
        assert_eq!(OffsetSpec::parse("1h", NOW).unwrap(), OffsetSpec::Time(NOW - 3_600_000));
    }

    #[test]
    fn rejects_garbage() {
        for bad in ["-0", "-", "-x", "x", "1.5", "99999999999999999999", "@-1", ""] {
            assert!(matches!(OffsetSpec::parse(bad, NOW), Err(Error::Parse(_))), "{bad}");
        }
    }

    #[test]
    fn resolves_against_watermarks() {
        assert_eq!(OffsetSpec::Beginning.resolve(10, 20), Some(10));
        assert_eq!(OffsetSpec::End.resolve(10, 20), Some(20));
        assert_eq!(OffsetSpec::Offset(5).resolve(10, 20), Some(10));
        assert_eq!(OffsetSpec::Offset(15).resolve(10, 20), Some(15));
        assert_eq!(OffsetSpec::Offset(25).resolve(10, 20), Some(20));
        assert_eq!(OffsetSpec::Last(3).resolve(10, 20), Some(17));
        assert_eq!(OffsetSpec::Last(30).resolve(10, 20), Some(10));
        assert_eq!(OffsetSpec::Time(0).resolve(10, 20), None);
    }
}
