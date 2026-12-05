//! Durations (`30s`, `500ms`) and points in time (`2024-05-01T12:00:00Z`,
//! `@1714564800000`, `15m` ago) as commands and URLs write them.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, NaiveDate, NaiveDateTime};

/// Milliseconds since the Unix epoch, now.
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// A duration: a number with a unit (`ms`, `s`, `m`, `h`, `d`), or a bare
/// number of seconds when `bare_seconds`.
pub(crate) fn parse_duration(s: &str, bare_seconds: bool) -> Option<Duration> {
    let s = s.trim();
    let split = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok().filter(|n: &f64| n.is_finite() && *n >= 0.0)?;
    let secs = match unit {
        "" if bare_seconds => n,
        "ms" => n / 1000.0,
        "s" | "sec" => n,
        "m" | "min" => n * 60.0,
        "h" => n * 3600.0,
        "d" => n * 86_400.0,
        _ => return None,
    };
    Duration::try_from_secs_f64(secs).ok()
}

/// A point in time, in milliseconds since the epoch: `@<millis>`, an RFC 3339
/// time (`2024-05-01T12:00:00Z`, `…+02:00`), a date and time without offset
/// (UTC: `2024-05-01T12:00:00`, `2024-05-01 12:00`), a date (`2024-05-01`,
/// midnight UTC), or a duration ago (`15m`, `2h`, `1d`). `now` is the current
/// time in milliseconds.
pub(crate) fn parse_time(s: &str, now: i64) -> Option<i64> {
    if let Some(ms) = s.strip_prefix('@') {
        return ms.parse().ok().filter(|ms| *ms >= 0);
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.timestamp_millis());
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(t.and_utc().timestamp_millis());
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0).map(|t| t.and_utc().timestamp_millis());
    }
    let ago = parse_duration(s, false)?;
    Some(now - i64::try_from(ago.as_millis()).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("30", true), Some(Duration::from_secs(30)));
        assert_eq!(parse_duration("30", false), None);
        assert_eq!(parse_duration("500ms", false), Some(Duration::from_millis(500)));
        assert_eq!(parse_duration("1.5s", false), Some(Duration::from_millis(1500)));
        assert_eq!(parse_duration("2m", false), Some(Duration::from_secs(120)));
        assert_eq!(parse_duration("1d", false), Some(Duration::from_secs(86_400)));
        assert_eq!(parse_duration("x", true), None);
        assert_eq!(parse_duration("5y", true), None);
        assert_eq!(parse_duration("-1s", true), None);
    }

    #[test]
    fn times() {
        let now = 1_714_564_800_000; // 2024-05-01T12:00:00Z
        assert_eq!(parse_time("@123", now), Some(123));
        assert_eq!(parse_time("2024-05-01T12:00:00Z", now), Some(now));
        assert_eq!(parse_time("2024-05-01T14:00:00+02:00", now), Some(now));
        assert_eq!(parse_time("2024-05-01T12:00:00", now), Some(now));
        assert_eq!(parse_time("2024-05-01 12:00", now), Some(now));
        assert_eq!(parse_time("2024-05-01", now), Some(now - 12 * 3_600_000));
        assert_eq!(parse_time("15m", now), Some(now - 15 * 60_000));
        assert_eq!(parse_time("15", now), None);
        assert_eq!(parse_time("soon", now), None);
    }
}
