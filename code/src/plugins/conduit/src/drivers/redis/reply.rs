//! Replies as outputs: statuses for simple replies, tables for collections
//! (with proper columns for the commands that return pairs, entries or
//! records), text for reports and JSON.

use crate::core::{Output, Result, Table, Value};
use redis::Value as R;

use crate::drivers::redis::{commands, error};

/// What `words` (the command as typed) got back, as outputs: at most
/// `max_rows` rows per table.
pub fn render(words: &[String], reply: R, max_rows: usize) -> Result<Vec<Output>> {
    let name = commands::name(words);
    let reply = match reply {
        R::ServerError(e) => return Err(error::server_error(e)),
        R::Attribute { data, .. } => *data,
        R::Push { data, .. } => R::Array(data),
        other => other,
    };
    let out = match reply {
        R::Nil => vec![Output::status("(nil)")],
        R::Okay => vec![Output::status("OK")],
        R::SimpleString(s) => vec![Output::status(s)],
        R::Int(n) => vec![Output::status(format!("(integer) {n}"))],
        R::Double(n) => vec![Output::status(format!("(double) {n}"))],
        R::Boolean(b) => vec![Output::status(format!("(boolean) {b}"))],
        R::BigNumber(n) => vec![Output::status(format!("(big number) {}", big_number(&n)))],
        R::VerbatimString { text, .. } => vec![text_reply(&name, text, max_rows)],
        R::BulkString(bytes) => match String::from_utf8(bytes) {
            Ok(text) => vec![text_reply(&name, text, max_rows)],
            Err(e) => vec![single("value", Value::Bytes(e.into_bytes()))],
        },
        R::Map(pairs) => vec![map_reply(&name, pairs, max_rows)],
        R::Array(items) | R::Set(items) => array_reply(&name, words, items, max_rows),
        other => vec![Output::text(format!("{other:?}"))],
    };
    Ok(out)
}

/// A redis value as a cell.
pub fn value(v: R) -> Value {
    match v {
        R::Nil => Value::Null,
        R::Int(n) => Value::Int(n),
        R::BulkString(b) => Value::from_bytes(b),
        R::SimpleString(s) => Value::Text(s),
        R::Okay => Value::text("OK"),
        R::Double(n) => Value::Float(n),
        R::Boolean(b) => Value::Bool(b),
        R::VerbatimString { text, .. } => Value::Text(text),
        R::BigNumber(n) => Value::Decimal(big_number(&n)),
        R::Array(items) | R::Set(items) | R::Push { data: items, .. } => {
            Value::Array(items.into_iter().map(value).collect())
        },
        R::Map(pairs) => Value::Map(pairs.into_iter().map(|(k, v)| (value(k), value(v))).collect()),
        R::Attribute { data, .. } => value(*data),
        R::ServerError(e) => Value::Text(error::server_error_text(&e)),
        other => Value::Text(format!("{other:?}")),
    }
}

