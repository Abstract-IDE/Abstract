//! Against a real cluster: set `CONDUIT_TEST_ELASTICSEARCH_URL` (or
//! `CONDUIT_TEST_OPENSEARCH_URL`), e.g. `es://localhost:9200`; skipped when
//! unset. Uses (and deletes) the indices `conduit-test*`.
#![cfg(feature = "elasticsearch")]

use std::sync::{Arc, Mutex};

use abstract_conduit::core::{ConnUrl, Driver, Error, Exec, NodeKind, Output, Sink, Table, Value};
use abstract_conduit::drivers::elasticsearch::DRIVER;

fn url() -> Option<String> {
    std::env::var("CONDUIT_TEST_ELASTICSEARCH_URL")
        .or_else(|_| std::env::var("CONDUIT_TEST_OPENSEARCH_URL"))
        .ok()
}

async fn run(d: &dyn Driver, stmt: &str, max_rows: usize) -> Result<Vec<Output>, Error> {
    let (sink, kept): (Sink, Arc<Mutex<Vec<Output>>>) = Sink::collect();
    d.execute(stmt, &Exec { sink, max_rows }).await?;
    let out = kept.lock().unwrap().clone();
    Ok(out)
}

async fn ok(d: &dyn Driver, stmt: &str) -> Vec<Output> {
    run(d, stmt, 1000).await.unwrap_or_else(|e| panic!("{stmt}: {e}"))
}

fn table(out: &[Output]) -> &Table {
    out.iter()
        .find_map(|o| if let Output::Table(t) = o { Some(t) } else { None })
        .unwrap_or_else(|| panic!("no table: {out:?}"))
}

