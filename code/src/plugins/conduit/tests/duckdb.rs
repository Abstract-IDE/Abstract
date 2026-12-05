//! The DuckDB driver against real databases (in memory and in temp files).
#![cfg(feature = "duckdb")]

use std::time::{Duration, Instant};

use abstract_conduit::{
    core::{ConnUrl, Driver, Error, Exec, Node, Output, Sink, Table, Value},
    drivers::duckdb::DRIVER,
};

async fn connect(url: &str) -> abstract_conduit::core::Result<Box<dyn Driver>> {
    (DRIVER.connect)(ConnUrl::parse(url).unwrap()).await
}

async fn run_max(db: &dyn Driver, sql: &str, max_rows: usize) -> abstract_conduit::core::Result<Vec<Output>> {
    let (sink, kept) = Sink::collect();
    db.execute(sql, &Exec { sink, max_rows }).await?;
    Ok(kept.lock().unwrap().clone())
}

async fn run(db: &dyn Driver, sql: &str) -> Vec<Output> {
    run_max(db, sql, Exec::MAX_ROWS).await.unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn table(out: Vec<Output>) -> Table {
    match out.into_iter().next() {
        Some(Output::Table(t)) => t,
        other => panic!("expected a table, got {other:?}"),
    }
}

fn ids(nodes: &[Node]) -> Vec<&str> {
    nodes.iter().map(|n| n.id.as_str()).collect()
}

fn path(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| s.to_string()).collect()
}

async fn sample() -> Box<dyn Driver> {
    let db = connect("duckdb::memory:").await.unwrap();
    run(&*db, "CREATE TABLE people (id INTEGER PRIMARY KEY, name VARCHAR NOT NULL DEFAULT 'x')").await;
    run(
        &*db,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name VARCHAR NOT NULL, price DECIMAL(10,2), qty HUGEINT, \
         ratio DOUBLE, ok BOOLEAN, raw BLOB, doc JSON, tags VARCHAR[], pt STRUCT(x INTEGER, y INTEGER), \
         m MAP(VARCHAR, INTEGER), made DATE, stamp TIMESTAMP, span INTERVAL, uid UUID, small UTINYINT, \
         owner INTEGER REFERENCES people (id), CHECK (ratio >= 0))",
    )
    .await;
    run(&*db, "CREATE UNIQUE INDEX items_name ON items (name)").await;
    run(&*db, "CREATE VIEW cheap AS SELECT * FROM items WHERE price < 2").await;
    run(&*db, "CREATE SCHEMA other").await;
    run(&*db, "CREATE TABLE other.\"Odd Name\" (v INTEGER)").await;
    db
}

