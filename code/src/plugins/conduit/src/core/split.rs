//! Splitting input: a buffer into statements ([`statements`],
//! [`statement_at`]), a command line into words ([`words`]).

use std::ops::Range;

use crate::core::{Error, Result, StatementStyle};

/// One statement found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    /// Where it is in the text (bytes): from its first character to its last
    /// (without the `;`, surrounding blanks or skipped comment lines).
    pub range: Range<usize>,
    /// What to send to the driver: the statement without a trailing `;`, a
    /// line continuation's `\` and newline joined, comment lines removed
    /// (line and paragraph styles).
    pub text: String,
}

/// Every statement in `text`, in order.
pub fn statements(style: StatementStyle, text: &str) -> Vec<Statement> {
    segments(style, text).into_iter().filter_map(|seg| finish(style, text, seg)).collect()
}

/// The statement under byte `offset`: the one whose text or terminator holds
/// it. For SQL, a cursor after the last `;` of a line (or on a blank line
/// before the next statement) takes the statement before it.
pub fn statement_at(style: StatementStyle, text: &str, offset: usize) -> Option<Statement> {
    let segs = segments(style, text);
    let i = segs.iter().position(|s| offset < s.end).unwrap_or(segs.len().saturating_sub(1));
    let here = segs.get(i).cloned().and_then(|seg| finish(style, text, seg));
    match (style, here) {
        (_, Some(stmt)) if style != StatementStyle::Sql || offset >= stmt.range.start => Some(stmt),
        // SQL, cursor before the statement's first character (blank lines,
        // or the rest of the line after a `;`): the previous one, when the
        // cursor is still on its last line or the gap is blank.
        (StatementStyle::Sql, here) => {
            let prev = segs[..i].iter().rev().find_map(|seg| finish(style, text, seg.clone()));
            match prev {
                Some(p) if text[p.range.end..offset].trim().trim_start_matches(';').trim().is_empty() => Some(p),
                _ => here,
            }
        },
        _ => None,
    }
}

/// Split one command line into words, like `redis-cli`: blanks separate
/// words; `"…"` quotes with escapes (`\"`, `\\`, `\n`, `\r`, `\t`, `\xHH`);
/// `'…'` quotes literally (`\'` for a quote).
pub fn words(line: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let Some(&first) = chars.peek() else { return Ok(out) };
        let mut word = Vec::<u8>::new();
        let push = |w: &mut Vec<u8>, c: char| {
            let mut buf = [0; 4];
            w.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        };
        match first {
            '"' => {
                chars.next();
                loop {
                    match chars.next() {
                        None => return Err(Error::parse("unclosed \"")),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some('n') => word.push(b'\n'),
                            Some('r') => word.push(b'\r'),
                            Some('t') => word.push(b'\t'),
                            Some('x') => {
                                let hex: String = (0..2).filter_map(|_| chars.next()).collect();
                                let byte = u8::from_str_radix(&hex, 16)
                                    .map_err(|_| Error::parse(format!("bad escape \\x{hex}")))?;
                                word.push(byte);
                            },
                            Some(c) => push(&mut word, c),
                            None => return Err(Error::parse("unclosed \"")),
                        },
                        Some(c) => push(&mut word, c),
                    }
                }
            },
            '\'' => {
                chars.next();
                loop {
                    match chars.next() {
                        None => return Err(Error::parse("unclosed '")),
                        Some('\'') => break,
                        Some('\\') if chars.peek() == Some(&'\'') => {
                            chars.next();
                            word.push(b'\'');
                        },
                        Some(c) => push(&mut word, c),
                    }
                }
            },
            _ => {
                while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                    push(&mut word, c);
                }
            },
        }
        // A quoted word must end at a blank (`"a"b` is an error, like redis-cli).
        if matches!(first, '"' | '\'') && chars.peek().is_some_and(|c| !c.is_whitespace()) {
            return Err(Error::parse("closing quote must be followed by a space"));
        }
        out.push(String::from_utf8(word).map_err(|_| Error::parse("\\x escapes make invalid UTF-8"))?);
    }
}

/// Whether a line (trimmed) is a comment in line and paragraph styles.
fn is_comment(line: &str) -> bool {
    line.starts_with('#') || line.starts_with("//")
}

/// Raw pieces of `text`, covering all of it in order (for SQL, each ends
/// after its `;`).
fn segments(style: StatementStyle, text: &str) -> Vec<Range<usize>> {
    match style {
        StatementStyle::Sql => sql_segments(text),
        StatementStyle::Line => line_segments(text),
        StatementStyle::Paragraph => paragraph_segments(text),
    }
}

