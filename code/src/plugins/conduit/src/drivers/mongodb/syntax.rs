//! The mongosh-like input language: a hand-written parser for the subset
//! Conduit runs (no JavaScript engine).
//!
//! A statement is a shell command (`show dbs`, `use shop`), a call chain on
//! `db` (`db.users.find({age: {$gt: 30}}).sort({name: 1}).limit(5)`) or a
//! document on its own (run as a database command). Several statements in
//! one paragraph are separated by `;` or a new line (a line starting with
//! `.` continues the chain above it).
//!
//! Arguments are relaxed JSON with the mongosh literals: unquoted and dotted
//! keys, single quotes, trailing commas, comments, `ObjectId("…")`,
//! `ISODate("…")`, `new Date(…)`, `NumberLong(…)`, `NumberInt(…)`,
//! `NumberDecimal("…")`, `UUID("…")`, `Timestamp(t, i)`, `BinData(t, "…")`,
//! `MinKey`/`MaxKey` and regex literals (`/^a/i`).

use std::str::FromStr;

use crate::core::{Error, Result};
use mongodb::bson::{
    self, Binary, Bson, DateTime, Decimal128, Document, Regex, Timestamp, oid::ObjectId, spec::BinarySubtype,
};

/// One parsed statement.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Statement {
    /// `show <what>` (`dbs`, `databases`, `collections`, `tables`).
    Show(String),
    /// `use <db>`.
    Use(String),
    /// A call chain starting at `db`.
    Chain(Vec<Seg>),
    /// A document on its own.
    Document(Document),
}

/// One link of a call chain.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Seg {
    /// `.name` (or the leading `db`).
    Name(String),
    /// `(args…)`.
    Call(Vec<Bson>),
    /// `["name"]`.
    Index(String),
}

/// Parse `src` into its statements.
pub(crate) fn parse(src: &str) -> Result<Vec<Statement>> {
    let mut p = Parser { src, pos: 0 };
    let mut out = Vec::new();
    loop {
        p.trivia();
        while p.eat(';') {
            p.trivia();
        }
        if p.at_end() {
            return Ok(out);
        }
        out.push(p.statement()?);
        let newline = p.trivia();
        if !(p.at_end() || p.peek() == Some(';') || newline) {
            return Err(p.error("expected the end of the statement (`;` or a new line)"));
        }
    }
}

