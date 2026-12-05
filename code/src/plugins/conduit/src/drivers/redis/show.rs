//! `show <key>`: a key's value whatever its type, with its length and TTL.

use std::collections::HashSet;

use crate::core::{Output, Result};
use redis::Value as R;

use crate::drivers::redis::{conn::Conn, reply};

/// How much of a string `show` reads.
const STRING_BYTES: i64 = 1 << 20;

/// `ttl` (milliseconds, `PTTL`) for a title: `""`, `", ttl 1h2m3s"`.
fn ttl_text(ms: i64) -> String {
    if ms < 0 {
        return String::new();
    }
    let s = ms / 1000;
    let (h, m, sec) = (s / 3600, s / 60 % 60, s % 60);
    let t = match (h, m) {
        (0, 0) if s == 0 => format!("{ms}ms"),
        (0, 0) => format!("{sec}s"),
        (0, _) => format!("{m}m{sec}s"),
        _ => format!("{h}h{m}m{sec}s"),
    };
    format!(", ttl {t}")
}

/// The key's type and `PTTL`.
pub async fn type_and_ttl(conn: &mut Conn, key: &str) -> Result<(String, i64)> {
    let mut pipe = redis::pipe();
    pipe.cmd("TYPE").arg(key).cmd("PTTL").arg(key);
    let (kind, ttl): (String, i64) = pipe.query_async(conn).await.map_err(crate::drivers::redis::error::query)?;
    Ok((kind, ttl))
}

fn int(v: &R) -> i64 {
    match v {
        R::Int(n) => *n,
        other => reply::text(other).and_then(|s| s.parse().ok()).unwrap_or(0),
    }
}

/// Collect a `*SCAN` (`HSCAN`, `SSCAN`) of `key` until `max` items.
async fn scan_all(conn: &mut Conn, cmd: &str, key: &str, max: usize) -> Result<(Vec<R>, bool)> {
    let mut items = Vec::new();
    let mut cursor = "0".to_owned();
    loop {
        let v = conn.query(redis::cmd(cmd).arg(key).arg(&cursor).arg("COUNT").arg(500)).await?;
        let R::Array(mut parts) = v else { break };
        let page = parts.pop().unwrap_or(R::Nil);
        cursor = parts.pop().as_ref().and_then(reply::text).unwrap_or_else(|| "0".to_owned());
        if let R::Array(page) | R::Set(page) = page {
            items.extend(page);
        }
        if items.len() >= max * if cmd == "HSCAN" { 2 } else { 1 } || cursor == "0" {
            break;
        }
    }
    Ok((items, cursor != "0"))
}

