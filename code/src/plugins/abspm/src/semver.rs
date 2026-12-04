//! Release tags and the ranges that pick among them.
//!
//! A release is a tag `v1.2.3` or `1.2.3` (pre-releases like `v2.0.0-rc1`
//! are never picked). Ranges follow what plugin authors document:
//!
//! | range           | means                 |
//! | --------------- | --------------------- |
//! | `*`             | any release           |
//! | `1`, `1.*`      | `>=1.0.0 <2.0.0`      |
//! | `1.2`, `v1.2.*` | `>=1.2.0 <1.3.0`      |
//! | `1.2.3`         | exactly 1.2.3         |
//! | `^1.2`          | `>=1.2.0 <2.0.0`      |
//! | `^0.2.3`        | `>=0.2.3 <0.3.0`      |
//! | `~1.2`          | `>=1.2.0 <1.3.0`      |
//! | `>=1.2 <2`      | both                  |

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

/// A version number part: digits only (Rust's `parse` would take `+1`).
fn num(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

impl SemVer {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self { major, minor, patch }
    }

    /// A release tag: `v1.2.3` / `1.2.3` (also `v1.2`), no pre-release.
    pub fn parse_tag(tag: &str) -> Option<Self> {
        let s = tag.strip_prefix('v').unwrap_or(tag);
        let mut parts = s.split('.');
        let major = num(parts.next()?)?;
        let minor = num(parts.next()?)?;
        let patch = match parts.next() {
            Some(p) => num(p)?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self { major, minor, patch })
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// A half-open interval of versions: `lo <= v < hi`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    lo: SemVer,
    hi: Option<SemVer>,
}

/// A partly written version: `1`, `1.2`, `1.2.3` (`*`/`x` parts end it).
#[derive(Clone, Copy, Debug)]
struct Partial {
    major: u64,
    minor: Option<u64>,
    patch: Option<u64>,
}

impl Partial {
    fn parse(s: &str) -> Option<Self> {
        let s = s.strip_prefix('v').unwrap_or(s);
        let mut nums = [None; 3];
        for (i, part) in s.split('.').enumerate() {
            if i > 2 {
                return None;
            }
            if part == "*" || part.eq_ignore_ascii_case("x") {
                break;
            }
            nums[i] = Some(num(part)?);
        }
        Some(Self { major: nums[0]?, minor: nums[1], patch: nums[1].and(nums[2]) })
    }

    fn floor(self) -> SemVer {
        SemVer::new(self.major, self.minor.unwrap_or(0), self.patch.unwrap_or(0))
    }

    /// The first version past what is written: `1` → 2.0.0, `1.2` → 1.3.0
    /// (none past `u64::MAX`).
    fn ceil(self) -> Option<SemVer> {
        Some(match (self.minor, self.patch) {
            (None, _) => SemVer::new(self.major.checked_add(1)?, 0, 0),
            (Some(m), None) => SemVer::new(self.major, m.checked_add(1)?, 0),
            (Some(m), Some(p)) => SemVer::new(self.major, m, p.checked_add(1)?),
        })
    }
}

impl Range {
    pub const ANY: Range = Range { lo: SemVer::new(0, 0, 0), hi: None };

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.is_empty() || s == "*" || s.eq_ignore_ascii_case("x") || s == "latest" {
            return Some(Self::ANY);
        }
        // `>= 1.2` is `>=1.2`: an operator alone joins the next word.
        let mut parts: Vec<String> = Vec::new();
        let mut pending = String::new();
        for word in s.split_whitespace() {
            if ["^", "~", ">=", "<=", ">", "<", "="].contains(&word) {
                pending.push_str(word);
            } else {
                parts.push(format!("{pending}{word}"));
                pending.clear();
            }
        }
        if !pending.is_empty() {
            return None;
        }
        let mut range = Self::ANY;
        for part in &parts {
            range = range.intersect(Self::parse_one(part)?);
        }
        Some(range)
    }

    fn parse_one(s: &str) -> Option<Self> {
        let (op, rest) = ["^", "~", ">=", "<=", ">", "<", "="]
            .iter()
            .find_map(|op| s.strip_prefix(op).map(|r| (*op, r)))
            .unwrap_or(("", s));
        let p = Partial::parse(rest)?;
        Some(match op {
            "^" => {
                // Up to the next change of the leftmost non-zero part.
                let hi = if p.major > 0 || p.minor.is_none() {
                    SemVer::new(p.major.checked_add(1)?, 0, 0)
                } else if p.minor.unwrap_or(0) > 0 || p.patch.is_none() {
                    SemVer::new(0, p.minor.unwrap_or(0).checked_add(1)?, 0)
                } else {
                    SemVer::new(0, 0, p.patch.unwrap_or(0).checked_add(1)?)
                };
                Range { lo: p.floor(), hi: Some(hi) }
            },
            "~" => {
                let hi = match p.minor {
                    Some(m) => SemVer::new(p.major, m.checked_add(1)?, 0),
                    None => SemVer::new(p.major.checked_add(1)?, 0, 0),
                };
                Range { lo: p.floor(), hi: Some(hi) }
            },
            ">=" => Range { lo: p.floor(), hi: None },
            ">" => Range { lo: p.ceil()?, hi: None },
            "<" => Range { lo: SemVer::new(0, 0, 0), hi: Some(p.floor()) },
            "<=" => Range { lo: SemVer::new(0, 0, 0), hi: Some(p.ceil()?) },
            // `1.2`, `1.*`, `=1.2.3`: everything the written parts allow.
            _ => Range { lo: p.floor(), hi: Some(p.ceil()?) },
        })
    }

    fn intersect(self, other: Self) -> Self {
        let hi = match (self.hi, other.hi) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Range { lo: self.lo.max(other.lo), hi }
    }

    pub fn contains(&self, v: SemVer) -> bool {
        v >= self.lo && self.hi.is_none_or(|hi| v < hi)
    }

    /// The newest release tag in the range.
    pub fn best<'a>(&self, tags: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
        tags.into_iter()
            .filter_map(|t| SemVer::parse_tag(t).map(|v| (v, t)))
            .filter(|(v, _)| self.contains(*v))
            // Same version tagged twice (`1.0.0` and `v1.0.0`): prefer `v`.
            .max_by(|(a, ta), (b, tb)| a.cmp(b).then(ta.starts_with('v').cmp(&tb.starts_with('v'))))
            .map(|(_, t)| t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> SemVer {
        SemVer::parse_tag(s).unwrap()
    }

    #[test]
    fn tags() {
        assert_eq!(SemVer::parse_tag("v1.2.3"), Some(SemVer::new(1, 2, 3)));
        assert_eq!(SemVer::parse_tag("1.2"), Some(SemVer::new(1, 2, 0)));
        assert_eq!(SemVer::parse_tag("v2.0.0-rc1"), None);
        assert_eq!(SemVer::parse_tag("nightly"), None);
        assert_eq!(SemVer::parse_tag("v1"), None);
    }

    #[test]
    fn ranges() {
        let r = |s| Range::parse(s).unwrap();
        assert!(r("*").contains(v("0.0.1")));
        assert!(r("1.*").contains(v("1.9.9")) && !r("1.*").contains(v("2.0.0")));
        assert!(r("v2.*").contains(v("2.4.0")) && !r("v2.*").contains(v("1.0.0")));
        assert!(r("^6").contains(v("6.3.0")) && !r("^6").contains(v("7.0.0")));
        assert!(r("^0.2.3").contains(v("0.2.9")) && !r("^0.2.3").contains(v("0.3.0")));
        assert!(r("~1.2").contains(v("1.2.7")) && !r("~1.2").contains(v("1.3.0")));
        assert!(r("1.2.3").contains(v("1.2.3")) && !r("1.2.3").contains(v("1.2.4")));
        assert!(r(">=1.2 <2").contains(v("1.5.0")) && !r(">=1.2 <2").contains(v("2.0.0")));
        assert!(r(">1.2.3").contains(v("1.2.4")) && !r(">1.2.3").contains(v("1.2.3")));
        assert!(Range::parse("^banana").is_none());
        // Found by review: spaces after operators, overflow, `+` signs.
        assert!(r(">= 1.2 < 2").contains(v("1.5.0")) && !r(">= 1.2 < 2").contains(v("2.0.0")));
        assert!(Range::parse("18446744073709551615").is_none());
        assert!(Range::parse("^18446744073709551615").is_none());
        assert!(Range::parse(">=").is_none());
        assert_eq!(SemVer::parse_tag("+1.+2.+3"), None);
    }

    #[test]
    fn best_tag() {
        let tags = ["v1.0.0", "v1.4.2", "v1.10.0", "v2.0.0", "v2.1.0-beta", "nightly"];
        assert_eq!(Range::parse("1.*").unwrap().best(tags), Some("v1.10.0"));
        assert_eq!(Range::parse("*").unwrap().best(tags), Some("v2.0.0"));
        assert_eq!(Range::parse("^3").unwrap().best(tags), None);
        assert_eq!(Range::ANY.best(["1.0.0", "v1.0.0"]), Some("v1.0.0"));
    }
}
