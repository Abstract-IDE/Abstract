//! A command's words after its verb: positional arguments and `--options`.
//!
//! The vocabulary is the one every Conduit broker shares: `--limit N`,
//! `--follow`, `--timeout 5s`, `--header k=v` (repeatable), `--from …`.
//! Options take their value as the next word or after `=`
//! (`--limit=5`); `--` ends the options (so a payload may start with `--`).

use std::{str::FromStr, time::Duration};

use crate::core::{Error, Result, Value};

/// A command's positional words and options.
#[derive(Debug, Default)]
pub struct Args {
    /// The words that are not options, in order.
    pub pos: Vec<String>,
    opts: Vec<(&'static str, Option<String>)>,
}

impl Args {
    /// Split `words` into positional words and the options named in `flags`
    /// (no value) and `valued` (one value each), names without `--`. Any
    /// other `--option` is an error showing `usage`.
    pub fn parse(words: &[String], flags: &[&'static str], valued: &[&'static str], usage: &str) -> Result<Self> {
        let mut args = Self::default();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            if word == "--" {
                args.pos.extend(words.by_ref().cloned());
                break;
            }
            let Some(opt) = word.strip_prefix("--").filter(|o| !o.is_empty()) else {
                args.pos.push(word.clone());
                continue;
            };
            let (name, inline) = match opt.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (opt, None),
            };
            if let Some(&flag) = flags.iter().find(|f| **f == name) {
                if inline.is_some() {
                    return Err(usage_error(format!("--{flag} takes no value"), usage));
                }
                args.opts.push((flag, None));
            } else if let Some(&key) = valued.iter().find(|v| **v == name) {
                let value = match inline {
                    Some(v) => v,
                    None => {
                        words.next().cloned().ok_or_else(|| usage_error(format!("--{key} needs a value"), usage))?
                    },
                };
                args.opts.push((key, Some(value)));
            } else {
                return Err(usage_error(format!("unknown option --{name}"), usage));
            }
        }
        Ok(args)
    }

    /// Whether flag `name` was given.
    pub fn flag(&self, name: &str) -> bool {
        self.opts.iter().any(|(n, _)| *n == name)
    }

    /// The last value of option `name`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.opts.iter().rev().find(|(n, _)| *n == name).and_then(|(_, v)| v.as_deref())
    }

    /// Every value of option `name`, in order.
    pub fn values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.opts.iter().filter(move |(n, _)| *n == name).filter_map(|(_, v)| v.as_deref())
    }

    /// Option `name` parsed as `T`.
    pub fn parsed<T: FromStr>(&self, name: &str, usage: &str) -> Result<Option<T>> {
        self.value(name)
            .map(|v| v.parse::<T>().map_err(|_| usage_error(format!("--{name} {v}: not a valid value"), usage)))
            .transpose()
    }

    /// Option `name` as a duration (`5s`, `500ms`, `2m`).
    pub fn duration(&self, name: &str, usage: &str) -> Result<Option<Duration>> {
        self.value(name)
            .map(|v| parse_duration(v).map_err(|e| usage_error(format!("--{name} {v}: {e}"), usage)))
            .transpose()
    }

    /// The `--header k=v` options, in order.
    pub fn headers(&self, usage: &str) -> Result<Vec<(String, String)>> {
        self.values("header")
            .map(|kv| match kv.split_once('=') {
                Some((k, v)) if !k.is_empty() => Ok((k.to_owned(), v.to_owned())),
                _ => Err(usage_error(format!("--header {kv}: expected key=value"), usage)),
            })
            .collect()
    }

    /// Fail with `usage` unless there are between `min` and `max` positional
    /// words.
    pub fn arity(&self, min: usize, max: usize, usage: &str) -> Result<()> {
        let n = self.pos.len();
        if n < min {
            Err(usage_error("missing argument", usage))
        } else if n > max {
            Err(usage_error(format!("unexpected argument {:?}", self.pos[max]), usage))
        } else {
            Ok(())
        }
    }

    /// The positional words from `from` on joined by spaces (a payload
    /// written unquoted), empty when there are none.
    pub fn rest(&self, from: usize) -> String {
        self.pos.get(from..).map(|w| w.join(" ")).unwrap_or_default()
    }
}

/// [`Error::Parse`] with the command's usage line.
pub fn usage_error(msg: impl std::fmt::Display, usage: &str) -> Error {
    Error::parse(format!("{msg}\nusage: {usage}"))
}

