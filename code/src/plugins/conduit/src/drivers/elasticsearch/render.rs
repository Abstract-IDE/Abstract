//! Responses as outputs: search hits and `_cat` listings as tables, bulk
//! results as a status (and the failed items), the rest as JSON.

use crate::core::{Error, Output, Table, Value};
use serde_json::{Map, Value as Json};

use crate::drivers::elasticsearch::ordered::Ordered;

/// The outputs of a successful (2xx, or 404 without an `error`) response.
pub(crate) fn response(status: u16, body: &str, cat: bool, max_rows: usize) -> Vec<Output> {
    let Ok(ordered) = Ordered::parse(body) else {
        return vec![if body.trim().is_empty() { Output::status(status_line(status)) } else { Output::text(body) }];
    };
    let json = ordered.to_json();
    let mut out = Vec::new();
    if status >= 300 {
        out.push(Output::notice(status_line(status)));
    }
    match &json {
        Json::Array(_) if cat => out.push(objects_table(ordered.as_array().unwrap_or_default(), max_rows).into()),
        Json::Object(o) if o.get("hits").and_then(|h| h.get("hits")).is_some_and(Json::is_array) => {
            search(o, &ordered, max_rows, None, &mut out);
        },
        Json::Object(o) if o.get("responses").is_some_and(Json::is_array) => {
            let ordered = ordered.get("responses").and_then(Ordered::as_array).unwrap_or_default();
            for (i, (r, ord)) in o["responses"].as_array().into_iter().flatten().zip(ordered).enumerate() {
                match r.as_object() {
                    Some(r) if r.contains_key("error") => {
                        out.push(Output::notice(format!("search {}: {}", i + 1, error_text(r.get("error")))));
                    },
                    Some(r) => search(r, ord, max_rows, Some(format!("search {}", i + 1)), &mut out),
                    None => {},
                }
            }
        },
        Json::Object(o) if o.contains_key("items") && o.contains_key("errors") => bulk(o, max_rows, &mut out),
        Json::Object(o) if is_doc_write(o) => {
            let s = |k: &str| o.get(k).and_then(Json::as_str).unwrap_or("?");
            let version = o.get("_version").map(|v| format!(" (version {v})")).unwrap_or_default();
            out.push(Output::status(format!("{} {}/{}{version}", s("result"), s("_index"), s("_id"))));
        },
        Json::Object(o) if o.len() <= 3 && o.get("acknowledged") == Some(&Json::Bool(true)) => {
            let index = o.get("index").and_then(Json::as_str).map(|i| format!(" ({i})")).unwrap_or_default();
            out.push(Output::status(format!("acknowledged{index}")));
        },
        _ => out.push(pretty(&json)),
    }
    out
}

/// A failed response as a query error: `404 index_not_found_exception: no
/// such index [x]`.
pub(crate) fn error(status: u16, body: &str) -> Error {
    match serde_json::from_str::<Json>(body) {
        Ok(j) if j.get("error").is_some() => Error::query(format!("{status} {}", error_text(j.get("error")))),
        _ if body.trim().is_empty() => Error::query(status_line(status)),
        _ => Error::query(format!("{status}: {}", body.trim())),
    }
}

/// Whether a failed response is an error to report (404s of document gets
/// and HEAD requests are answers, not errors).
pub(crate) fn is_error(status: u16, body: &str) -> bool {
    status >= 400 && (status != 404 || serde_json::from_str::<Json>(body).is_ok_and(|j| j.get("error").is_some()))
}

/// An `error` value as `type: reason` (with the root cause when it says
/// more).
fn error_text(e: Option<&Json>) -> String {
    let Some(e) = e else { return "unknown error".into() };
    if let Some(s) = e.as_str() {
        return s.to_owned();
    }
    let ty = e.get("type").and_then(Json::as_str).unwrap_or("error");
    let reason = e.get("reason").and_then(Json::as_str).unwrap_or("");
    let mut text = format!("{ty}: {reason}");
    let root = e.get("root_cause").and_then(|r| r.get(0));
    let caused = e.get("caused_by");
    for extra in [root, caused].into_iter().flatten() {
        if let Some(r) = extra.get("reason").and_then(Json::as_str)
            && !text.contains(r)
        {
            let t = extra.get("type").and_then(Json::as_str).unwrap_or("cause");
            text.push_str(&format!(" ({t}: {r})"));
        }
    }
    text
}

fn status_line(status: u16) -> String {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        404 => "Not Found",
        _ => "",
    };
    format!("{status} {reason}").trim_end().to_owned()
}

fn pretty(j: &Json) -> Output {
    Output::text_as(serde_json::to_string_pretty(j).unwrap_or_default(), "json")
}