/// Show `key`: `GET`, `HGETALL` (or `HSCAN`), `LRANGE`, `SSCAN`, `ZRANGE …
/// WITHSCORES`, `XRANGE`, or `JSON.GET`, by its type; at most `max` rows.
pub async fn show(conn: &mut Conn, key: &str, max: usize) -> Result<Vec<Output>> {
    let (kind, ttl) = type_and_ttl(conn, key).await?;
    let ttl = ttl_text(ttl);
    let titled = |outs: Vec<Output>, title: String| -> Vec<Output> {
        outs.into_iter()
            .map(|o| match o {
                Output::Table(t) => Output::Table(t.titled(title.clone())),
                o => o,
            })
            .collect()
    };
    let words = |cmd: &str, rest: &[&str]| -> Vec<String> {
        std::iter::once(cmd.to_owned())
            .chain(std::iter::once(key.to_owned()))
            .chain(rest.iter().map(|s| (*s).to_owned()))
            .collect()
    };
    let out = match kind.as_str() {
        "none" => vec![Output::status(format!("(nil) no key {key:?}"))],
        "string" => {
            let len = int(&conn.query(redis::cmd("STRLEN").arg(key)).await?);
            let v = conn.query(redis::cmd("GETRANGE").arg(key).arg(0).arg(STRING_BYTES - 1)).await?;
            let mut out = reply::render(&words("GET", &[]), v, max)?;
            if len > STRING_BYTES {
                out.insert(0, Output::notice(format!("showing the first {STRING_BYTES} of {len} bytes")));
            }
            titled(out, format!("{key} (string, {len} bytes{ttl})"))
        },
        "list" => {
            let len = int(&conn.query(redis::cmd("LLEN").arg(key)).await?);
            let v = conn.query(redis::cmd("LRANGE").arg(key).arg(0).arg(max as i64 - 1)).await?;
            let mut out = reply::render(&words("LRANGE", &["0", "-1"]), v, max)?;
            mark(&mut out, len as usize > max);
            titled(out, format!("{key} (list, {len} items{ttl})"))
        },
        "hash" => {
            let len = int(&conn.query(redis::cmd("HLEN").arg(key)).await?);
            let (v, more) = if len as usize <= max {
                (conn.query(redis::cmd("HGETALL").arg(key)).await?, false)
            } else {
                let (items, _) = scan_all(conn, "HSCAN", key, max).await?;
                (R::Array(items), true)
            };
            let mut out = reply::render(&words("HGETALL", &[]), v, max)?;
            mark(&mut out, more);
            titled(out, format!("{key} (hash, {len} fields{ttl})"))
        },
        "set" => {
            let len = int(&conn.query(redis::cmd("SCARD").arg(key)).await?);
            let (items, _) = scan_all(conn, "SSCAN", key, max).await?;
            // SSCAN may return a member twice.
            let mut seen = HashSet::new();
            let mut members: Vec<R> =
                items.into_iter().filter(|m| seen.insert(reply::text(m).unwrap_or_default())).collect();
            members.sort_by_key(|m| reply::text(m).unwrap_or_default());
            let mut out = reply::render(&words("SMEMBERS", &[]), R::Array(members), max)?;
            mark(&mut out, len as usize > max);
            titled(out, format!("{key} (set, {len} members{ttl})"))
        },
        "zset" => {
            let len = int(&conn.query(redis::cmd("ZCARD").arg(key)).await?);
            let v = conn.query(redis::cmd("ZRANGE").arg(key).arg(0).arg(max as i64 - 1).arg("WITHSCORES")).await?;
            let mut out = reply::render(&words("ZRANGE", &["0", "-1", "WITHSCORES"]), v, max)?;
            mark(&mut out, len as usize > max);
            titled(out, format!("{key} (sorted set, {len} members{ttl})"))
        },
        "stream" => {
            let len = int(&conn.query(redis::cmd("XLEN").arg(key)).await?);
            let v = conn.query(redis::cmd("XRANGE").arg(key).arg("-").arg("+").arg("COUNT").arg(max)).await?;
            let mut out = reply::render(&words("XRANGE", &["-", "+"]), v, max)?;
            mark(&mut out, len as usize > max);
            titled(out, format!("{key} (stream, {len} entries{ttl})"))
        },
        "ReJSON-RL" => {
            let v = conn.query(redis::cmd("JSON.GET").arg(key)).await?;
            let text = reply::text(&v).unwrap_or_default();
            vec![match reply::json_pretty(&text) {
                Some(pretty) => Output::text_as(pretty, "json"),
                None => Output::text_as(text, "json"),
            }]
        },
        other => vec![Output::status(format!("{key} is a {other}: use its module's commands to read it"))],
    };
    Ok(out)
}

/// Mark the table of `out` truncated when `more`.
fn mark(out: &mut [Output], more: bool) {
    for o in out {
        if let Output::Table(t) = o {
            t.truncated |= more;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttl_titles() {
        assert_eq!(ttl_text(-1), "");
        assert_eq!(ttl_text(500), ", ttl 500ms");
        assert_eq!(ttl_text(42_000), ", ttl 42s");
        assert_eq!(ttl_text(3_723_000), ", ttl 1h2m3s");
    }
}