/// `word` as one word of a command line: as is when it needs no quoting,
/// else in double quotes with `\\`, `"` and control characters escaped.
pub fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && !word.starts_with("--")
        && !word.starts_with(['"', '\''])
        && !word.chars().any(|c| c.is_whitespace() || c.is_control());
    if plain {
        return word.to_owned();
    }
    let mut out = String::from("\"");
    for c in word.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A duration such as `500ms`, `5s`, `1.5s`, `2m`, `1h`, `1m30s` (a bare
/// number is seconds).
pub fn parse_duration(text: &str) -> std::result::Result<Duration, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("empty duration".into());
    }
    if let Ok(secs) = text.parse::<f64>() {
        return Duration::try_from_secs_f64(secs).map_err(|_| "not a valid duration".into());
    }
    let mut total = Duration::ZERO;
    let mut rest = text;
    while !rest.is_empty() {
        let split = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
        let (num, after) = rest.split_at(split);
        let unit_len = after.find(|c: char| c.is_ascii_digit() || c == '.').unwrap_or(after.len());
        let (unit, next) = after.split_at(unit_len);
        let n: f64 = num.parse().map_err(|_| format!("bad number in {text:?}"))?;
        let scale = match unit {
            "ns" => 1e-9,
            "us" | "µs" => 1e-6,
            "ms" => 1e-3,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            "d" => 86_400.0,
            "" => return Err(format!("missing unit in {text:?} (ms, s, m, h)")),
            other => return Err(format!("unknown unit {other:?} (ms, s, m, h)")),
        };
        total += Duration::try_from_secs_f64(n * scale).map_err(|_| "not a valid duration".to_owned())?;
        rest = next;
    }
    Ok(total)
}

/// A message payload as a value: JSON objects and arrays as
/// [`Value::Json`], other bytes as text when UTF-8, binary otherwise.
pub fn payload_value(bytes: &[u8]) -> Value {
    let trimmed = bytes.trim_ascii_start();
    if matches!(trimmed.first(), Some(b'{' | b'['))
        && let Ok(json) = serde_json::from_slice::<serde_json::Value>(bytes)
    {
        return Value::Json(json);
    }
    Value::from_bytes(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        crate::core::split::words(s).unwrap()
    }

    #[test]
    fn options_and_positionals() {
        let a = Args::parse(
            &w("a --limit 5 b --follow --header x=1 --header=y=2 c"),
            &["follow"],
            &["limit", "header"],
            "u",
        )
        .unwrap();
        assert_eq!(a.pos, ["a", "b", "c"]);
        assert!(a.flag("follow"));
        assert_eq!(a.parsed::<usize>("limit", "u").unwrap(), Some(5));
        assert_eq!(a.headers("u").unwrap(), [("x".into(), "1".into()), ("y".into(), "2".into())]);
        assert_eq!(a.rest(1), "b c");
    }

    #[test]
    fn double_dash_and_negative_values() {
        let a = Args::parse(&w("s --from -50 -- --not-an-option"), &[], &["from"], "u").unwrap();
        assert_eq!(a.value("from"), Some("-50"));
        assert_eq!(a.pos, ["s", "--not-an-option"]);
    }

    #[test]
    fn errors() {
        let e = Args::parse(&w("--nope"), &[], &[], "pub <s>").unwrap_err();
        assert!(
            matches!(e, Error::Parse(ref m) if m.contains("unknown option --nope") && m.contains("usage: pub <s>"))
        );
        assert!(Args::parse(&w("--limit"), &[], &["limit"], "u").is_err());
        assert!(Args::parse(&w("--follow=1"), &["follow"], &[], "u").is_err());
        let a = Args::parse(&w("--limit x --header nokv"), &[], &["limit", "header"], "u").unwrap();
        assert!(a.parsed::<usize>("limit", "u").is_err());
        assert!(a.headers("u").is_err());
        let a = Args::parse(&w("a b c"), &[], &[], "u").unwrap();
        assert!(a.arity(1, 2, "u").is_err());
        assert!(a.arity(4, 5, "u").is_err());
        assert!(a.arity(3, 3, "u").is_ok());
    }

    #[test]
    fn quoting_round_trips() {
        for word in ["plain", "a b", "", "--x", "say \"hi\"", "back\\slash", "tab\there", "'q", "a/b#"] {
            let line = format!("cmd {} end", quote(word));
            assert_eq!(crate::core::split::words(&line).unwrap(), ["cmd", word, "end"], "{word:?}");
        }
        assert_eq!(quote("orders.new"), "orders.new");
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("5s").unwrap(), Duration::from_secs(5));
        assert_eq!(parse_duration("1.5s").unwrap(), Duration::from_millis(1500));
        assert_eq!(parse_duration("2m").unwrap(), Duration::from_secs(120));
        assert_eq!(parse_duration("1h").unwrap(), Duration::from_secs(3600));
        assert_eq!(parse_duration("1m30s").unwrap(), Duration::from_secs(90));
        assert_eq!(parse_duration("3").unwrap(), Duration::from_secs(3));
        assert_eq!(parse_duration("250us").unwrap(), Duration::from_micros(250));
        assert!(parse_duration("").is_err());
        assert!(parse_duration("5x").is_err());
        assert!(parse_duration("s").is_err());
        assert!(parse_duration("1m30").is_err());
        assert!(parse_duration("-1s").is_err());
    }

    #[test]
    fn payloads() {
        assert_eq!(payload_value(br#" {"a":1}"#), Value::Json(serde_json::json!({"a": 1})));
        assert_eq!(payload_value(b"[1,2]"), Value::Json(serde_json::json!([1, 2])));
        assert_eq!(payload_value(b"{not json"), Value::Text("{not json".into()));
        assert_eq!(payload_value(b"42"), Value::Text("42".into()));
        assert_eq!(payload_value(&[0xff, 0x00]), Value::Bytes(vec![0xff, 0x00]));
    }
}
