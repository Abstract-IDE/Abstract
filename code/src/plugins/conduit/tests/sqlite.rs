//! The SQLite driver against real databases (in memory and in temp files).
#![cfg(feature = "sqlite")]

use std::time::{Duration, Instant};

use abstract_conduit::core::{ConnUrl, Driver, Error, Exec, Node, Output, Sink, Table, Value};
use abstract_conduit::drivers::sqlite::DRIVER;

async fn connect(url: &str) -> abstract_conduit::core::Result<Box<dyn Driver>> {
    (DRIVER.connect)(ConnUrl::parse(url).unwrap()).await
}

/// Run `sql` keeping `max_rows`, and what it produced.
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

async fn sample() -> Box<dyn Driver> {
    let db = connect("sqlite::memory:").await.unwrap();
    run(
        &*db,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price REAL, ok BOOLEAN, raw BLOB, \
         meta JSON, owner INTEGER REFERENCES people (id))",
    )
    .await;
    run(&*db, "CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT DEFAULT 'anon')").await;
    run(&*db, "CREATE UNIQUE INDEX items_name ON items (name)").await;
    run(&*db, "CREATE VIEW cheap AS SELECT * FROM items WHERE price < 2").await;
    run(&*db, "CREATE TRIGGER items_touch AFTER UPDATE ON items BEGIN SELECT 1; END").await;
    db
}

