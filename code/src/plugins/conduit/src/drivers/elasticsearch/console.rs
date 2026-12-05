//! Kibana Dev Tools console requests: `METHOD /path?query` on the first
//! line, an optional JSON body on the following ones (several JSON values,
//! one per line, for `_bulk` and `_msearch`).

use crate::core::{Error, Result};
use serde_json::Value as Json;

/// The methods a request may use.
pub(crate) const METHODS: &[&str] = &["GET", "POST", "PUT", "DELETE", "HEAD", "PATCH"];

/// A parsed console request.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Request {
    /// Uppercase (`"GET"`).
    pub method: String,
    /// The path without its query, with a leading `/` (`"/logs/_search"`).
    pub path: String,
    /// The query parameters, in order, as written (not decoded).
    pub query: Vec<(String, String)>,
    pub body: Body,
}

/// A request's body.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Body {
    None,
    /// One JSON document.
    Json(Json),
    /// Newline-delimited JSON (`_bulk`, `_msearch`): each value on its own
    /// line.
    NdJson(Vec<Json>),
}

impl Request {
    /// Whether the endpoint is a `_cat` API.
    pub(crate) fn is_cat(&self) -> bool {
        self.path.trim_start_matches('/').starts_with("_cat")
    }

    /// The last value of query parameter `key`.
    pub(crate) fn param(&self, key: &str) -> Option<&str> {
        self.query.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// The path and query as sent (`/_cat/indices?format=json`).
    pub(crate) fn target(&self) -> String {
        if self.query.is_empty() {
            return self.path.clone();
        }
        let query: Vec<String> =
            self.query.iter().map(|(k, v)| if v.is_empty() { k.clone() } else { format!("{k}={v}") }).collect();
        format!("{}?{}", self.path, query.join("&"))
    }

    /// The body as sent, with its content type.
    pub(crate) fn body_bytes(&self) -> Option<(String, &'static str)> {
        match &self.body {
            Body::None => None,
            Body::Json(j) => Some((j.to_string(), "application/json")),
            Body::NdJson(lines) => {
                let mut out = String::new();
                for l in lines {
                    out.push_str(&l.to_string());
                    out.push('\n');
                }
                Some((out, "application/x-ndjson"))
            },
        }
    }
}

/// The endpoints whose body is newline-delimited JSON.
fn wants_ndjson(path: &str) -> bool {
    let p = path.trim_end_matches('/');
    ["/_bulk", "/_msearch", "/_msearch/template"].iter().any(|end| p.ends_with(end))
}

/// Parse one request.
pub(crate) fn parse(src: &str) -> Result<Request> {
    let src = src.trim_start();
    let (first, rest) = src.split_once('\n').unwrap_or((src, ""));
    let mut words = first.split_whitespace();
    let Some(head) = words.next() else {
        return Err(Error::parse("empty request; usage: GET /index/_search (then an optional JSON body)"));
    };
    let (method, target) = if METHODS.iter().any(|m| m.eq_ignore_ascii_case(head)) {
        let target = words.next().ok_or_else(|| {
            Error::parse(format!("{head}: missing the path; usage: {} /index/_search", head.to_uppercase()))
        })?;
        (head.to_uppercase(), target)
    } else if head.chars().all(|c| c.is_ascii_alphabetic()) && words.clone().next().is_some() {
        return Err(Error::parse(format!("unknown method {head:?}; expected one of {}", METHODS.join(", "))));
    } else {
        // A path on its own: `GET`.
        ("GET".to_owned(), head)
    };
    if let Some(extra) = words.next() {
        return Err(Error::parse(format!("unexpected {extra:?} after the path (the body goes on the next lines)")));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = if path.starts_with('/') { path.to_owned() } else { format!("/{path}") };
    let query = query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) => (k.to_owned(), v.to_owned()),
            None => (kv.to_owned(), String::new()),
        })
        .collect();
    let body = parse_body(rest, &path)?;
    Ok(Request { method, path, query, body })
}