fn is_doc_write(o: &Map<String, Json>) -> bool {
    o.contains_key("result") && o.contains_key("_id") && o.contains_key("_index") && !o.contains_key("_source")
}

/// A search response: the hits as a table, the totals as a notice, the
/// aggregations as JSON.
fn search(o: &Map<String, Json>, ordered: &Ordered, max_rows: usize, title: Option<String>, out: &mut Vec<Output>) {
    let hits = &o["hits"];
    let list = ordered.get("hits").and_then(|h| h.get("hits")).and_then(Ordered::as_array).unwrap_or_default();
    let total = match &hits["total"] {
        Json::Number(n) => Some(format!("{n}")),
        Json::Object(t) => t.get("value").map(|v| {
            let gte = t.get("relation").and_then(Json::as_str) == Some("gte");
            format!("{}{v}", if gte { "≥" } else { "" })
        }),
        _ => None,
    };
    let took = o.get("took").map(|t| format!(", took {t} ms")).unwrap_or_default();
    let timed_out = if o.get("timed_out") == Some(&Json::Bool(true)) { ", timed out" } else { "" };
    let prefix = title.as_ref().map(|t| format!("{t}: ")).unwrap_or_default();
    out.push(Output::notice(format!(
        "{prefix}{} hits{}{took}{timed_out}",
        total.unwrap_or_else(|| list.len().to_string()),
        if list.is_empty() { String::new() } else { format!(", {} shown", list.len().min(max_rows)) }
    )));
    if !list.is_empty() {
        let mut t = hits_table(list, max_rows);
        t.title = title.clone();
        out.push(t.into());
    }
    if let Some(aggs) = o.get("aggregations") {
        out.push(pretty(aggs));
    }
}

/// Hits as rows: `_index`, `_id`, `_score`, then the union of the
/// `_source` fields (and `fields`, when the search asked for them), in the
/// order the documents have them.
pub(crate) fn hits_table(hits: &[Ordered], max_rows: usize) -> Table {
    let mut names: Vec<&str> = vec!["_index", "_id", "_score"];
    let shown = &hits[..hits.len().min(max_rows)];
    for h in shown {
        for part in ["_source", "fields"] {
            for k in h.get(part).into_iter().flat_map(Ordered::keys) {
                if !names.contains(&k) {
                    names.push(k);
                }
            }
        }
    }
    let mut t = Table::new(names.iter().copied());
    for h in shown {
        let row = names
            .iter()
            .map(|&n| match n {
                "_index" | "_id" | "_score" if h.get(n).is_some() => cell(h.get(n)),
                _ => cell(h.get("_source").and_then(|s| s.get(n)).or_else(|| h.get("fields").and_then(|f| f.get(n)))),
            })
            .collect();
        t.push(row);
    }
    t.truncated = hits.len() > max_rows;
    t
}

/// An array of objects (a `_cat` listing) as a table: the union of their
/// keys, in first-seen order.
pub(crate) fn objects_table(rows: &[Ordered], max_rows: usize) -> Table {
    let mut names: Vec<&str> = Vec::new();
    for r in rows.iter().take(max_rows) {
        for k in r.keys() {
            if !names.contains(&k) {
                names.push(k);
            }
        }
    }
    let mut t = Table::new(names.iter().copied());
    for r in rows.iter().take(max_rows) {
        t.push(names.iter().map(|n| cell(r.get(n))).collect());
    }
    t.truncated = rows.len() > max_rows;
    t
}

/// A bulk response: a status line, and the failed items as a table.
fn bulk(o: &Map<String, Json>, max_rows: usize, out: &mut Vec<Output>) {
    let items = o["items"].as_array().map(Vec::as_slice).unwrap_or_default();
    let failed: Vec<(&str, &Json)> = items
        .iter()
        .filter_map(|i| i.as_object()?.iter().next())
        .filter(|(_, r)| r.get("error").is_some())
        .map(|(action, r)| (action.as_str(), r))
        .collect();
    let took = o.get("took").map(|t| format!(", took {t} ms")).unwrap_or_default();
    out.push(Output::status(format!("bulk: {} items, {} failed{took}", items.len(), failed.len())));
    if !failed.is_empty() {
        let mut t = Table::new(["action", "_index", "_id", "status", "error"]).titled("failed items");
        for (action, r) in failed.iter().take(max_rows) {
            t.push(vec![
                Value::text(*action),
                json_cell(r.get("_index")),
                json_cell(r.get("_id")),
                json_cell(r.get("status")),
                Value::text(error_text(r.get("error"))),
            ]);
        }
        t.truncated = failed.len() > max_rows;
        out.push(t.into());
    }
}