/// A raw segment as a [`Statement`], or `None` when it holds nothing to run.
fn finish(style: StatementStyle, text: &str, seg: Range<usize>) -> Option<Statement> {
    let raw = &text[seg.clone()];
    match style {
        StatementStyle::Sql => {
            if !sql_has_code(raw) {
                return None;
            }
            let body = raw.trim_end().trim_end_matches(';').trim_end();
            let lead = body.len() - body.trim_start().len();
            let range = seg.start + lead..seg.start + body.len();
            Some(Statement { text: text[range.clone()].to_owned(), range })
        },
        StatementStyle::Line | StatementStyle::Paragraph => {
            let mut first = None;
            let mut last = 0;
            let mut out = String::new();
            let mut offset = seg.start;
            for line in raw.split_inclusive('\n') {
                let start = offset;
                offset += line.len();
                let trimmed = line.trim();
                if trimmed.is_empty() || is_comment(trimmed) {
                    continue;
                }
                let lead = line.len() - line.trim_start().len();
                first.get_or_insert(start + lead);
                last = start + line.trim_end().len();
                let content = if style == StatementStyle::Line {
                    match trimmed.strip_suffix('\\') {
                        Some(cont) => format!("{} ", cont.trim_end()),
                        None => trimmed.to_owned(),
                    }
                } else {
                    line.trim_end_matches(['\n', '\r']).to_owned()
                };
                if style == StatementStyle::Paragraph && !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&content);
            }
            let first = first?;
            let text = if style == StatementStyle::Line { out.trim_end().to_owned() } else { out };
            Some(Statement { range: first..last, text })
        },
    }
}

fn line_segments(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        offset += line.len();
        let t = line.trim_end();
        if !t.ends_with('\\') || is_comment(t.trim_start()) {
            out.push(start..offset);
            start = offset;
        }
    }
    if start < text.len() {
        out.push(start..text.len());
    }
    out
}

fn paragraph_segments(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        offset += line.len();
        if line.trim().is_empty() {
            out.push(start..offset);
            start = offset;
        }
    }
    if start < text.len() {
        out.push(start..text.len());
    }
    out
}

/// SQL segments: each ends after a `;` outside strings, quoted identifiers,
/// comments, dollar-quoted bodies and the `BEGIN … END` body of a `CREATE
/// TRIGGER / PROCEDURE / FUNCTION`; a line holding only `GO` (SQL Server's
/// batch separator) ends one too and belongs to none. The last segment takes
/// what is left.
fn sql_segments(text: &str) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    // The segment's first word, whether it creates a routine (its body may
    // hold `;`), and how deep in `BEGIN`/`CASE` blocks the scan is.
    let mut first_word: Option<String> = None;
    let mut routine = false;
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                i += 1;
            },
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            },
            b'/' if b.get(i + 1) == Some(&b'*') => {
                // Nested, like Postgres.
                let mut nested = 0;
                while i < b.len() {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        nested += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        nested -= 1;
                        i += 2;
                        if nested == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            },
            b'$' => match dollar_tag(&text[i..]) {
                Some(tag) => {
                    i += tag.len();
                    i = text[i..].find(tag).map_or(b.len(), |j| i + j + tag.len());
                },
                None => i += 1,
            },
            b';' => {
                i += 1;
                if depth == 0 {
                    out.push(start..i);
                    start = i;
                    first_word = None;
                    routine = false;
                }
            },
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let w_start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let word = text[w_start..i].to_ascii_uppercase();
                if word == "GO" && alone_on_line(text, w_start, i) {
                    out.push(start..w_start);
                    i = text[i..].find('\n').map_or(b.len(), |j| i + j + 1);
                    start = i;
                    first_word = None;
                    routine = false;
                    depth = 0;
                    continue;
                }
                match first_word.as_deref() {
                    None => first_word = Some(word),
                    Some("CREATE") if matches!(word.as_str(), "TRIGGER" | "PROCEDURE" | "FUNCTION") => routine = true,
                    _ if routine => match word.as_str() {
                        "BEGIN" | "CASE" => depth += 1,
                        // `END IF`, `END LOOP`…: their openers aren't counted.
                        "END" if !matches!(next_word(text, i).as_str(), "IF" | "LOOP" | "WHILE" | "REPEAT" | "FOR") => {
                            depth = depth.saturating_sub(1)
                        },
                        _ => {},
                    },
                    _ => {},
                }
            },
            _ => i += 1,
        }
    }
    if start < text.len() {
        out.push(start..text.len());
    }
    out
}

/// Whether bytes `from..to` of `text` are all that its line holds (besides
/// blanks).
fn alone_on_line(text: &str, from: usize, to: usize) -> bool {
    let line_start = text[..from].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[to..].find('\n').map_or(text.len(), |i| to + i);
    text[line_start..from].trim().is_empty() && text[to..line_end].trim().is_empty()
}