fn parse_body(text: &str, path: &str) -> Result<Body> {
    if text.trim().is_empty() {
        return Ok(Body::None);
    }
    let text = triple_quotes(text)?;
    let mut values = Vec::new();
    for v in serde_json::Deserializer::from_str(&text).into_iter::<Json>() {
        values.push(v.map_err(|e| {
            Error::parse(format!("invalid JSON body (line {} of the body, column {}): {e}", e.line(), e.column()))
        })?);
    }
    Ok(match values.len() {
        1 if !wants_ndjson(path) => Body::Json(values.remove(0)),
        _ => Body::NdJson(values),
    })
}

/// Kibana's `"""…"""` strings (scripts, queries spanning lines) as JSON
/// strings.
fn triple_quotes(text: &str) -> Result<String> {
    if !text.contains("\"\"\"") {
        return Ok(text.to_owned());
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("\"\"\"") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        let end = after.find("\"\"\"").ok_or_else(|| Error::parse("unclosed \"\"\" string in the body"))?;
        out.push_str(&Json::String(after[..end].to_owned()).to_string());
        rest = &after[end + 3..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn method_path_query() {
        let r = parse("get logs/_search?q=a:b&pretty").unwrap();
        assert_eq!(r.method, "GET");
        assert_eq!(r.path, "/logs/_search");
        assert_eq!(r.query, vec![("q".into(), "a:b".into()), ("pretty".into(), String::new())]);
        assert_eq!(r.target(), "/logs/_search?q=a:b&pretty");
        assert_eq!(r.body, Body::None);
        assert_eq!(parse("_cat/indices").unwrap().method, "GET");
        assert!(parse("_cat/indices").unwrap().is_cat());
        assert_eq!(parse("DELETE /x").unwrap().method, "DELETE");
    }

    #[test]
    fn json_body() {
        let r = parse("POST /logs/_search\n{\n  \"size\": 5,\n  \"query\": {\"match_all\": {}}\n}").unwrap();
        assert_eq!(r.body, Body::Json(json!({"size": 5, "query": {"match_all": {}}})));
        assert_eq!(r.body_bytes().unwrap().1, "application/json");
    }

    #[test]
    fn ndjson_body() {
        let src = "POST _bulk\n{\"index\": {\"_index\": \"t\"}}\n{\"a\": 1}\n{\"delete\": {\"_index\": \"t\", \"_id\": \"1\"}}";
        let r = parse(src).unwrap();
        let Body::NdJson(lines) = &r.body else { panic!("{:?}", r.body) };
        assert_eq!(lines.len(), 3);
        let (bytes, ty) = r.body_bytes().unwrap();
        assert_eq!(ty, "application/x-ndjson");
        assert_eq!(bytes.lines().count(), 3);
        assert!(bytes.ends_with('\n'));
        // One action line alone is still NDJSON for _bulk.
        assert!(matches!(parse("POST /t/_bulk\n{\"delete\": {\"_id\": \"1\"}}").unwrap().body, Body::NdJson(_)));
        assert!(matches!(parse("GET _msearch\n{}\n{\"query\": {}}").unwrap().body, Body::NdJson(_)));
    }

    #[test]
    fn triple_quoted_strings() {
        let r = parse("POST /t/_update/1\n{\"script\": {\"source\": \"\"\"ctx._source.n += \"x\";\n\"\"\"}}").unwrap();
        assert_eq!(r.body, Body::Json(json!({"script": {"source": "ctx._source.n += \"x\";\n"}})));
    }

    #[test]
    fn errors() {
        assert!(parse("").unwrap_err().to_string().contains("usage"));
        assert!(parse("GET").unwrap_err().to_string().contains("missing the path"));
        assert!(parse("FETCH /x").unwrap_err().to_string().contains("unknown method"));
        assert!(parse("GET /x extra").unwrap_err().to_string().contains("next lines"));
        let e = parse("POST /x/_search\n{\"size\": }").unwrap_err().to_string();
        assert!(e.contains("invalid JSON body"), "{e}");
        assert!(parse("POST /x\n{\"a\": \"\"\"open}").is_err());
    }
}
