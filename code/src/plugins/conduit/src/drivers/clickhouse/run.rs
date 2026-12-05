//! Reading a query's response: rows as they stream in, or text, or nothing.

use reqwest::Response;
use serde_json::Value as J;

use crate::core::{Column, Error, Result, Table, Value};
use crate::drivers::clickhouse::{client::FORMAT, types};

/// What a response held.
#[derive(Debug, PartialEq)]
pub enum Body {
    /// Rows, in the driver's format.
    Table(Table),
    /// Output in a format the statement asked for itself (`FORMAT Pretty`),
    /// with that format's name.
    Text { text: String, format: String },
    /// Nothing: a statement that returns no rows.
    Empty,
}

/// Read `response`: a table of at most `max_rows` rows (the response is
/// dropped there, which cancels the query), the text of another format, or
/// nothing.
pub async fn read(response: Response, max_rows: usize) -> Result<Body> {
    let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let format = header("X-ClickHouse-Format");
    let tag = header("X-ClickHouse-Exception-Tag");
    let mut lines = Lines { response, buf: Vec::new(), eof: false, tag };
    match format {
        Some(f) if f != FORMAT => {
            let text = lines.rest().await?;
            Ok(if text.is_empty() { Body::Empty } else { Body::Text { text, format: f } })
        },
        _ => table(&mut lines, max_rows).await,
    }
}

/// `"3 rows written"` from the `X-ClickHouse-Summary` header, `"OK"` when
/// nothing was written.
pub fn status(summary: Option<&str>) -> String {
    let written = summary
        .and_then(|s| serde_json::from_str::<J>(s).ok())
        .and_then(|j| match j.get("written_rows")? {
            J::String(s) => s.parse::<u64>().ok(),
            J::Number(n) => n.as_u64(),
            _ => None,
        })
        .unwrap_or(0);
    match written {
        0 => "OK".to_owned(),
        1 => "1 row written".to_owned(),
        n => format!("{n} rows written"),
    }
}

async fn table(lines: &mut Lines, max_rows: usize) -> Result<Body> {
    let Some(names) = lines.next().await? else { return Ok(Body::Empty) };
    let names = header(&names)?;
    let types = match lines.next().await? {
        Some(line) => header(&line)?,
        None => return Err(exception(&names.join(""), lines).await),
    };
    let mut table = Table::new(names.iter().zip(&types).map(|(n, t)| Column::typed(n, t)));
    while let Some(line) = lines.next().await? {
        let cells = match serde_json::from_slice::<J>(&line) {
            Ok(J::Array(cells)) => cells,
            _ => return Err(exception(&String::from_utf8_lossy(&line), lines).await),
        };
        if table.rows.len() >= max_rows {
            table.truncated = true;
            break;
        }
        table.push(cells.into_iter().zip(&types).map(|(v, t)| types::value(t, v)).collect::<Vec<Value>>());
    }
    Ok(Body::Table(table))
}

/// A names or types line: a JSON array of strings. Anything else is an
/// error the server wrote instead.
fn header(line: &[u8]) -> Result<Vec<String>> {
    match serde_json::from_slice::<Vec<String>>(line) {
        Ok(names) => Ok(names),
        Err(_) => Err(Error::Query(String::from_utf8_lossy(line).trim().to_owned())),
    }
}

/// An error the server wrote into the body after the rows had started (the
/// status was already sent): `first` and whatever follows it.
async fn exception(first: &str, lines: &mut Lines) -> Error {
    // The server may cut the body short after it: keep what arrived.
    let rest = lines.rest().await.unwrap_or_else(|_| String::from_utf8_lossy(&lines.buf).into_owned());
    // Some formats wrap it as `{"exception": "…"}`.
    if let Ok(J::Object(o)) = serde_json::from_str::<J>(first)
        && let Some(J::String(e)) = o.get("exception")
    {
        return Error::Query(e.trim().to_owned());
    }
    Error::Query(clean_exception(&format!("{first}\n{rest}"), lines.tag.as_deref()))
}

/// The message out of an exception block: newer servers frame it with
/// `__exception__` lines, the `X-ClickHouse-Exception-Tag` and a length.
fn clean_exception(text: &str, tag: Option<&str>) -> String {
    let framing = |l: &str| {
        l == "__exception__"
            || tag.is_some_and(|t| l == t || l.strip_suffix(t).is_some_and(|n| n.trim().parse::<u64>().is_ok()))
    };
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !framing(l)).collect::<Vec<_>>().join("\n")
}

/// The response body, a line at a time.
struct Lines {
    response: Response,
    buf: Vec<u8>,
    eof: bool,
    /// The tag framing a mid-stream exception (`X-ClickHouse-Exception-Tag`).
    tag: Option<String>,
}

impl Lines {
    /// The next non-empty line, without its newline.
    async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            if let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).take(i).collect();
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                return Ok(Some(line));
            }
            if self.eof {
                let line = std::mem::take(&mut self.buf);
                return Ok((!line.iter().all(u8::is_ascii_whitespace)).then_some(line));
            }
            match self.response.chunk().await.map_err(crate::drivers::clickhouse::client::transport)? {
                Some(chunk) => self.buf.extend_from_slice(&chunk),
                None => self.eof = true,
            }
        }
    }

    /// Everything left, as text (what arrived stays in `buf` on an error).
    async fn rest(&mut self) -> Result<String> {
        while !self.eof {
            match self.response.chunk().await.map_err(crate::drivers::clickhouse::client::transport)? {
                Some(chunk) => self.buf.extend_from_slice(&chunk),
                None => self.eof = true,
            }
        }
        Ok(String::from_utf8_lossy(&std::mem::take(&mut self.buf)).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses() {
        assert_eq!(status(Some(r#"{"read_rows":"0","written_rows":"3"}"#)), "3 rows written");
        assert_eq!(status(Some(r#"{"written_rows":"1"}"#)), "1 row written");
        assert_eq!(status(Some(r#"{"written_rows":"0"}"#)), "OK");
        assert_eq!(status(None), "OK");
    }

    #[test]
    fn exceptions() {
        let body = "__exception__\r\ntagx\r\nCode: 395. DB::Exception: boom\r\n\r\n42 tagx\r\n__exception__\r\n";
        assert_eq!(clean_exception(body, Some("tagx")), "Code: 395. DB::Exception: boom");
        assert_eq!(clean_exception("Code: 1. DB::Exception: x\n", None), "Code: 1. DB::Exception: x");
    }

    #[test]
    fn headers() {
        assert_eq!(header(br#"["a","b"]"#).unwrap(), ["a", "b"]);
        let e = header(b"Code: 60. DB::Exception: nope").unwrap_err();
        assert_eq!(e.to_string(), "Code: 60. DB::Exception: nope");
    }
}