/// A redis value as text (a string reply, a number), if it is a scalar.
pub fn text(v: &R) -> Option<String> {
    match v {
        R::BulkString(b) => Some(String::from_utf8_lossy(b).into_owned()),
        R::SimpleString(s) | R::VerbatimString { text: s, .. } => Some(s.clone()),
        R::Int(n) => Some(n.to_string()),
        R::Double(n) => Some(n.to_string()),
        R::Okay => Some("OK".to_owned()),
        R::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A score (or any number sent as a string) as a float cell.
fn score(v: R) -> Value {
    match &v {
        R::BulkString(b) => match std::str::from_utf8(b).ok().and_then(|s| s.parse::<f64>().ok()) {
            Some(f) => Value::Float(f),
            None => value(v),
        },
        _ => value(v),
    }
}

fn big_number(n: &[u8]) -> String {
    String::from_utf8_lossy(n).into_owned()
}

/// A 1×1 table.
fn single(column: &str, v: Value) -> Output {
    let mut t = Table::new([column]);
    t.push(vec![v]);
    t.into()
}

/// Keep at most `max` rows.
pub fn cap(mut t: Table, max: usize) -> Table {
    if t.rows.len() > max {
        t.rows.truncate(max);
        t.truncated = true;
    }
    t
}

/// A string reply: a report as text (INFO), a parsed table for the reports
/// that are tables (CLIENT LIST, CLUSTER NODES), pretty JSON when it parses
/// as an object or array, text when it spans lines, else a 1×1 table.
fn text_reply(name: &str, text: String, max_rows: usize) -> Output {
    match name {
        "CLIENT LIST" | "CLIENT INFO" => return cap(client_list(&text), max_rows).into(),
        "CLUSTER NODES" | "CLUSTER REPLICAS" | "CLUSTER SLAVES" => {
            return cap(crate::drivers::redis::cluster::nodes_table(&text), max_rows).into();
        },
        "CLUSTER INFO" => return cap(colon_pairs(&text), max_rows).into(),
        _ => {},
    }
    if let Some(pretty) = json_pretty(&text) {
        return Output::text_as(pretty, "json");
    }
    if name == "INFO" || text.contains('\n') {
        return Output::text(text);
    }
    single("value", Value::Text(text))
}

/// `text` pretty-printed, when it is a JSON object or array.
pub fn json_pretty(text: &str) -> Option<String> {
    let t = text.trim_start();
    if !(t.starts_with('{') || t.starts_with('[')) {
        return None;
    }
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    serde_json::to_string_pretty(&json).ok()
}

/// `CLIENT LIST`: one row per line of `k=v` fields.
fn client_list(text: &str) -> Table {
    let lines: Vec<Vec<(&str, &str)>> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.split(' ').filter_map(|f| f.split_once('=')).collect())
        .collect();
    let columns: Vec<&str> = lines.first().map(|l| l.iter().map(|(k, _)| *k).collect()).unwrap_or_default();
    let mut t = Table::new(columns.iter().copied());
    for line in lines {
        t.push(
            columns
                .iter()
                .map(|c| line.iter().find(|(k, _)| k == c).map_or(Value::Null, |(_, v)| Value::text(*v)))
                .collect(),
        );
    }
    t
}

/// `k:v` lines (`CLUSTER INFO`) as a field/value table.
fn colon_pairs(text: &str) -> Table {
    let mut t = Table::new(["field", "value"]);
    for line in text.lines() {
        if let Some((k, v)) = line.trim().split_once(':') {
            t.push_row([k, v]);
        }
    }
    t
}

/// The two column names for a command returning pairs.
fn pair_columns(name: &str) -> (&'static str, &'static str) {
    match name {
        "CONFIG GET" => ("parameter", "value"),
        "PUBSUB NUMSUB" | "PUBSUB SHARDNUMSUB" => ("channel", "subscribers"),
        "HGETALL" | "HRANDFIELD" | "HSCAN" | "HGETDEL" | "HGETEX" => ("field", "value"),
        n if is_zset(n) => ("member", "score"),
        _ => ("key", "value"),
    }
}

/// Sorted-set commands whose `WITHSCORES` reply is member/score pairs.
fn is_zset(name: &str) -> bool {
    matches!(
        name,
        "ZRANGE"
            | "ZREVRANGE"
            | "ZRANGEBYSCORE"
            | "ZREVRANGEBYSCORE"
            | "ZRANDMEMBER"
            | "ZUNION"
            | "ZINTER"
            | "ZDIFF"
            | "ZPOPMIN"
            | "ZPOPMAX"
            | "ZSCAN"
    )
}

/// The items as pairs: a map, an array of 2-element arrays (RESP3), or a
/// flat array of even length (RESP2).
fn pairs(items: Vec<R>) -> std::result::Result<Vec<(R, R)>, Vec<R>> {
    if !items.is_empty() && items.iter().all(|i| matches!(i, R::Array(a) if a.len() == 2)) {
        return Ok(items
            .into_iter()
            .map(|i| match i {
                R::Array(mut a) => {
                    let v = a.pop().unwrap_or(R::Nil);
                    (a.pop().unwrap_or(R::Nil), v)
                },
                _ => unreachable!("checked above"),
            })
            .collect());
    }
    if !items.len().is_multiple_of(2) {
        return Err(items);
    }
    let mut out = Vec::with_capacity(items.len() / 2);
    let mut it = items.into_iter();
    while let (Some(k), Some(v)) = (it.next(), it.next()) {
        out.push((k, v));
    }
    Ok(out)
}

/// A pair table.
fn pair_table(name: &str, pairs: Vec<(R, R)>, max_rows: usize) -> Table {
    let (kc, vc) = pair_columns(name);
    let zset = is_zset(name);
    let mut t = Table::new([kc, vc]);
    for (k, v) in pairs {
        t.push(vec![value(k), if zset { score(v) } else { value(v) }]);
    }
    cap(t, max_rows)
}

/// A RESP3 map: pairs for the pair commands, records for maps of maps
/// (`COMMAND DOCS`, `XREAD`), else key/value.
fn map_reply(name: &str, pairs: Vec<(R, R)>, max_rows: usize) -> Output {
    match name {
        "XREAD" | "XREADGROUP" => return cap(xread(pairs.into_iter().collect()), max_rows).into(),
        _ => {},
    }
    if !pairs.is_empty() && pairs.iter().all(|(_, v)| matches!(v, R::Map(_))) {
        let rows = pairs.into_iter().map(|(k, v)| (Some(k), v)).collect();
        return cap(records(rows), max_rows).into();
    }
    pair_table(name, pairs, max_rows).into()
}

/// An array reply.
fn array_reply(name: &str, words: &[String], items: Vec<R>, max_rows: usize) -> Vec<Output> {
    if items.is_empty() {
        return vec![Output::status("(empty array)")];
    }
    let withscores = commands::has_flag(words, "WITHSCORES") || commands::has_flag(words, "WITHVALUES");
    let one = |t: Table| vec![Output::Table(t)];
    match name {
        "HGETALL"
        | "CONFIG GET"
        | "PUBSUB NUMSUB"
        | "PUBSUB SHARDNUMSUB"
        | "MEMORY STATS"
        | "XINFO STREAM"
        | "ACL GETUSER"
        | "CLIENT TRACKINGINFO" => {
            return match pairs(items) {
                Ok(p) => one(pair_table(name, p, max_rows)),
                Err(items) => one(list_table("value", items, 1, max_rows)),
            };
        },
        "ZPOPMIN" | "ZPOPMAX" => {
            if let Ok(p) = pairs(items.clone()) {
                return one(pair_table(name, p, max_rows));
            }
        },
        n if withscores && (is_zset(n) || n == "HRANDFIELD") => {
            return match pairs(items) {
                Ok(p) => one(pair_table(name, p, max_rows)),
                Err(items) => one(list_table("value", items, 1, max_rows)),
            };
        },
        "SCAN" | "SSCAN" | "HSCAN" | "ZSCAN" => return scan_reply(name, words, items, max_rows),
        "XRANGE" | "XREVRANGE" | "XCLAIM" => return one(cap(entries(items, &[]), max_rows)),
        "XREAD" | "XREADGROUP" => {
            let streams = items
                .into_iter()
                .filter_map(|s| match s {
                    R::Array(mut a) if a.len() == 2 => {
                        let entries = a.pop().unwrap_or(R::Nil);
                        Some((a.pop().unwrap_or(R::Nil), entries))
                    },
                    _ => None,
                })
                .collect();
            return one(cap(xread(streams), max_rows));
        },
        "COMMAND DOCS" => {
            return match pairs(items) {
                Ok(p) => one(cap(records(p.into_iter().map(|(k, v)| (Some(k), v)).collect()), max_rows)),
                Err(items) => one(list_table("value", items, 1, max_rows)),
            };
        },
        "XINFO GROUPS" | "XINFO CONSUMERS" | "ACL LOG" | "MODULE LIST" | "FUNCTION LIST" | "CLUSTER LINKS" => {
            return one(cap(records(items.into_iter().map(|i| (None, i)).collect()), max_rows));
        },
        "SLOWLOG GET" => return one(cap(slowlog(items), max_rows)),
        "CLUSTER SLOTS" => return one(cap(crate::drivers::redis::cluster::slots_table(items), max_rows)),
        "CLUSTER SHARDS" => return one(cap(crate::drivers::redis::cluster::shards_table(items), max_rows)),
        "MGET" | "HMGET" | "SMISMEMBER" => {
            let skip = if name == "MGET" { 1 } else { 2 };
            let (kc, vc) = match name {
                "MGET" => ("key", "value"),
                "HMGET" => ("field", "value"),
                _ => ("member", "is member"),
            };
            let mut t = Table::new([kc, vc]);
            for (arg, v) in words.iter().skip(skip).zip(items) {
                t.push(vec![Value::text(arg.as_str()), value(v)]);
            }
            return one(cap(t, max_rows));
        },
        "LRANGE" => {
            let start = words.get(2).and_then(|s| s.parse::<i64>().ok()).filter(|s| *s >= 0);
            if let Some(start) = start {
                return one(list_table("value", items, start, max_rows).renamed(0, "index"));
            }
        },
        _ => {},
    }
    // Arrays of maps (RESP3 records), else a list.
    if items.iter().all(|i| matches!(i, R::Map(_))) {
        return one(cap(records(items.into_iter().map(|i| (None, i)).collect()), max_rows));
    }
    let column = match name {
        "KEYS" => "key",
        "SMEMBERS" | "SINTER" | "SUNION" | "SDIFF" | "SRANDMEMBER" | "SPOP" | "ZRANGE" | "ZREVRANGE"
        | "ZRANGEBYSCORE" | "ZREVRANGEBYSCORE" | "ZRANGEBYLEX" | "ZREVRANGEBYLEX" | "ZRANDMEMBER" => "member",
        "HKEYS" => "field",
        "PUBSUB CHANNELS" | "PUBSUB SHARDCHANNELS" => "channel",
        _ => "value",
    };
    one(list_table(column, items, 1, max_rows))
}

/// Rename a column (builder style).
trait Renamed {
    fn renamed(self, i: usize, name: &str) -> Self;
}

impl Renamed for Table {
    fn renamed(mut self, i: usize, name: &str) -> Self {
        if let Some(c) = self.columns.get_mut(i) {
            c.name = name.to_owned();
        }
        self
    }
}

/// A list as `#`/`column`, numbered from `first`.
fn list_table(column: &str, items: Vec<R>, first: i64, max_rows: usize) -> Table {
    let truncated = items.len() > max_rows;
    let mut t = Table::new(["#", column]);
    for (i, item) in items.into_iter().take(max_rows).enumerate() {
        t.push(vec![Value::Int(first + i as i64), value(item)]);
    }
    t.truncated = truncated;
    t
}

/// `SCAN`-like replies: the next cursor as a notice, the items as a table.
fn scan_reply(name: &str, words: &[String], mut items: Vec<R>, max_rows: usize) -> Vec<Output> {
    if items.len() != 2 {
        return vec![list_table("value", items, 1, max_rows).into()];
    }
    let page = items.pop().unwrap_or(R::Nil);
    let cursor = items.pop().as_ref().and_then(text).unwrap_or_default();
    let page = match page {
        R::Array(p) | R::Set(p) => p,
        other => vec![other],
    };
    let novalues = commands::has_flag(words, "NOVALUES");
    let table = match name {
        "HSCAN" | "ZSCAN" if !novalues => match pairs(page) {
            Ok(p) => pair_table(name, p, max_rows),
            Err(page) => list_table("value", page, 1, max_rows),
        },
        "SCAN" => list_table("key", page, 1, max_rows),
        "HSCAN" => list_table("field", page, 1, max_rows),
        _ => list_table("member", page, 1, max_rows),
    };
    let next = if cursor == "0" { "cursor 0: scan complete".to_owned() } else { format!("next cursor: {cursor}") };
    vec![Output::notice(next), table.into()]
}

/// Stream entries (`[id, [field, value, …]]`) as `id` plus one column per
/// field (a single `fields` column past 32 distinct fields). `lead` columns
/// come first, with their values for every row.
fn entries(items: Vec<R>, lead: &[(&str, Value)]) -> Table {
    let rows: Vec<Entry> = items
        .into_iter()
        .map(|e| match e {
            R::Array(mut a) if a.len() == 2 => {
                let fields = a.pop().unwrap_or(R::Nil);
                let id = value(a.pop().unwrap_or(R::Nil));
                let fields = match fields {
                    R::Array(f) => pairs(f).ok(),
                    R::Map(m) => Some(m),
                    _ => None,
                };
                (id, fields)
            },
            other => (value(other), None),
        })
        .collect();
    entry_rows(rows, lead)
}

/// A stream entry: its id and fields (`None` for a deleted entry).
type Entry = (Value, Option<Vec<(R, R)>>);

fn entry_rows(rows: Vec<Entry>, lead: &[(&str, Value)]) -> Table {
    let mut names: Vec<String> = Vec::new();
    for (_, fields) in &rows {
        for (k, _) in fields.iter().flatten() {
            let k = text(k).unwrap_or_default();
            if !names.contains(&k) {
                names.push(k);
            }
        }
    }
    let wide = names.len() <= 32;
    let mut columns: Vec<String> = lead.iter().map(|(c, _)| (*c).to_owned()).collect();
    columns.push("id".to_owned());
    if wide {
        columns.extend(names.iter().cloned());
    } else {
        columns.push("fields".to_owned());
    }
    let mut t = Table::new(columns);
    for (id, fields) in rows {
        let mut row: Vec<Value> = lead.iter().map(|(_, v)| v.clone()).collect();
        row.push(id);
        let fields = fields.unwrap_or_default();
        if wide {
            let mut cells = vec![Value::Null; names.len()];
            for (k, v) in fields {
                let k = text(&k).unwrap_or_default();
                if let Some(i) = names.iter().position(|n| *n == k) {
                    cells[i] = value(v);
                }
            }
            row.extend(cells);
        } else {
            row.push(Value::Map(fields.into_iter().map(|(k, v)| (value(k), value(v))).collect()));
        }
        t.push(row);
    }
    t
}

/// `XREAD`: every stream's entries, with a `stream` column.
fn xread(streams: Vec<(R, R)>) -> Table {
    let mut all: Option<Table> = None;
    for (name, entries_) in streams {
        let name = value(name);
        let items = match entries_ {
            R::Array(items) => items,
            _ => Vec::new(),
        };
        let t = entries(items, &[("stream", name)]);
        all = Some(match all {
            None => t,
            Some(acc) => merge(acc, t),
        });
    }
    all.unwrap_or_else(|| Table::new(["stream", "id"]))
}

/// Two tables' rows under the union of their columns.
fn merge(a: Table, b: Table) -> Table {
    let mut columns: Vec<String> = a.columns.iter().map(|c| c.name.clone()).collect();
    for c in &b.columns {
        if !columns.contains(&c.name) {
            columns.push(c.name.clone());
        }
    }
    let mut t = Table::new(columns.clone());
    for src in [a, b] {
        let names: Vec<String> = src.columns.iter().map(|c| c.name.clone()).collect();
        for row in src.rows {
            let mut out = vec![Value::Null; columns.len()];
            for (name, v) in names.iter().zip(row) {
                if let Some(i) = columns.iter().position(|c| c == name) {
                    out[i] = v;
                }
            }
            t.push(out);
        }
    }
    t
}

/// A record: its name (a map's key) and named fields.
type Record = (Option<Value>, Vec<(String, R)>);

/// Records (maps, or flat field/value arrays) as rows under the union of
/// their fields; `name` (a map's key) first when given.
fn records(items: Vec<(Option<R>, R)>) -> Table {
    let named = items.iter().any(|(n, _)| n.is_some());
    let rows: Vec<Record> = items
        .into_iter()
        .map(|(n, item)| {
            let fields = match item {
                R::Map(m) => m,
                R::Array(a) => pairs(a).unwrap_or_default(),
                other => vec![(R::SimpleString("value".into()), other)],
            };
            (n.map(value), fields.into_iter().map(|(k, v)| (text(&k).unwrap_or_default(), v)).collect())
        })
        .collect();
    let mut names: Vec<String> = Vec::new();
    for (_, fields) in &rows {
        for (k, _) in fields {
            if !names.contains(k) {
                names.push(k.clone());
            }
        }
    }
    let mut columns = Vec::new();
    if named {
        columns.push("name".to_owned());
    }
    columns.extend(names.iter().cloned());
    let mut t = Table::new(columns);
    for (n, fields) in rows {
        let mut row = Vec::new();
        if named {
            row.push(n.unwrap_or(Value::Null));
        }
        let mut cells = vec![Value::Null; names.len()];
        for (k, v) in fields {
            if let Some(i) = names.iter().position(|x| *x == k) {
                cells[i] = value(v);
            }
        }
        row.extend(cells);
        t.push(row);
    }
    t
}

/// `SLOWLOG GET`: id, time, duration, command, client, client name.
fn slowlog(items: Vec<R>) -> Table {
    let mut t = Table::new(["id", "time", "duration (µs)", "command", "client", "name"]);
    for item in items {
        let R::Array(f) = item else { continue };
        let mut f = f.into_iter();
        let id = f.next().map_or(Value::Null, value);
        let time = f.next().map_or(Value::Null, value);
        let duration = f.next().map_or(Value::Null, value);
        let command = match f.next() {
            Some(R::Array(args)) => Value::Text(
                args.iter().map(|a| commands::quote(&text(a).unwrap_or_default())).collect::<Vec<_>>().join(" "),
            ),
            other => other.map_or(Value::Null, value),
        };
        let client = f.next().map_or(Value::Null, value);
        let name = f.next().map_or(Value::Null, value);
        t.push(vec![id, time, duration, command, client, name]);
    }
    t
}

#[cfg(test)]
mod tests {
    use crate::core::split::words;

    use super::*;

    fn bulk(s: &str) -> R {
        R::BulkString(s.as_bytes().to_vec())
    }

    fn run(cmd: &str, reply: R) -> Vec<Output> {
        render(&words(cmd).unwrap(), reply, 1000).unwrap()
    }

    fn table(out: &[Output]) -> &Table {
        out.iter()
            .find_map(|o| match o {
                Output::Table(t) => Some(t),
                _ => None,
            })
            .expect("a table")
    }

    fn columns(t: &Table) -> Vec<&str> {
        t.columns.iter().map(|c| c.name.as_str()).collect()
    }

    #[test]
    fn scalars() {
        assert_eq!(run("SET k v", R::Okay), vec![Output::status("OK")]);
        assert_eq!(run("TYPE k", R::SimpleString("hash".into())), vec![Output::status("hash")]);
        assert_eq!(run("INCR k", R::Int(3)), vec![Output::status("(integer) 3")]);
        assert_eq!(run("GET k", R::Nil), vec![Output::status("(nil)")]);
        assert_eq!(run("ZSCORE k m", R::Double(1.5)), vec![Output::status("(double) 1.5")]);
        let out = run("GET k", bulk("hello"));
        assert_eq!(table(&out).rows, vec![vec![Value::text("hello")]]);
        assert_eq!(columns(table(&out)), vec!["value"]);
        let out = run("GET k", R::BulkString(vec![0xff, 0]));
        assert_eq!(table(&out).rows[0][0], Value::Bytes(vec![0xff, 0]));
    }

    #[test]
    fn text_and_json() {
        assert_eq!(run("INFO", bulk("# Server\r\nredis_version:7")), vec![Output::text("# Server\r\nredis_version:7")]);
        assert_eq!(run("INFO server", bulk("x")), vec![Output::text("x")]);
        let out = run("GET doc", bulk(r#"{"a":[1,2]}"#));
        assert_eq!(out, vec![Output::text_as("{\n  \"a\": [\n    1,\n    2\n  ]\n}", "json")]);
        assert_eq!(run("GET k", bulk("a\nb")), vec![Output::text("a\nb")]);
        // Not JSON after all.
        assert!(matches!(&run("GET k", bulk("{nope"))[0], Output::Table(_)));
    }

    #[test]
    fn errors() {
        let e = redis::parse_redis_value(b"-WRONGTYPE Operation against a key\r\n").unwrap();
        assert!(matches!(e, R::ServerError(_)));
        let err = render(&words("GET k").unwrap(), e, 10).unwrap_err();
        assert_eq!(err.to_string(), "WRONGTYPE Operation against a key");
    }

    #[test]
    fn pairs_get_columns() {
        let out = run("HGETALL h", R::Array(vec![bulk("f1"), bulk("v1"), bulk("f2"), bulk("v2")]));
        let t = table(&out);
        assert_eq!(columns(t), vec!["field", "value"]);
        assert_eq!(t.rows[1], vec![Value::text("f2"), Value::text("v2")]);
        // RESP3 map.
        let out = run("CONFIG GET maxmemory", R::Map(vec![(bulk("maxmemory"), bulk("0"))]));
        assert_eq!(columns(table(&out)), vec!["parameter", "value"]);

        let out = run("ZRANGE z 0 -1 WITHSCORES", R::Array(vec![bulk("a"), bulk("1"), bulk("b"), bulk("2.5")]));
        let t = table(&out);
        assert_eq!(columns(t), vec!["member", "score"]);
        assert_eq!(t.rows[1], vec![Value::text("b"), Value::Float(2.5)]);
        // RESP3: nested pairs with doubles.
        let out = run(
            "zrange z 0 -1 withscores",
            R::Array(vec![R::Array(vec![bulk("a"), R::Double(1.0)]), R::Array(vec![bulk("b"), R::Double(2.0)])]),
        );
        assert_eq!(table(&out).rows[0], vec![Value::text("a"), Value::Float(1.0)]);
        // Without scores: a member list.
        let out = run("ZRANGE z 0 -1", R::Array(vec![bulk("a"), bulk("b")]));
        assert_eq!(columns(table(&out)), vec!["#", "member"]);
    }

    #[test]
    fn lists_and_truncation() {
        let items: Vec<R> = (0..10).map(|i| bulk(&i.to_string())).collect();
        let out = render(&words("LRANGE l 5 -1").unwrap(), R::Array(items.clone()), 3).unwrap();
        let t = table(&out);
        assert_eq!(columns(t), vec!["index", "value"]);
        assert_eq!(t.rows.len(), 3);
        assert!(t.truncated);
        assert_eq!(t.rows[0], vec![Value::Int(5), Value::text("0")]);
        let out = run("KEYS *", R::Array(items));
        assert_eq!(columns(table(&out)), vec!["#", "key"]);
        assert_eq!(run("KEYS nothing*", R::Array(vec![])), vec![Output::status("(empty array)")]);
        let out = run("MGET a b", R::Array(vec![bulk("1"), R::Nil]));
        assert_eq!(table(&out).rows[1], vec![Value::text("b"), Value::Null]);
    }

    #[test]
    fn scans() {
        let out =
            run("SCAN 0 MATCH user:*", R::Array(vec![bulk("17"), R::Array(vec![bulk("user:1"), bulk("user:2")])]));
        assert_eq!(out[0], Output::notice("next cursor: 17"));
        assert_eq!(columns(table(&out)), vec!["#", "key"]);
        let out = run("HSCAN h 0", R::Array(vec![bulk("0"), R::Array(vec![bulk("f"), bulk("v")])]));
        assert_eq!(table(&out).rows, vec![vec![Value::text("f"), Value::text("v")]]);
    }

    #[test]
    fn streams() {
        let entry = |id: &str, f: &[(&str, &str)]| {
            R::Array(vec![bulk(id), R::Array(f.iter().flat_map(|(k, v)| [bulk(k), bulk(v)]).collect())])
        };
        let out = run("XRANGE s - +", R::Array(vec![entry("1-0", &[("a", "1")]), entry("2-0", &[("b", "2")])]));
        let t = table(&out);
        assert_eq!(columns(t), vec!["id", "a", "b"]);
        assert_eq!(t.rows[1], vec![Value::text("2-0"), Value::Null, Value::text("2")]);
        let reply = R::Array(vec![R::Array(vec![bulk("s"), R::Array(vec![entry("1-0", &[("a", "1")])])])]);
        let t = run("XREAD STREAMS s 0", reply);
        assert_eq!(columns(table(&t)), vec!["stream", "id", "a"]);
        // RESP3 map of streams.
        let reply = R::Map(vec![(bulk("s"), R::Array(vec![entry("1-0", &[("a", "1")])]))]);
        assert_eq!(table(&run("XREAD STREAMS s 0", reply)).rows[0][0], Value::text("s"));
    }

    #[test]
    fn records_and_reports() {
        let group = |n: &str| R::Array(vec![bulk("name"), bulk(n), bulk("consumers"), R::Int(1)]);
        let out = run("XINFO GROUPS s", R::Array(vec![group("g1"), group("g2")]));
        let t = table(&out);
        assert_eq!(columns(t), vec!["name", "consumers"]);
        assert_eq!(t.rows[1], vec![Value::text("g2"), Value::Int(1)]);
        let out = run("CLIENT LIST", bulk("id=3 addr=127.0.0.1:1 name=\nid=4 addr=127.0.0.1:2 name=x\n"));
        let t = table(&out);
        assert_eq!(columns(t), vec!["id", "addr", "name"]);
        assert_eq!(t.rows[1][2], Value::text("x"));
        let out = run("CLUSTER INFO", bulk("cluster_state:ok\r\ncluster_known_nodes:6\r\n"));
        assert_eq!(table(&out).rows[1], vec![Value::text("cluster_known_nodes"), Value::text("6")]);
    }
}
