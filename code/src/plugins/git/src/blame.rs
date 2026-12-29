//! Reading `git blame`, and saying when something was.

use std::collections::HashMap;

/// The commit a line is from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub author: String,
    /// Seconds since 1970.
    pub time: i64,
    pub summary: String,
}

impl Commit {
    /// Whether it is one: changes not committed have none.
    pub fn exists(&self) -> bool {
        self.sha.bytes().any(|b| b != b'0')
    }

    pub fn short(&self) -> &str {
        self.sha.get(..8).unwrap_or(&self.sha)
    }
}

/// Each line's commit, as an index into the commits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blame {
    pub commits: Vec<Commit>,
    pub lines: Vec<usize>,
}

/// Parse `git blame --porcelain`.
pub fn parse(out: &[u8]) -> Blame {
    let mut blame = Blame::default();
    let mut known: HashMap<String, usize> = HashMap::new();
    let mut current = None;
    for line in out.split(|b| *b == b'\n') {
        // The line itself ends its entry.
        if line.starts_with(b"\t") {
            blame.lines.extend(current.take());
            continue;
        }
        let line = String::from_utf8_lossy(line);
        let (key, value) = line.split_once(' ').unwrap_or((&line, ""));
        let Some(i) = current else {
            if key.len() < 40 {
                continue;
            }
            // What is said of a commit is said once.
            current = Some(*known.entry(key.into()).or_insert_with(|| {
                blame.commits.push(Commit { sha: key.into(), ..Default::default() });
                blame.commits.len() - 1
            }));
            continue;
        };
        let commit: &mut Commit = &mut blame.commits[i];
        match key {
            "author" => commit.author = value.into(),
            "author-time" => commit.time = value.parse().unwrap_or_default(),
            "summary" => commit.summary = value.into(),
            _ => {},
        }
    }
    blame
}

/// How long before `now` `time` was: `3 days ago`.
pub fn ago(time: i64, now: i64) -> String {
    let secs = (now - time).max(0);
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    const YEAR: i64 = 365 * DAY;
    let units = [(YEAR, YEAR, "year"), (60 * DAY, 30 * DAY, "month"), (14 * DAY, 7 * DAY, "week"), (DAY, DAY, "day")];
    let short = [(HOUR, HOUR, "hour"), (MINUTE, MINUTE, "minute")];
    let Some((_, each, unit)) = units.into_iter().chain(short).find(|(from, ..)| secs >= *from) else {
        return "just now".into();
    };
    let n = secs / each;
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// `format` with `{author}`, `{time}`, `{summary}` and `{sha}` filled in.
pub fn fill(format: &str, commit: &Commit, now: i64) -> String {
    if !commit.exists() {
        return "Not committed yet".into();
    }
    // In one go: a summary may have braces of its own.
    let mut out = String::new();
    let mut rest = format;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let word = rest.split_inclusive('}').next().unwrap_or(rest);
        match word {
            "{author}" => out.push_str(&commit.author),
            "{time}" => out.push_str(&ago(commit.time, now)),
            "{summary}" => out.push_str(&commit.summary),
            "{sha}" => out.push_str(commit.short()),
            _ => out.push_str(word),
        }
        rest = &rest[word.len()..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain() {
        let (a, zero) = ("a".repeat(40), "0".repeat(40));
        let out = format!(
            "{a} 1 1 1\nauthor Ann Lee\nauthor-time 100\nsummary first {{x}}\nfilename f\n\tsummary not this\n\
             {zero} 2 2 1\nauthor Not Committed Yet\nauthor-time 200\nsummary Version of f\nfilename f\n\t\n\
             {a} 2 3\nfilename f\n\tlast\n"
        );
        let blame = parse(out.as_bytes());
        assert_eq!(blame.lines, [0, 1, 0]);
        assert_eq!(
            blame.commits[0],
            Commit { sha: a, author: "Ann Lee".into(), time: 100, summary: "first {x}".into() }
        );
        assert!(blame.commits[0].exists() && !blame.commits[1].exists());
        let line = fill("<{author}> {time} {summary} {sha} {other} {", &blame.commits[0], 100 + 3 * 86400);
        assert_eq!(line, "<Ann Lee> 3 days ago first {x} aaaaaaaa {other} {");
        assert_eq!(fill("{author}", &blame.commits[1], 0), "Not committed yet");
    }

    #[test]
    fn how_long_ago() {
        const DAY: i64 = 86400;
        for (secs, says) in [
            (-5, "just now"),
            (59, "just now"),
            (60, "1 minute ago"),
            (7200, "2 hours ago"),
            (DAY, "1 day ago"),
            (13 * DAY, "13 days ago"),
            (14 * DAY, "2 weeks ago"),
            (70 * DAY, "2 months ago"),
            (364 * DAY, "12 months ago"),
            (800 * DAY, "2 years ago"),
        ] {
            assert_eq!(ago(0, secs), says);
        }
    }
}