/// Parse `src` as one value (a document, an array, a literal).
#[cfg(test)]
pub(crate) fn parse_value(src: &str) -> Result<Bson> {
    let mut p = Parser { src, pos: 0 };
    p.trivia();
    let v = p.value()?;
    p.trivia();
    if p.at_end() { Ok(v) } else { Err(p.error("unexpected text after the value")) }
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.src[self.pos..]
    }

    fn at_end(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek2(&self) -> Option<char> {
        self.rest().chars().nth(1)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char, what: &str) -> Result<()> {
        if self.eat(c) { Ok(()) } else { Err(self.error(&format!("expected `{c}` {what}"))) }
    }

    /// Skip blanks and comments; whether a new line was crossed.
    fn trivia(&mut self) -> bool {
        let mut newline = false;
        loop {
            match self.peek() {
                Some('\n') => {
                    newline = true;
                    self.pos += 1;
                },
                Some(c) if c.is_whitespace() => self.pos += c.len_utf8(),
                Some('/') if self.peek2() == Some('/') => match self.rest().find('\n') {
                    Some(i) => self.pos += i,
                    None => self.pos = self.src.len(),
                },
                Some('/') if self.peek2() == Some('*') => match self.rest()[2..].find("*/") {
                    Some(i) => {
                        newline |= self.rest()[..i + 2].contains('\n');
                        self.pos += i + 4;
                    },
                    None => self.pos = self.src.len(),
                },
                _ => return newline,
            }
        }
    }

    /// A parse error at the current position (`line:col`).
    fn error(&self, msg: &str) -> Error {
        let before = &self.src[..self.pos.min(self.src.len())];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        let found = match self.peek() {
            None => "the end of the input".to_owned(),
            Some(_) => {
                let word: String = self.rest().chars().take_while(|c| !c.is_whitespace()).take(20).collect();
                format!("`{word}`")
            },
        };
        Error::parse(format!("{msg} at {line}:{col} (found {found})"))
    }

    fn statement(&mut self) -> Result<Statement> {
        match self.peek() {
            Some('{') => Ok(Statement::Document(self.object()?)),
            Some(c) if is_ident_start(c) => {
                let start = self.pos;
                let name = self.ident();
                match name.as_str() {
                    "show" | "use" => {
                        self.blanks();
                        let word = self.word();
                        if word.is_empty() {
                            return Err(self.error(&format!("`{name}` needs an argument")));
                        }
                        Ok(if name == "show" { Statement::Show(word) } else { Statement::Use(word) })
                    },
                    "db" => self.chain(name),
                    _ => {
                        self.pos = start;
                        Err(self.error("expected `db.…`, `show …`, `use …` or a command document"))
                    },
                }
            },
            _ => Err(self.error("expected `db.…`, `show …`, `use …` or a command document")),
        }
    }

    /// Spaces and tabs (not new lines).
    fn blanks(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.pos += 1;
        }
    }

    /// A shell word: everything up to a blank or `;`.
    fn word(&mut self) -> String {
        let start = self.pos;
        while self.peek().is_some_and(|c| !c.is_whitespace() && c != ';') {
            self.bump();
        }
        self.src[start..self.pos].to_owned()
    }

    fn ident(&mut self) -> String {
        let start = self.pos;
        while self.peek().is_some_and(is_ident_char) {
            self.bump();
        }
        self.src[start..self.pos].to_owned()
    }

    fn chain(&mut self, first: String) -> Result<Statement> {
        let mut segs = vec![Seg::Name(first)];
        loop {
            let save = self.pos;
            self.trivia();
            match self.peek() {
                Some('.') => {
                    self.bump();
                    self.trivia();
                    if !self.peek().is_some_and(is_ident_start) {
                        return Err(self.error("expected a name after `.`"));
                    }
                    segs.push(Seg::Name(self.ident()));
                },
                Some('(') => {
                    self.bump();
                    segs.push(Seg::Call(self.list(')')?));
                },
                Some('[') => {
                    self.bump();
                    self.trivia();
                    let name = match self.peek() {
                        Some(q @ ('"' | '\'' | '`')) => self.string(q)?,
                        _ => return Err(self.error("expected a quoted collection name in `[…]`")),
                    };
                    self.trivia();
                    self.expect(']', "after the collection name")?;
                    segs.push(Seg::Index(name));
                },
                _ => {
                    self.pos = save;
                    return Ok(Statement::Chain(segs));
                },
            }
        }
    }

    /// Comma-separated values up to `close` (trailing comma allowed).
    fn list(&mut self, close: char) -> Result<Vec<Bson>> {
        let mut out = Vec::new();
        loop {
            self.trivia();
            if self.eat(close) {
                return Ok(out);
            }
            out.push(self.value()?);
            self.trivia();
            if !self.eat(',') {
                self.trivia();
                self.expect(close, "or `,`")?;
                return Ok(out);
            }
        }
    }

    fn value(&mut self) -> Result<Bson> {
        self.trivia();
        match self.peek() {
            None => Err(self.error("expected a value")),
            Some('{') => Ok(Bson::Document(self.object()?)),
            Some('[') => {
                self.bump();
                Ok(Bson::Array(self.list(']')?))
            },
            Some(q @ ('"' | '\'' | '`')) => Ok(Bson::String(self.string(q)?)),
            Some('/') => self.regex(),
            Some(c) if c.is_ascii_digit() || matches!(c, '-' | '+' | '.') => self.number(),
            Some(c) if is_ident_start(c) => self.word_value(),
            Some(_) => Err(self.error("expected a value")),
        }
    }

    fn object(&mut self) -> Result<Document> {
        self.expect('{', "to open a document")?;
        let mut doc = Document::new();
        loop {
            self.trivia();
            if self.eat('}') {
                return Ok(doc);
            }
            let key = match self.peek() {
                Some(q @ ('"' | '\'' | '`')) => self.string(q)?,
                Some(c) if is_ident_start(c) => {
                    // Unquoted keys may be dotted (`a.b: 1`), as a shell
                    // user would expect even though JavaScript doesn't.
                    let mut key = self.ident();
                    while self.peek() == Some('.') && self.peek2().is_some_and(is_ident_char) {
                        self.bump();
                        key.push('.');
                        key.push_str(&self.ident());
                    }
                    key
                },
                Some(c) if c.is_ascii_digit() => {
                    let start = self.pos;
                    while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == '.') {
                        self.bump();
                    }
                    self.src[start..self.pos].to_owned()
                },
                _ => return Err(self.error("expected a key or `}`")),
            };
            self.trivia();
            self.expect(':', &format!("after the key {key:?}"))?;
            let value = self.value()?;
            doc.insert(key, value);
            self.trivia();
            if !self.eat(',') {
                self.trivia();
                self.expect('}', "or `,`")?;
                return Ok(doc);
            }
        }
    }

    fn string(&mut self, quote: char) -> Result<String> {
        let start = self.pos;
        self.bump();
        let mut out = String::new();
        loop {
            let Some(c) = self.bump() else {
                self.pos = start;
                return Err(self.error("unclosed string"));
            };
            match c {
                c if c == quote => return Ok(out),
                '\n' if quote != '`' => {
                    self.pos = start;
                    return Err(self.error("unclosed string"));
                },
                '\\' => match self.bump() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some('b') => out.push('\u{8}'),
                    Some('f') => out.push('\u{c}'),
                    Some('v') => out.push('\u{b}'),
                    Some('0') => out.push('\0'),
                    Some('\n') => {},
                    Some('x') => out.push(self.hex_escape(2)?),
                    Some('u') => {
                        if self.eat('{') {
                            let end = self.rest().find('}').ok_or_else(|| self.error("unclosed `\\u{`"))?;
                            let hex = self.rest()[..end].to_owned();
                            self.pos += end + 1;
                            let c = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32);
                            out.push(c.ok_or_else(|| self.error("bad `\\u{…}` escape"))?);
                        } else {
                            out.push(self.utf16_escape()?);
                        }
                    },
                    Some(c) => out.push(c),
                    None => return Err(self.error("unclosed string")),
                },
                c => out.push(c),
            }
        }
    }

    fn hex_escape(&mut self, len: usize) -> Result<char> {
        let hex = self.rest().get(..len).unwrap_or_default().to_owned();
        let code = u32::from_str_radix(&hex, 16).map_err(|_| self.error("bad hex escape"))?;
        self.pos += len;
        char::from_u32(code).ok_or_else(|| self.error("bad hex escape"))
    }

    /// `\uXXXX`, joining a surrogate pair.
    fn utf16_escape(&mut self) -> Result<char> {
        let unit = |p: &mut Self| -> Result<u32> {
            let hex = p.rest().get(..4).unwrap_or_default().to_owned();
            let code = u32::from_str_radix(&hex, 16).map_err(|_| p.error("bad `\\u` escape"))?;
            p.pos += 4;
            Ok(code)
        };
        let hi = unit(self)?;
        let code = if (0xD800..0xDC00).contains(&hi) && self.rest().starts_with("\\u") {
            self.pos += 2;
            let lo = unit(self)?;
            0x10000 + ((hi - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF)
        } else {
            hi
        };
        Ok(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    fn regex(&mut self) -> Result<Bson> {
        let start = self.pos;
        self.bump();
        let mut pattern = String::new();
        let mut class = false;
        loop {
            match self.bump() {
                None | Some('\n') => {
                    self.pos = start;
                    return Err(self.error("unclosed regex"));
                },
                Some('\\') => {
                    pattern.push('\\');
                    if let Some(c) = self.bump() {
                        pattern.push(c);
                    }
                },
                Some('[') => {
                    class = true;
                    pattern.push('[');
                },
                Some(']') => {
                    class = false;
                    pattern.push(']');
                },
                Some('/') if !class => break,
                Some(c) => pattern.push(c),
            }
        }
        let flags = self.ident();
        make_regex(&pattern, &flags).map_err(|m| self.error(&m))
    }

    fn number(&mut self) -> Result<Bson> {
        let start = self.pos;
        let negative = self.eat('-');
        if !negative {
            self.eat('+');
        }
        if self.rest().starts_with("Infinity") {
            self.pos += "Infinity".len();
            return Ok(Bson::Double(if negative { f64::NEG_INFINITY } else { f64::INFINITY }));
        }
        if self.rest().starts_with("0x") || self.rest().starts_with("0X") {
            self.pos += 2;
            let digits = self.ident();
            let n = i64::from_str_radix(&digits, 16).map_err(|_| self.error("bad hex number"))?;
            return Ok(int_bson(if negative { -n } else { n }));
        }
        let digits_start = self.pos;
        let mut float = false;
        while let Some(c) = self.peek() {
            match c {
                '0'..='9' | '_' => {},
                '.' if !float => float = true,
                'e' | 'E' => {
                    float = true;
                    self.bump();
                    if matches!(self.peek(), Some('+' | '-')) {
                        self.bump();
                    }
                    continue;
                },
                _ => break,
            }
            self.bump();
        }
        let text: String = self.src[digits_start..self.pos].chars().filter(|&c| c != '_').collect();
        if text.is_empty() || text == "." {
            self.pos = start;
            return Err(self.error("expected a value"));
        }
        let signed = if negative { format!("-{text}") } else { text };
        if !float && let Ok(n) = signed.parse::<i64>() {
            return Ok(int_bson(n));
        }
        signed.parse::<f64>().map(Bson::Double).map_err(|_| {
            self.pos = start;
            self.error("bad number")
        })
    }

    /// A value starting with a name: a keyword or a constructor call.
    fn word_value(&mut self) -> Result<Bson> {
        let start = self.pos;
        let mut name = self.ident();
        if name == "new" {
            self.trivia();
            name = self.ident();
        }
        match name.as_str() {
            "true" => return Ok(Bson::Boolean(true)),
            "false" => return Ok(Bson::Boolean(false)),
            "null" => return Ok(Bson::Null),
            "undefined" => return Ok(Bson::Undefined),
            "Infinity" => return Ok(Bson::Double(f64::INFINITY)),
            "NaN" => return Ok(Bson::Double(f64::NAN)),
            _ => {},
        }
        self.trivia();
        if !self.eat('(') {
            return match name.as_str() {
                "MinKey" => Ok(Bson::MinKey),
                "MaxKey" => Ok(Bson::MaxKey),
                _ => {
                    self.pos = start;
                    Err(self.error("expected a value (variables and expressions aren't supported, only literals)"))
                },
            };
        }
        let args = self.list(')')?;
        construct(&name, args).map_err(|m| {
            self.pos = start;
            self.error(&m)
        })
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// An integer literal as mongosh stores it: int32 when it fits.
fn int_bson(n: i64) -> Bson {
    i32::try_from(n).map_or(Bson::Int64(n), Bson::Int32)
}

/// A BSON regex from a JavaScript pattern and flags (`g` and `y` dropped,
/// options sorted as BSON wants them).
fn make_regex(pattern: &str, flags: &str) -> std::result::Result<Bson, String> {
    let mut options: Vec<char> = Vec::new();
    for f in flags.chars() {
        match f {
            'i' | 'm' | 's' | 'u' | 'x' | 'l' => options.push(f),
            'g' | 'y' | 'd' => {},
            other => return Err(format!("unknown regex flag {other:?}")),
        }
    }
    options.sort_unstable();
    options.dedup();
    let options: String = options.into_iter().collect();
    let pattern = bson::raw::CString::try_from(pattern.to_owned()).map_err(|e| format!("bad regex: {e}"))?;
    let options = bson::raw::CString::try_from(options).map_err(|e| format!("bad regex flags: {e}"))?;
    Ok(Bson::RegularExpression(Regex { pattern, options }))
}

/// The value of a constructor call (`ObjectId("…")`, `ISODate("…")`…).
fn construct(name: &str, args: Vec<Bson>) -> std::result::Result<Bson, String> {
    let mut args = args.into_iter();
    let first = args.next();
    let second = args.next();
    let usage = |u: &str| format!("usage: {u}");
    match name {
        "ObjectId" | "ObjectID" => match first {
            None => Ok(Bson::ObjectId(ObjectId::new())),
            Some(Bson::String(hex)) => {
                ObjectId::parse_str(&hex).map(Bson::ObjectId).map_err(|_| format!("bad ObjectId {hex:?}"))
            },
            _ => Err(usage("ObjectId(\"<24 hex digits>\")")),
        },
        "ISODate" | "Date" => match first {
            None => Ok(Bson::DateTime(DateTime::now())),
            Some(Bson::String(s)) => parse_date(&s).map(Bson::DateTime),
            Some(n @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_))) => {
                Ok(Bson::DateTime(DateTime::from_millis(number(&n).unwrap_or_default() as i64)))
            },
            _ => Err(usage("ISODate(\"2024-01-31T12:00:00Z\") or new Date(<millis>)")),
        },
        "NumberLong" | "Long" => match first {
            Some(Bson::String(s)) => {
                s.trim().parse::<i64>().map(Bson::Int64).map_err(|_| format!("bad NumberLong {s:?}"))
            },
            Some(n @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_))) => {
                Ok(Bson::Int64(number(&n).unwrap_or_default() as i64))
            },
            _ => Err(usage("NumberLong(<integer>) or NumberLong(\"<integer>\")")),
        },
        "NumberInt" | "Int32" => match first {
            Some(Bson::String(s)) => {
                s.trim().parse::<i32>().map(Bson::Int32).map_err(|_| format!("bad NumberInt {s:?}"))
            },
            Some(n @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_))) => {
                let n = number(&n).unwrap_or_default();
                i32::try_from(n as i64).map(Bson::Int32).map_err(|_| format!("{n} doesn't fit an int32"))
            },
            _ => Err(usage("NumberInt(<integer>)")),
        },
        "Double" => match first {
            Some(n @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_))) => {
                Ok(Bson::Double(number(&n).unwrap_or_default()))
            },
            Some(Bson::String(s)) => s.trim().parse::<f64>().map(Bson::Double).map_err(|_| format!("bad Double {s:?}")),
            _ => Err(usage("Double(<number>)")),
        },
        "NumberDecimal" | "Decimal128" => {
            let text = match first {
                Some(Bson::String(s)) => s,
                Some(Bson::Int32(n)) => n.to_string(),
                Some(Bson::Int64(n)) => n.to_string(),
                Some(Bson::Double(n)) => n.to_string(),
                _ => return Err(usage("NumberDecimal(\"<number>\")")),
            };
            Decimal128::from_str(text.trim())
                .map(Bson::Decimal128)
                .map_err(|_| format!("bad NumberDecimal {text:?}"))
        },
        "UUID" => match first {
            None => Ok(Bson::Binary(Binary::from_uuid(bson::Uuid::new()))),
            Some(Bson::String(s)) => bson::Uuid::parse_str(s.trim())
                .map(|u| Bson::Binary(Binary::from_uuid(u)))
                .map_err(|_| format!("bad UUID {s:?}")),
            _ => Err(usage("UUID(\"xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx\")")),
        },
        "Timestamp" => {
            let (t, i) = match (first, second) {
                (Some(Bson::Document(d)), None) => (d.get("t").and_then(number), d.get("i").and_then(number)),
                (Some(t), Some(i)) => (number(&t), number(&i)),
                (None, None) => (Some(0.0), Some(0.0)),
                _ => (None, None),
            };
            match (t, i) {
                (Some(t), Some(i)) => Ok(Bson::Timestamp(Timestamp { time: t as u32, increment: i as u32 })),
                _ => Err(usage("Timestamp(<seconds>, <increment>) or Timestamp({t: …, i: …})")),
            }
        },
        "BinData" => match (first.as_ref().and_then(number), second) {
            (Some(subtype), Some(Bson::String(b64))) => {
                let bytes = base64_decode(&b64).ok_or_else(|| format!("bad base64 {b64:?}"))?;
                Ok(Bson::Binary(Binary { subtype: BinarySubtype::from(subtype as u8), bytes }))
            },
            _ => Err(usage("BinData(<subtype>, \"<base64>\")")),
        },
        "RegExp" => match (first, second) {
            (Some(Bson::String(p)), None) => make_regex(&p, ""),
            (Some(Bson::String(p)), Some(Bson::String(f))) => make_regex(&p, &f),
            _ => Err(usage("RegExp(\"<pattern>\", \"<flags>\")")),
        },
        "MinKey" => Ok(Bson::MinKey),
        "MaxKey" => Ok(Bson::MaxKey),
        other => Err(format!("unknown constructor `{other}`")),
    }
}