#[tokio::test(flavor = "multi_thread")]
async fn statements_and_types() {
    let db = sample().await;
    let out = run(
        &*db,
        "INSERT INTO items (name, price, ok, raw, meta) VALUES ('a', 1.5, 1, x'00ff', '{\"k\": [1]}'), \
         ('b', NULL, 0, NULL, 'not json'), ('c', 3, NULL, NULL, NULL)",
    )
    .await;
    assert_eq!(out, vec![Output::status("3 rows affected")]);
    assert_eq!(run(&*db, "UPDATE items SET price = 2 WHERE name = 'c'").await, vec![Output::status("1 row affected")]);
    assert_eq!(run(&*db, "CREATE TABLE x (a)").await, vec![Output::status("CREATE TABLE")]);
    // DDL doesn't repeat the last DML's count.
    assert_eq!(run(&*db, "DROP TABLE x").await, vec![Output::status("DROP TABLE")]);

    let t = table(run(&*db, "SELECT id, name, price, ok, raw, meta, 1 + 1 AS two FROM items ORDER BY id").await);
    let types: Vec<Option<&str>> = t.columns.iter().map(|c| c.type_name.as_deref()).collect();
    assert_eq!(
        types,
        vec![Some("INTEGER"), Some("TEXT"), Some("REAL"), Some("BOOLEAN"), Some("BLOB"), Some("JSON"), None]
    );
    assert_eq!(
        t.rows[0],
        vec![
            Value::Int(1),
            Value::text("a"),
            Value::Float(1.5),
            Value::Bool(true),
            Value::Bytes(vec![0, 255]),
            Value::Json(serde_json::json!({"k": [1]})),
            Value::Int(2),
        ]
    );
    assert_eq!(t.rows[1][3], Value::Bool(false));
    assert_eq!(t.rows[1][5], Value::text("not json"));
    assert_eq!(t.rows[2][2], Value::Float(2.0));
    assert!(!t.truncated);

    // Empty results keep their columns.
    let t = table(run(&*db, "SELECT name FROM items WHERE 0").await);
    assert_eq!((t.columns.len(), t.rows.len()), (1, 0));
    // RETURNING rows are a table.
    let t = table(run(&*db, "INSERT INTO people (name) VALUES ('z') RETURNING id, name").await);
    assert_eq!(t.rows, vec![vec![Value::Int(1), Value::text("z")]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn errors() {
    let db = connect("sqlite::memory:").await.unwrap();
    match run_max(&*db, "SELECT * FROM nope", 10).await {
        Err(Error::Query(msg)) => assert!(msg.contains("no such table: nope"), "{msg}"),
        other => panic!("{other:?}"),
    }
    run(&*db, "CREATE TABLE u (a UNIQUE)").await;
    run(&*db, "INSERT INTO u VALUES (1)").await;
    assert!(
        matches!(run_max(&*db, "INSERT INTO u VALUES (1)", 10).await, Err(Error::Query(m)) if m.contains("UNIQUE"))
    );
    // Still usable.
    assert_eq!(table(run(&*db, "SELECT count(*) FROM u").await).rows, vec![vec![Value::Int(1)]]);

    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.db");
    let url = format!("sqlite:{}", missing.display());
    assert!(matches!(connect(&url).await, Err(Error::Connection(m)) if m.contains("mode=rwc")));
    assert!(!missing.exists());
    let db = connect(&format!("{url}?mode=rwc")).await.unwrap();
    run(&*db, "CREATE TABLE t (a)").await;
    assert!(missing.exists());
    let ro = connect(&format!("{url}?mode=ro")).await.unwrap();
    assert!(
        matches!(run_max(&*ro, "INSERT INTO t VALUES (1)", 10).await, Err(Error::Query(m)) if m.contains("readonly"))
    );

    let junk = dir.path().join("junk.db");
    std::fs::write(&junk, b"this is not a database at all, not even close........").unwrap();
    assert!(matches!(connect(&format!("sqlite:{}", junk.display())).await, Err(Error::Connection(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn truncation() {
    let db = connect("sqlite::memory:").await.unwrap();
    let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
    let t = table(run_max(&*db, sql, 5).await.unwrap());
    assert_eq!(t.rows.len(), 5);
    assert!(t.truncated);
    let t = table(run_max(&*db, "SELECT 1 UNION ALL SELECT 2", 2).await.unwrap());
    assert!(!t.truncated);
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_a_run_interrupts_it() {
    let db = connect("sqlite::memory:").await.unwrap();
    let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
    let r = tokio::time::timeout(Duration::from_millis(200), run_max(&*db, endless, 10)).await;
    assert!(r.is_err(), "the endless query finished?");
    let start = Instant::now();
    assert_eq!(table(run(&*db, "SELECT 42").await).rows, vec![vec![Value::Int(42)]]);
    assert!(start.elapsed() < Duration::from_secs(2), "the connection was still busy");
}

#[tokio::test(flavor = "multi_thread")]
async fn tree() {
    let db = sample().await;
    let path = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    let roots = db.children(&[]).await.unwrap();
    assert_eq!(ids(&roots), vec!["#tables", "#views", "#indexes", "#triggers"]);
    assert_eq!(roots[0].detail.as_deref(), Some("2"));

    let tables = db.children(&path(&["#tables"])).await.unwrap();
    assert_eq!(ids(&tables), vec!["items", "people"]);
    let items = &tables[0];
    assert_eq!(items.query.as_deref(), Some("SELECT * FROM items LIMIT 100"));
    let labels: Vec<&str> = items.actions.iter().map(|a| a.label.as_str()).collect();
    assert_eq!(labels, vec!["Count rows", "Columns", "Indexes", "Foreign keys", "DDL"]);
    for action in &items.actions {
        run(&*db, &action.query).await;
    }
    let ddl = items.actions.iter().find(|a| a.label == "DDL").unwrap();
    match run(&*db, &ddl.query).await.pop() {
        Some(Output::Text { text, filetype }) => {
            assert!(text.starts_with("CREATE TABLE items"), "{text}");
            assert!(text.contains("CREATE UNIQUE INDEX items_name") && text.contains("CREATE TRIGGER"), "{text}");
            assert_eq!(filetype.as_deref(), Some("sql"));
        },
        other => panic!("{other:?}"),
    }

    let parts = db.children(&path(&["#tables", "items"])).await.unwrap();
    assert_eq!(ids(&parts), vec!["#columns", "#indexes", "#fks", "#triggers"]);
    let cols = db.children(&path(&["#tables", "items", "#columns"])).await.unwrap();
    assert_eq!(ids(&cols)[..3], ["id", "name", "price"]);
    assert_eq!(cols[0].detail.as_deref(), Some("INTEGER PK"));
    assert_eq!(cols[1].detail.as_deref(), Some("TEXT not null"));
    let people_cols = db.children(&path(&["#tables", "people", "#columns"])).await.unwrap();
    assert_eq!(people_cols[1].detail.as_deref(), Some("TEXT default 'anon'"));
    let idx = db.children(&path(&["#tables", "items", "#indexes"])).await.unwrap();
    assert_eq!(idx[0].detail.as_deref(), Some("(name) unique"));
    let fks = db.children(&path(&["#tables", "items", "#fks"])).await.unwrap();
    assert_eq!((fks[0].label.as_str(), fks[0].detail.as_deref()), ("(owner)", Some("→ people (id)")));
    let trg = db.children(&path(&["#tables", "items", "#triggers"])).await.unwrap();
    assert_eq!(ids(&trg), vec!["items_touch"]);

    let views = db.children(&path(&["#views"])).await.unwrap();
    assert_eq!(ids(&views), vec!["cheap"]);
    assert_eq!(ids(&db.children(&path(&["#views", "cheap"])).await.unwrap()), vec!["#columns"]);
    assert_eq!(db.children(&path(&["#indexes"])).await.unwrap()[0].detail.as_deref(), Some("items (name) unique"));
    assert_eq!(db.children(&path(&["#triggers"])).await.unwrap()[0].detail.as_deref(), Some("on items"));

    // Attached databases come after the main folders, with their own.
    run(&*db, "ATTACH ':memory:' AS aux").await;
    run(&*db, "CREATE TABLE aux.\"odd name\" (v)").await;
    let roots = db.children(&[]).await.unwrap();
    assert_eq!(ids(&roots).last(), Some(&"aux"));
    assert_eq!(ids(&db.children(&path(&["aux"])).await.unwrap()), vec!["#tables"]);
    let aux = db.children(&path(&["aux", "#tables"])).await.unwrap();
    assert_eq!(aux[0].query.as_deref(), Some("SELECT * FROM aux.\"odd name\" LIMIT 100"));
    run(&*db, aux[0].query.as_deref().unwrap()).await;
    assert_eq!(ids(&db.children(&path(&["aux", "#tables", "odd name", "#columns"])).await.unwrap()), vec!["v"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn completions() {
    let db = sample().await;
    let items = db.completions().await.unwrap();
    let find = |label: &str| items.iter().find(|c| c.label == label);
    assert!(find("items").is_some() && find("cheap").is_some());
    assert!(items.iter().any(|c| c.detail.as_deref() == Some("items.price REAL")));
    assert!(items.len() <= 5000);
}