/// The word after byte `at` (uppercase), past blanks.
fn next_word(text: &str, at: usize) -> String {
    text[at..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect::<String>()
        .to_ascii_uppercase()
}

/// The `$tag$` (or `$$`) opening a dollar-quoted body at the start of `s`.
fn dollar_tag(s: &str) -> Option<&str> {
    let rest = &s[1..];
    let end = rest.find('$')?;
    let tag = &rest[..end];
    let valid = tag.is_empty()
        || (tag.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_')
            && tag.chars().all(|c| c.is_alphanumeric() || c == '_'));
    valid.then(|| &s[..end + 2])
}

/// Whether an SQL segment has anything besides blanks, comments and `;`.
fn sql_has_code(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            c if c.is_ascii_whitespace() || c == b';' => i += 1,
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            },
            b'/' if b.get(i + 1) == Some(&b'*') => match s[i + 2..].find("*/") {
                Some(j) => i += j + 4,
                None => return false,
            },
            _ => return true,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use StatementStyle::*;

    fn texts(style: StatementStyle, s: &str) -> Vec<String> {
        statements(style, s).into_iter().map(|st| st.text).collect()
    }

    #[test]
    fn sql_statements() {
        let s =
            "SELECT 1;\n-- c;\nSELECT ';' AS \"a;b\" /* ; */ ;\n\nCREATE FUNCTION f() AS $body$ x; $body$;\nSELECT 3";
        assert_eq!(
            texts(Sql, s),
            vec![
                "SELECT 1",
                "-- c;\nSELECT ';' AS \"a;b\" /* ; */",
                "CREATE FUNCTION f() AS $body$ x; $body$",
                "SELECT 3"
            ]
        );
        assert!(texts(Sql, "-- only\n/* comments */ ;\n").is_empty());
        assert_eq!(texts(Sql, "select $1, $2;"), vec!["select $1, $2"]);
    }

    #[test]
    fn sql_routine_bodies_and_go() {
        let s = "CREATE TRIGGER t AFTER INSERT ON a BEGIN\n  UPDATE b SET n = n + 1;\n  SELECT CASE WHEN 1 THEN 2 END;\nEND;\nBEGIN TRANSACTION;\nSELECT 1";
        assert_eq!(
            texts(Sql, s),
            vec![
                "CREATE TRIGGER t AFTER INSERT ON a BEGIN\n  UPDATE b SET n = n + 1;\n  SELECT CASE WHEN 1 THEN 2 END;\nEND",
                "BEGIN TRANSACTION",
                "SELECT 1"
            ]
        );
        let p = "CREATE PROCEDURE p() BEGIN IF x THEN SELECT 1; END IF; SELECT 2; END;\nSELECT 3;";
        assert_eq!(
            texts(Sql, p),
            vec!["CREATE PROCEDURE p() BEGIN IF x THEN SELECT 1; END IF; SELECT 2; END", "SELECT 3"]
        );
        let go = "SELECT 1\nGO\nSELECT 2\n  go  \nSELECT 3";
        assert_eq!(texts(Sql, go), vec!["SELECT 1", "SELECT 2", "SELECT 3"]);
        assert_eq!(texts(Sql, "SELECT go FROM t; SELECT 2"), vec!["SELECT go FROM t", "SELECT 2"]);
    }

    #[test]
    fn sql_statement_at_cursor() {
        let s = "SELECT 1;  \n\nSELECT 2\n  FROM t;\n";
        let at = |o| statement_at(Sql, s, o).map(|st| st.text);
        assert_eq!(at(0).as_deref(), Some("SELECT 1"));
        assert_eq!(at(10).as_deref(), Some("SELECT 1")); // after the `;` on its line
        assert_eq!(at(12).as_deref(), Some("SELECT 1")); // blank line between
        assert_eq!(at(16).as_deref(), Some("SELECT 2\n  FROM t"));
        assert_eq!(at(s.len()).as_deref(), Some("SELECT 2\n  FROM t"));
        let r = statement_at(Sql, s, 16).unwrap().range;
        assert_eq!(&s[r], "SELECT 2\n  FROM t");
    }

    #[test]
    fn line_statements() {
        let s = "GET a\n# comment\n\nSET b \\\n  \"x y\"\n  // c\nPING";
        assert_eq!(texts(Line, s), vec!["GET a", "SET b \"x y\"", "PING"]);
        assert_eq!(statement_at(Line, s, 2).unwrap().text, "GET a");
        assert_eq!(statement_at(Line, s, 25).unwrap().text, "SET b \"x y\"");
        assert!(statement_at(Line, s, 16).is_none()); // blank line
    }

    #[test]
    fn paragraph_statements() {
        let s = "db.users.find({\n  a: 1\n})\n\n// note\nGET /_cat/indices\n";
        assert_eq!(texts(Paragraph, s), vec!["db.users.find({\n  a: 1\n})", "GET /_cat/indices"]);
        assert_eq!(statement_at(Paragraph, s, 18).unwrap().text, "db.users.find({\n  a: 1\n})");
        // The blank line after a paragraph still belongs to it.
        assert_eq!(statement_at(Paragraph, s, 26).unwrap().text, "db.users.find({\n  a: 1\n})");
    }

    #[test]
    fn command_words() {
        assert_eq!(words(r#"SET k "a b\n\x41" 'it\'s' plain"#).unwrap(), vec!["SET", "k", "a b\nA", "it's", "plain"]);
        assert_eq!(words("  ").unwrap(), Vec::<String>::new());
        assert!(words(r#"GET "x"#).is_err());
        assert!(words(r#"GET "x"y"#).is_err());
    }
}