/// A JSON value as a cell (numbers that `_cat` sends as strings stay text).
fn cell(j: Option<&Ordered>) -> Value {
    j.map_or(Value::Null, |j| Value::from_json(j.to_json()))
}

fn json_cell(j: Option<&Json>) -> Value {
    j.map_or(Value::Null, |j| Value::from_json(j.clone()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn search_hits_table() {
        let body = r#"{
            "took": 3, "timed_out": false,
            "hits": {"total": {"value": 2, "relation": "eq"}, "max_score": 1.0, "hits": [
                {"_index": "t", "_id": "1", "_score": 1.0, "_source": {"z": 1, "n": {"x": true}}},
                {"_index": "t", "_id": "2", "_score": 0.5, "_source": {"b": "x"}}
            ]},
            "aggregations": {"by": {"buckets": []}}
        }"#;
        let out = response(200, body, false, 1000);
        assert_eq!(out[0], Output::notice("2 hits, 2 shown, took 3 ms"));
        let Output::Table(t) = &out[1] else { panic!("{out:?}") };
        let names: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["_index", "_id", "_score", "z", "n", "b"]);
        assert_eq!(t.rows[0][4], Value::Json(json!({"x": true})));
        assert_eq!(t.rows[1][3], Value::Null);
        assert!(matches!(&out[2], Output::Text { filetype: Some(f), .. } if f == "json"));
    }

    #[test]
    fn truncates_hits() {
        let hits: Vec<Ordered> = (0..5)
            .map(|i| Ordered::parse(&json!({"_index": "t", "_id": i.to_string(), "_source": {}}).to_string()).unwrap())
            .collect();
        let t = hits_table(&hits, 3);
        assert_eq!(t.rows.len(), 3);
        assert!(t.truncated);
    }

    #[test]
    fn cat_listing() {
        let body = r#"[{"index": "a", "docs.count": "3"}, {"index": "b", "health": "green"}]"#;
        let out = response(200, body, true, 1000);
        let Output::Table(t) = &out[0] else { panic!() };
        let names: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["index", "docs.count", "health"]);
        assert_eq!(t.rows[0][1], Value::text("3"));
    }

    #[test]
    fn writes_and_bulk() {
        let body = json!({"_index": "t", "_id": "1", "_version": 1, "result": "created"}).to_string();
        assert_eq!(response(201, &body, false, 10), vec![Output::status("created t/1 (version 1)")]);
        let body = json!({"took": 5, "errors": true, "items": [
            {"index": {"_index": "t", "_id": "1", "status": 201}},
            {"index": {"_index": "t", "_id": "2", "status": 400, "error": {"type": "mapper_parsing_exception", "reason": "bad"}}},
        ]})
        .to_string();
        let out = response(200, &body, false, 10);
        assert_eq!(out[0], Output::status("bulk: 2 items, 1 failed, took 5 ms"));
        let Output::Table(t) = &out[1] else { panic!() };
        assert_eq!(t.rows[0][4], Value::text("mapper_parsing_exception: bad"));
        assert_eq!(response(200, r#"{"acknowledged":true}"#, false, 10), vec![Output::status("acknowledged")]);
    }

    #[test]
    fn errors() {
        let body =
            json!({"error": {"root_cause": [{"type": "index_not_found_exception", "reason": "no such index [x]"}],
            "type": "index_not_found_exception", "reason": "no such index [x]"}, "status": 404})
            .to_string();
        assert!(is_error(404, &body));
        assert_eq!(error(404, &body).to_string(), "404 index_not_found_exception: no such index [x]");
        let not_found = json!({"_index": "t", "_id": "9", "found": false}).to_string();
        assert!(!is_error(404, &not_found));
        assert!(matches!(&response(404, &not_found, false, 10)[0], Output::Notice(n) if n == "404 Not Found"));
        assert!(!is_error(404, ""));
        assert_eq!(error(500, "boom").to_string(), "500: boom");
        let nested = json!({"error": {"type": "search_phase_execution_exception", "reason": "all shards failed",
            "caused_by": {"type": "illegal_argument_exception", "reason": "bad field"}}})
        .to_string();
        assert!(error(400, &nested).to_string().contains("(illegal_argument_exception: bad field)"));
    }

    #[test]
    fn plain_text_and_msearch() {
        assert_eq!(response(200, "green 1 2\n", true, 10), vec![Output::text("green 1 2\n")]);
        let body = json!({"responses": [
            {"took": 1, "hits": {"total": {"value": 0, "relation": "eq"}, "hits": []}},
            {"error": {"type": "x", "reason": "y"}, "status": 400},
        ]})
        .to_string();
        let out = response(200, &body, false, 10);
        assert_eq!(out, vec![Output::notice("search 1: 0 hits, took 1 ms"), Output::notice("search 2: x: y")]);
    }
}