/// A numeric BSON value as `f64`.
pub(crate) fn number(b: &Bson) -> Option<f64> {
    match b {
        Bson::Int32(n) => Some(f64::from(*n)),
        Bson::Int64(n) => Some(*n as f64),
        Bson::Double(n) => Some(*n),
        Bson::Decimal128(d) => d.to_string().parse().ok(),
        _ => None,
    }
}

/// A date the way `ISODate` takes it: RFC 3339, or without the time zone
/// (UTC), or just the date.
fn parse_date(s: &str) -> std::result::Result<DateTime, String> {
    let s = s.trim();
    let mut text = s.replacen(' ', "T", 1);
    if !text.contains('T') {
        text.push_str("T00:00:00");
    }
    let time = text.split_once('T').map_or("", |(_, t)| t);
    if !(time.ends_with('Z') || time.ends_with('z') || time.contains('+') || time.contains('-')) {
        text.push('Z');
    }
    // `12:00Z` lacks the seconds RFC 3339 wants.
    let (date, time) = text.split_once('T').unwrap_or((&text, ""));
    let digits = time.chars().take_while(|c| c.is_ascii_digit() || *c == ':').collect::<String>();
    let text =
        if digits.matches(':').count() == 1 { format!("{date}T{digits}:00{}", &time[digits.len()..]) } else { text };
    DateTime::parse_rfc3339_str(&text).map_err(|_| format!("bad date {s:?} (expected e.g. 2024-01-31T12:00:00Z)"))
}