fn column<'a>(t: &'a Table, name: &str) -> Vec<&'a Value> {
    let i = t.columns.iter().position(|c| c.name == name).unwrap_or_else(|| panic!("no column {name}"));
    t.rows.iter().map(|r| &r[i]).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn search_end_to_end() {
    let Some(url) = url() else {
        eprintln!("CONDUIT_TEST_ELASTICSEARCH_URL is unset: skipping");
        return;
    };
    let d = (DRIVER.connect)(ConnUrl::parse(&url).unwrap()).await.unwrap();
    let d = d.as_ref();
    let _ = run(d, "DELETE /conduit-test*", 10).await;

    // Create, write, bulk.
    let out = ok(d, "PUT /conduit-test\n{\"mappings\": {\"properties\": {\"name\": {\"type\": \"text\", \"fields\": {\"raw\": {\"type\": \"keyword\"}}}, \"age\": {\"type\": \"integer\"}, \"addr\": {\"properties\": {\"city\": {\"type\": \"keyword\"}}}}}}").await;
    assert_eq!(out, vec![Output::status("acknowledged (conduit-test)")]);
    let out =
        ok(d, "PUT conduit-test/_doc/1?refresh=true\n{\"name\": \"ann\", \"age\": 31, \"addr\": {\"city\": \"Oslo\"}}")
            .await;
    assert_eq!(out, vec![Output::status("created conduit-test/1 (version 1)")]);
    let bulk = "POST /_bulk?refresh=true\n{\"index\": {\"_index\": \"conduit-test\", \"_id\": \"2\"}}\n{\"name\": \"bob\", \"age\": 25}\n{\"index\": {\"_index\": \"conduit-test\", \"_id\": \"3\"}}\n{\"name\": \"cy\", \"age\": \"not a number\"}";
    let out = ok(d, bulk).await;
    assert!(matches!(&out[0], Output::Status(s) if s.starts_with("bulk: 2 items, 1 failed")), "{out:?}");
    assert_eq!(table(&out).rows.len(), 1);
    let out = ok(
        d,
        "POST /_aliases\n{\"actions\": [{\"add\": {\"index\": \"conduit-test\", \"alias\": \"conduit-test-alias\"}}]}",
    )
    .await;
    assert_eq!(out, vec![Output::status("acknowledged")]);

    // Search: hits as a table, totals as a notice, aggregations as JSON.
    let out = ok(d, "GET /conduit-test/_search\n{\"query\": {\"match_all\": {}}, \"sort\": [{\"age\": \"asc\"}], \"aggs\": {\"avg_age\": {\"avg\": {\"field\": \"age\"}}}}").await;
    assert!(matches!(&out[0], Output::Notice(n) if n.starts_with("2 hits, 2 shown")), "{out:?}");
    let t = table(&out);
    let names: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(&names[..3], ["_index", "_id", "_score"]);
    assert_eq!(column(t, "_id"), [&Value::text("2"), &Value::text("1")]);
    assert_eq!(column(t, "addr")[1], &Value::Json(serde_json::json!({"city": "Oslo"})));
    assert!(out.iter().any(|o| matches!(o, Output::Text { text, .. } if text.contains("avg_age"))));

    // Truncation, without the leading slash, and through the alias.
    let out = run(d, "GET conduit-test-alias/_search", 1).await.unwrap();
    assert!(table(&out).truncated);
    assert_eq!(table(&out).rows.len(), 1);

    // msearch: one table per search.
    let out = ok(d, "GET /_msearch\n{\"index\": \"conduit-test\"}\n{\"query\": {\"term\": {\"name.raw\": \"ann\"}}}\n{\"index\": \"conduit-test\"}\n{\"size\": 0}").await;
    assert_eq!(out.iter().filter(|o| matches!(o, Output::Table(_))).count(), 1);
    assert_eq!(out.iter().filter(|o| matches!(o, Output::Notice(_))).count(), 2);

    // _cat as a table; HEAD; a missing document is not an error.
    let out = ok(d, "GET /_cat/indices/conduit-test").await;
    assert_eq!(column(table(&out), "index"), [&Value::text("conduit-test")]);
    assert_eq!(ok(d, "HEAD /conduit-test").await, vec![Output::status("200 OK (exists)")]);
    assert_eq!(ok(d, "HEAD /conduit-test-nope").await, vec![Output::status("404 Not Found")]);
    let out = ok(d, "GET /conduit-test/_doc/99").await;
    assert!(matches!(&out[0], Output::Notice(n) if n == "404 Not Found"), "{out:?}");
    let out = ok(d, "GET /conduit-test/_count").await;
    assert!(matches!(&out[0], Output::Text { text, .. } if text.contains("\"count\": 2")), "{out:?}");

    // Errors: the type and reason; bad input before sending.
    let e = run(d, "GET /conduit-test-nope/_search", 10).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("404 index_not_found_exception")), "{e}");
    let e = run(d, "POST /conduit-test/_search\n{\"query\": {\"frobnicate\": {}}}", 10).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.starts_with("400")), "{e}");
    assert!(matches!(run(d, "POST /x/_search\n{\"size\": }", 10).await.unwrap_err(), Error::Parse(_)));

    // The tree.
    let roots = d.children(&[]).await.unwrap();
    let index = roots.iter().find(|n| n.id == "conduit-test").expect("the test index");
    assert_eq!(index.kind, NodeKind::Collection);
    assert!(index.detail.as_deref().unwrap().starts_with("2 docs"), "{:?}", index.detail);
    let out = ok(d, index.query.as_deref().unwrap()).await;
    assert_eq!(table(&out).rows.len(), 2);
    for a in &index.actions {
        ok(d, &a.query).await;
    }
    assert!(roots.iter().any(|n| n.id == "System"));
    let aliases = d.children(&["Aliases".into()]).await.unwrap();
    assert!(aliases.iter().any(|n| n.id == "conduit-test-alias"));
    let folders = d.children(&["conduit-test".into()]).await.unwrap();
    assert_eq!(folders.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["Fields", "Aliases"]);
    let fields = d.children(&["conduit-test".into(), "Fields".into()]).await.unwrap();
    let field = |p: &str| fields.iter().find(|n| n.id == p).and_then(|n| n.detail.clone());
    assert_eq!(field("addr.city").as_deref(), Some("keyword"));
    assert_eq!(field("name.raw").as_deref(), Some("keyword"));
    assert_eq!(field("age").as_deref(), Some("integer"));
    let own = d.children(&["conduit-test".into(), "Aliases".into()]).await.unwrap();
    assert_eq!(own.len(), 1);
    let _ = d.children(&["System".into()]).await.unwrap();

    // Completions.
    let items = d.completions().await.unwrap();
    assert!(items.len() <= 5000);
    assert!(items.iter().any(|c| c.label == "conduit-test"));
    assert!(items.iter().any(|c| c.label == "addr.city"));
    assert!(items.iter().any(|c| c.label == "_search"));

    assert_eq!(ok(d, "DELETE /conduit-test").await, vec![Output::status("acknowledged")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_is_a_connection_error() {
    if url().is_none() {
        return;
    }
    let Err(e) = (DRIVER.connect)(ConnUrl::parse("es://127.0.0.1:1").unwrap()).await else { panic!() };
    assert!(e.is_connection(), "{e}");
}
