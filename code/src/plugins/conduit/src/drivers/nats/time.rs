//! RFC 3339 timestamps, as JetStream writes them and as `--from` takes them.

/// Nanoseconds since the Unix epoch of an RFC 3339 timestamp
/// (`2024-05-01T12:00:00.5Z`, `2024-05-01T14:00:00+02:00`; a space may
/// replace the `T`; no offset, or a bare date, means UTC).
pub fn parse_rfc3339(text: &str) -> Option<i128> {
    let text = text.trim();
    let date = text.get(..10)?;
    let rest = &text[10..];
    let mut parts = date.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let (y, m, d) = (y.parse::<i64>().ok()?, m.parse::<u32>().ok()?, d.parse::<u32>().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let days = days_from_civil(y, m, d);
    if rest.is_empty() {
        return Some(i128::from(days) * 86_400 * 1_000_000_000);
    }
    let rest = rest.strip_prefix(['T', 't', ' '])?;
    let clock = rest.get(..8)?;
    let (h, mi, s) = (clock.get(..2)?, clock.get(3..5)?, clock.get(6..8)?);
    if clock.as_bytes()[2] != b':' || clock.as_bytes()[5] != b':' {
        return None;
    }
    let (h, mi, s) = (h.parse::<i64>().ok()?, mi.parse::<i64>().ok()?, s.parse::<i64>().ok()?);
    if h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let mut rest = &rest[8..];
    let mut nanos: i128 = 0;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.find(|c: char| !c.is_ascii_digit()).unwrap_or(frac.len());
        if digits == 0 {
            return None;
        }
        let mut padded = frac[..digits.min(9)].to_owned();
        while padded.len() < 9 {
            padded.push('0');
        }
        nanos = padded.parse().ok()?;
        rest = &frac[digits..];
    }
    let offset_secs: i64 = match rest {
        "" | "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let (oh, om) = rest[1..].split_once(':')?;
            if oh.len() != 2 || om.len() != 2 {
                return None;
            }
            sign * (oh.parse::<i64>().ok()? * 3600 + om.parse::<i64>().ok()? * 60)
        },
    };
    let secs = days * 86_400 + h * 3600 + mi * 60 + s - offset_secs;
    Some(i128::from(secs) * 1_000_000_000 + nanos)
}

/// Milliseconds since the Unix epoch of an RFC 3339 timestamp.
pub fn rfc3339_millis(text: &str) -> Option<i64> {
    parse_rfc3339(text).and_then(|n| i64::try_from(n / 1_000_000).ok())
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_millis("2024-05-01T12:00:00.5Z"), Some(1_714_564_800_500));
        assert_eq!(rfc3339_millis("2024-05-01T14:00:00+02:00"), Some(1_714_564_800_000));
        assert_eq!(rfc3339_millis("2024-05-01 12:00:00Z"), Some(1_714_564_800_000));
        assert_eq!(rfc3339_millis("2024-05-01"), Some(1_714_521_600_000));
        assert_eq!(rfc3339_millis("2024-05-01T12:00:00"), Some(1_714_564_800_000));
        assert_eq!(parse_rfc3339("2024-05-01T12:00:00.123456789123Z").map(|n| n % 1_000_000_000), Some(123_456_789));
        assert_eq!(rfc3339_millis("1969-12-31T23:59:59Z"), Some(-1000));
        assert_eq!(parse_rfc3339("0001-01-01T00:00:00Z").map(|n| n < 0), Some(true));
    }

    #[test]
    fn bad_timestamps() {
        for bad in
            ["", "2024", "2024-13-01", "2024-05-01T", "2024-05-01T12:00Z", "2024-05-01T12:00:00+2", "5m", "2024-05-01X"]
        {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }
}