#[tokio::test(flavor = "multi_thread")]
async fn statements_and_types() {
    let db = sample().await;
    let out = run(
        &*db,
        "INSERT INTO items VALUES \
         (1, 'a', 12.30, 170141183460469231731687303715884105727, 1.5, true, '\\x00\\xFF'::BLOB, '{\"k\": [1, null]}', \
          ['x', NULL], {'x': 1, 'y': 2}, MAP {'a': 1}, '2024-02-29', '2024-01-02 03:04:05.5', \
          INTERVAL '14 months 3 days 1 hour 2 minutes 3.5 seconds', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 255, NULL), \
         (2, 'b', NULL, NULL, 'NaN', false, NULL, '3', [], NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL), \
         (3, 'c', -0.5, 0, 0, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
    )
    .await;
    assert_eq!(out, vec![Output::status("3 rows affected")]);
    assert_eq!(run(&*db, "UPDATE items SET ratio = 2 WHERE id = 3").await, vec![Output::status("1 row affected")]);
    assert_eq!(run(&*db, "CREATE TABLE x (a INTEGER)").await, vec![Output::status("CREATE TABLE")]);
    assert_eq!(run(&*db, "DROP TABLE x").await, vec![Output::status("DROP TABLE")]);

    let t = table(run(&*db, "SELECT * EXCLUDE (owner) FROM items ORDER BY id").await);
    let types: Vec<&str> = t.columns.iter().map(|c| c.type_name.as_deref().unwrap()).collect();
    assert_eq!(
        types,
        [
            "INTEGER",
            "VARCHAR",
            "DECIMAL(10,2)",
            "HUGEINT",
            "DOUBLE",
            "BOOLEAN",
            "BLOB",
            "JSON",
            "VARCHAR[]",
            "STRUCT(x INTEGER, y INTEGER)",
            "MAP(VARCHAR, INTEGER)",
            "DATE",
            "TIMESTAMP",
            "INTERVAL",
            "UUID",
            "UTINYINT"
        ]
    );
    let a = &t.rows[0];
    assert_eq!(a[0], Value::Int(1));
    assert_eq!(a[1], Value::text("a"));
    assert_eq!(a[2], Value::Decimal("12.30".into()));
    assert_eq!(a[3], Value::Decimal("170141183460469231731687303715884105727".into()));
    assert_eq!(a[4], Value::Float(1.5));
    assert_eq!(a[5], Value::Bool(true));
    assert_eq!(a[6], Value::Bytes(vec![0, 255]));
    assert_eq!(a[7], Value::Json(serde_json::json!({"k": [1, null]})));
    assert_eq!(a[8], Value::Array(vec![Value::text("x"), Value::Null]));
    assert_eq!(a[9], Value::Map(vec![("x".into(), Value::Int(1)), ("y".into(), Value::Int(2))]));
    assert_eq!(a[10], Value::Map(vec![("a".into(), Value::Int(1))]));
    assert_eq!(a[11], Value::text("2024-02-29"));
    assert_eq!(a[12], Value::text("2024-01-02 03:04:05.500"));
    assert_eq!(a[13], Value::text("1 year 2 months 3 days 01:02:03.5"));
    assert_eq!(a[14], Value::text("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"));
    assert_eq!(a[15], Value::UInt(255));
    let b = &t.rows[1];
    assert!(matches!(b[4], Value::Float(f) if f.is_nan()));
    assert_eq!(b[7], Value::Json(serde_json::json!(3)));
    assert_eq!(b[8], Value::Array(vec![]));
    assert_eq!(t.rows[2][2], Value::Decimal("-0.50".into()));

    // Empty results keep their columns; RETURNING rows are a table.
    let t = table(run(&*db, "SELECT name FROM items WHERE false").await);
    assert_eq!((t.columns.len(), t.rows.len()), (1, 0));
    let t = table(run(&*db, "INSERT INTO people VALUES (1, 'z') RETURNING id, name").await);
    assert_eq!(t.rows, vec![vec![Value::Int(1), Value::text("z")]]);
    // EXPLAIN reads as text.
    let plan = run(&*db, "EXPLAIN SELECT * FROM items").await;
    assert!(matches!(&plan[0], Output::Text { text, .. } if text.contains("Scan")), "{plan:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn errors() {
    let db = connect("duckdb::memory:").await.unwrap();
    match run_max(&*db, "SELECT * FROM nope", 10).await {
        Err(Error::Query(msg)) => assert!(msg.contains("nope") && msg.contains("does not exist"), "{msg}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(run_max(&*db, "SELEC 1", 10).await, Err(Error::Query(m)) if m.contains("syntax")));
    assert_eq!(table(run(&*db, "SELECT 1").await).rows, vec![vec![Value::Int(1)]]);

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("data.duckdb");
    let url = format!("duckdb:{}", file.display());
    assert!(matches!(connect(&url).await, Err(Error::Connection(m)) if m.contains("mode=rwc")));
    assert!(!file.exists());
    {
        let db = connect(&format!("{url}?mode=rwc")).await.unwrap();
        run(&*db, "CREATE TABLE t (a INTEGER)").await;
        db.close().await.unwrap();
    }
    assert!(file.exists());
    let ro = connect(&format!("{url}?mode=ro&threads=1")).await.unwrap();
    assert!(
        matches!(run_max(&*ro, "INSERT INTO t VALUES (1)", 10).await, Err(Error::Query(m)) if m.contains("read-only"))
    );
    assert!(matches!(connect("duckdb::memory:?bogus=1").await, Err(Error::Url(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn truncation_and_interrupt() {
    let db = connect("duckdb::memory:").await.unwrap();
    let start = Instant::now();
    let t = table(run_max(&*db, "SELECT * FROM range(1000000000)", 5).await.unwrap());
    assert_eq!(t.rows.len(), 5);
    assert!(t.truncated);
    assert!(start.elapsed() < Duration::from_secs(10), "took {:?}", start.elapsed());
    let t = table(run_max(&*db, "SELECT * FROM range(3)", 3).await.unwrap());
    assert!(!t.truncated);

    let slow = "SELECT count(*) FROM range(100000000000) a";
    let r = tokio::time::timeout(Duration::from_millis(300), run_max(&*db, slow, 10)).await;
    assert!(r.is_err(), "the slow query finished?");
    let start = Instant::now();
    assert_eq!(table(run(&*db, "SELECT 42").await).rows, vec![vec![Value::Int(42)]]);
    assert!(start.elapsed() < Duration::from_secs(5), "the connection was still busy: {:?}", start.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn tree_and_completions() {
    let db = sample().await;
    let roots = db.children(&[]).await.unwrap();
    assert_eq!(ids(&roots), ["main", "other"]);

    let folders = db.children(&path(&["main"])).await.unwrap();
    assert_eq!(ids(&folders), ["#tables", "#views"]);
    assert_eq!(folders[0].detail.as_deref(), Some("2"));
    let tables = db.children(&path(&["main", "#tables"])).await.unwrap();
    assert_eq!(ids(&tables), ["items", "people"]);
    let items = &tables[0];
    assert_eq!(items.query.as_deref(), Some("SELECT * FROM items LIMIT 100"));
    let labels: Vec<&str> = items.actions.iter().map(|a| a.label.as_str()).collect();
    assert_eq!(labels, ["Count rows", "Columns", "Summarize", "Indexes", "Constraints", "DDL"]);
    for action in &items.actions {
        run(&*db, &action.query).await;
    }
    match run(&*db, &items.actions.last().unwrap().query).await.pop() {
        Some(Output::Text { text, filetype }) => {
            assert!(text.starts_with("CREATE TABLE items"), "{text}");
            assert_eq!(filetype.as_deref(), Some("sql"));
        },
        other => panic!("{other:?}"),
    }
    let parts = db.children(&path(&["main", "#tables", "items"])).await.unwrap();
    assert_eq!(ids(&parts), ["#columns", "#indexes", "#constraints"]);
    let cols = db.children(&path(&["main", "#tables", "items", "#columns"])).await.unwrap();
    assert_eq!(cols[0].detail.as_deref(), Some("INTEGER PK"));
    assert_eq!(cols[1].detail.as_deref(), Some("VARCHAR not null"));
    let people = db.children(&path(&["main", "#tables", "people", "#columns"])).await.unwrap();
    assert_eq!(people[1].detail.as_deref(), Some("VARCHAR not null default 'x'"));
    let idx = db.children(&path(&["main", "#tables", "items", "#indexes"])).await.unwrap();
    assert_eq!(ids(&idx), ["items_name"]);
    assert!(
        matches!(&run(&*db, idx[0].query.as_deref().unwrap()).await[0], Output::Text { text, .. } if text.contains("CREATE UNIQUE INDEX"))
    );
    let cons = db.children(&path(&["main", "#tables", "items", "#constraints"])).await.unwrap();
    assert!(cons.len() >= 3, "{cons:?}");

    let views = db.children(&path(&["main", "#views"])).await.unwrap();
    assert_eq!(ids(&views), ["cheap"]);
    for action in &views[0].actions {
        run(&*db, &action.query).await;
    }
    assert_eq!(ids(&db.children(&path(&["main", "#views", "cheap"])).await.unwrap()), ["#columns"]);

    let odd = db.children(&path(&["other", "#tables"])).await.unwrap();
    assert_eq!(odd[0].query.as_deref(), Some("SELECT * FROM other.\"Odd Name\" LIMIT 100"));
    run(&*db, odd[0].query.as_deref().unwrap()).await;

    // Attached databases follow the schemas, with their own.
    run(&*db, "ATTACH ':memory:' AS lake").await;
    run(&*db, "CREATE TABLE lake.main.events (e INTEGER)").await;
    let roots = db.children(&[]).await.unwrap();
    assert_eq!(ids(&roots), ["main", "other", "@lake"]);
    assert_eq!(ids(&db.children(&path(&["@lake"])).await.unwrap()), ["main"]);
    let ev = db.children(&path(&["@lake", "main", "#tables"])).await.unwrap();
    assert_eq!(ev[0].query.as_deref(), Some("SELECT * FROM lake.main.events LIMIT 100"));
    run(&*db, ev[0].query.as_deref().unwrap()).await;
    assert_eq!(ids(&db.children(&path(&["@lake", "main", "#tables", "events", "#columns"])).await.unwrap()), ["e"]);

    let items = db.completions().await.unwrap();
    let has = |label: &str| items.iter().any(|c| c.label == label);
    assert!(has("items") && has("cheap") && has("other.\"Odd Name\"") && has("lake.main.events") && has("other"));
    assert!(items.iter().any(|c| c.detail.as_deref() == Some("items.price DECIMAL(10,2)")), "{:?}", &items[..20]);
    assert!(has("date_trunc"));
    assert!(items.len() <= 5000);
}