/// Standard or URL-safe base64, padding optional.
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use mongodb::bson::doc;

    use super::*;

    fn chain(src: &str) -> Vec<Seg> {
        match parse(src).unwrap().as_slice() {
            [Statement::Chain(segs)] => segs.clone(),
            other => panic!("not one chain: {other:?}"),
        }
    }

    fn name(s: &str) -> Seg {
        Seg::Name(s.to_owned())
    }

    #[test]
    fn find_chain() {
        let segs = chain("db.users.find({age: {$gt: 30}}, {name: 1}).sort({name: -1}).limit(5)");
        assert_eq!(
            segs,
            vec![
                name("db"),
                name("users"),
                name("find"),
                Seg::Call(vec![Bson::Document(doc! {"age": {"$gt": 30}}), Bson::Document(doc! {"name": 1})]),
                name("sort"),
                Seg::Call(vec![Bson::Document(doc! {"name": -1})]),
                name("limit"),
                Seg::Call(vec![Bson::Int32(5)]),
            ]
        );
    }

    #[test]
    fn chain_continues_on_dot_lines() {
        let segs = chain("db.users\n  .find({})\n  // a comment\n  .limit(2)");
        assert_eq!(segs.len(), 6);
        assert_eq!(segs[5], Seg::Call(vec![Bson::Int32(2)]));
    }

    #[test]
    fn index_and_get_collection() {
        assert_eq!(chain("db['my coll'].find()")[1], Seg::Index("my coll".into()));
        assert_eq!(chain("db.getCollection(\"a b\").find()")[2], Seg::Call(vec![Bson::String("a b".into())]));
    }

    #[test]
    fn shell_commands_and_several_statements() {
        let stmts = parse("use my-db\nshow collections; db.x.find()").unwrap();
        assert_eq!(stmts[0], Statement::Use("my-db".into()));
        assert_eq!(stmts[1], Statement::Show("collections".into()));
        assert!(matches!(stmts[2], Statement::Chain(_)));
        assert_eq!(parse("db.x.find();").unwrap().len(), 1);
    }

    #[test]
    fn raw_document_is_a_command() {
        assert_eq!(parse("{ping: 1}").unwrap(), vec![Statement::Document(doc! {"ping": 1})]);
    }

    #[test]
    fn relaxed_json() {
        let v = parse_value("{a: 'x', \"b\": [1, 2,], c: {d: null,}, /* c */ e: true, // end\n f: -1.5e2, g.h: 1}")
            .unwrap();
        assert_eq!(
            v,
            Bson::Document(doc! {"a": "x", "b": [1, 2], "c": {"d": Bson::Null}, "e": true, "f": -150.0, "g.h": 1})
        );
    }

    #[test]
    fn numbers() {
        assert_eq!(parse_value("42").unwrap(), Bson::Int32(42));
        assert_eq!(parse_value("-7").unwrap(), Bson::Int32(-7));
        assert_eq!(parse_value("5000000000").unwrap(), Bson::Int64(5_000_000_000));
        assert_eq!(parse_value("1.0").unwrap(), Bson::Double(1.0));
        assert_eq!(parse_value(".5").unwrap(), Bson::Double(0.5));
        assert_eq!(parse_value("0x1F").unwrap(), Bson::Int32(31));
        assert_eq!(parse_value("-Infinity").unwrap(), Bson::Double(f64::NEG_INFINITY));
        assert!(parse_value("-").is_err());
    }

    #[test]
    fn strings_and_escapes() {
        assert_eq!(parse_value(r#""a\n\"bé\u{1F600}""#).unwrap(), Bson::String("a\n\"bé😀".into()));
        assert_eq!(parse_value(r"'it\'s'").unwrap(), Bson::String("it's".into()));
        assert_eq!(parse_value(r#""😀""#).unwrap(), Bson::String("😀".into()));
        assert!(parse_value("'open").is_err());
    }

    #[test]
    fn constructors() {
        let oid = "65a1b2c3d4e5f60718293a4b";
        assert_eq!(
            parse_value(&format!("ObjectId('{oid}')")).unwrap(),
            Bson::ObjectId(ObjectId::parse_str(oid).unwrap())
        );
        let date = DateTime::parse_rfc3339_str("2024-01-31T12:00:00Z").unwrap();
        assert_eq!(parse_value("ISODate('2024-01-31T12:00:00Z')").unwrap(), Bson::DateTime(date));
        assert_eq!(parse_value("new Date(\"2024-01-31T12:00:00\")").unwrap(), Bson::DateTime(date));
        assert_eq!(parse_value("ISODate('2024-01-31 12:00')").unwrap(), Bson::DateTime(date));
        assert_eq!(
            parse_value("ISODate('2024-01-31')").unwrap(),
            Bson::DateTime(DateTime::parse_rfc3339_str("2024-01-31T00:00:00Z").unwrap())
        );
        assert_eq!(parse_value("new Date(0)").unwrap(), Bson::DateTime(DateTime::from_millis(0)));
        assert_eq!(parse_value("NumberLong('9007199254740993')").unwrap(), Bson::Int64(9_007_199_254_740_993));
        assert_eq!(parse_value("NumberLong(3)").unwrap(), Bson::Int64(3));
        assert_eq!(parse_value("NumberInt('3')").unwrap(), Bson::Int32(3));
        assert_eq!(parse_value("NumberDecimal('1.10')").unwrap().to_string(), "1.10");
        let uuid = parse_value("UUID('123e4567-e89b-12d3-a456-426614174000')").unwrap();
        assert!(matches!(uuid, Bson::Binary(Binary { subtype: BinarySubtype::Uuid, .. })));
        assert_eq!(parse_value("Timestamp(5, 1)").unwrap(), Bson::Timestamp(Timestamp { time: 5, increment: 1 }));
        assert_eq!(
            parse_value("Timestamp({t: 5, i: 2})").unwrap(),
            Bson::Timestamp(Timestamp { time: 5, increment: 2 })
        );
        assert_eq!(
            parse_value("BinData(0, 'aGk=')").unwrap(),
            Bson::Binary(Binary { subtype: BinarySubtype::Generic, bytes: b"hi".to_vec() })
        );
        assert_eq!(parse_value("MinKey").unwrap(), Bson::MinKey);
        assert_eq!(parse_value("MaxKey()").unwrap(), Bson::MaxKey);
        assert!(matches!(parse_value("ObjectId()").unwrap(), Bson::ObjectId(_)));
    }

    #[test]
    fn regexes() {
        let Bson::RegularExpression(r) = parse_value("/^a\\/b[/]c/gi").unwrap() else { panic!() };
        assert_eq!(r.pattern.as_str(), "^a\\/b[/]c");
        assert_eq!(r.options.as_str(), "i");
        let Bson::RegularExpression(r) = parse_value("RegExp('x', 'mi')").unwrap() else { panic!() };
        assert_eq!(r.options.as_str(), "im");
        assert!(parse_value("/x/q").is_err());
    }

    #[test]
    fn errors_say_where() {
        let e = parse("db.x.find({a: })").unwrap_err().to_string();
        assert!(e.contains("1:15"), "{e}");
        let e = parse("db.x.find({a: 1}\n").unwrap_err().to_string();
        assert!(e.contains("expected `)`"), "{e}");
        let e = parse("db.x.find({a: foo})").unwrap_err().to_string();
        assert!(e.contains("only literals"), "{e}");
        assert!(parse("ObjectId('zz')").is_err());
        assert!(parse_value("ObjectId('zz')").unwrap_err().to_string().contains("bad ObjectId"));
        assert!(parse("db.x.find() db.y.find()").is_err());
        assert!(parse("foo.bar()").is_err());
        assert!(parse("use").is_err());
        assert!(parse_value("{a 1}").is_err());
        assert!(parse_value("[1 2]").is_err());
        assert!(parse_value("UUID('nope')").is_err());
        assert!(parse_value("Frobnicate(1)").unwrap_err().to_string().contains("unknown constructor"));
    }
}
