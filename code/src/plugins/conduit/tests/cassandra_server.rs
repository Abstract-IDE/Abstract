//! Against a real cluster: set `CONDUIT_TEST_CASSANDRA_URL`
//! (`cassandra://localhost:9042`); skipped when unset. Uses (and drops) the
//! keyspace `conduit_test`.
#![cfg(feature = "cassandra")]

use std::sync::{Arc, Mutex};

use abstract_conduit::{
    core::{ConnUrl, Driver, Error, Exec, NodeKind, Output, Sink, Table, Value},
    drivers::cassandra::DRIVER,
};

fn url() -> Option<String> {
    std::env::var("CONDUIT_TEST_CASSANDRA_URL").ok()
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

fn text(out: &[Output]) -> &str {
    out.iter()
        .find_map(|o| if let Output::Text { text, .. } = o { Some(text.as_str()) } else { None })
        .expect("text")
}

#[tokio::test(flavor = "multi_thread")]
async fn cassandra_end_to_end() {
    let Some(url) = url() else {
        eprintln!("CONDUIT_TEST_CASSANDRA_URL is unset: skipping");
        return;
    };
    let d = (DRIVER.connect)(ConnUrl::parse(&url).unwrap()).await.unwrap();
    let d = d.as_ref();
    ok(d, "DROP KEYSPACE IF EXISTS conduit_test").await;
    let out =
        ok(d, "CREATE KEYSPACE conduit_test WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 1}")
            .await;
    assert_eq!(out, vec![Output::status("CREATE KEYSPACE OK")]);
    assert_eq!(ok(d, "USE conduit_test").await, vec![Output::status("now using keyspace conduit_test")]);
    ok(d, "CREATE TYPE addr (city text, zip int)").await;
    ok(
        d,
        "CREATE TABLE events (
        id uuid, at timestamp, day date, t time, n bigint, big varint, price decimal, ok boolean, ip inet,
        data blob, tags set<text>, scores list<int>, attrs map<text, int>, home frozen<addr>, pair tuple<int, text>,
        took duration, note text static,
        PRIMARY KEY ((id), at)
    ) WITH CLUSTERING ORDER BY (at DESC)",
    )
    .await;
    ok(d, "CREATE INDEX events_by_n ON events (n)").await;
    ok(d, "CREATE TABLE counts (k text PRIMARY KEY, c counter)").await;

    // Writes (USE made the keyspace current).
    let id = "123e4567-e89b-12d3-a456-426614174000";
    let out = ok(d, &format!(
        "INSERT INTO events (id, at, day, t, n, big, price, ok, ip, data, tags, scores, attrs, home, pair, took, note) VALUES (
            {id}, '2024-01-31T12:00:00.123Z', '2024-01-31', '01:02:03.000000004', 5, 18446744073709551616, 123.45,
            true, '10.0.0.1', 0x0001, {{'a', 'b'}}, [3, 1], {{'x': 1}}, {{city: 'Oslo', zip: 150}}, (1, 'one'), 1h30m, 'static!')"
    ))
    .await;
    assert_eq!(out, vec![Output::status("INSERT OK")]);
    for i in 0..30 {
        ok(d, &format!("INSERT INTO events (id, at, n) VALUES ({id}, {}, {i})", 1_000_000 + i)).await;
    }
    ok(d, "UPDATE counts SET c = c + 3 WHERE k = 'hits'").await;

    // Types.
    let out = ok(d, &format!("SELECT * FROM events WHERE id = {id} AND at = '2024-01-31T12:00:00.123Z'")).await;
    let t = table(&out);
    let col = |name: &str| {
        let i = t.columns.iter().position(|c| c.name == name).unwrap_or_else(|| panic!("no column {name}"));
        (t.rows[0][i].clone(), t.columns[i].type_name.clone().unwrap_or_default())
    };
    assert_eq!(col("id"), (Value::text(id), "uuid".into()));
    assert_eq!(col("at").0, Value::text("2024-01-31T12:00:00.123Z"));
    assert_eq!(col("day").0, Value::text("2024-01-31"));
    assert_eq!(col("t").0, Value::text("01:02:03.000000004"));
    assert_eq!(col("n").0, Value::Int(5));
    assert_eq!(col("big").0, Value::Decimal("18446744073709551616".into()));
    assert_eq!(col("price").0, Value::Decimal("123.45".into()));
    assert_eq!(col("ok").0, Value::Bool(true));
    assert_eq!(col("ip").0, Value::text("10.0.0.1"));
    assert_eq!(col("data").0, Value::Bytes(vec![0, 1]));
    assert_eq!(col("tags"), (Value::Array(vec![Value::text("a"), Value::text("b")]), "set<text>".into()));
    assert_eq!(col("scores").0, Value::Array(vec![Value::Int(3), Value::Int(1)]));
    assert_eq!(col("attrs"), (Value::Map(vec![(Value::text("x"), Value::Int(1))]), "map<text, int>".into()));
    assert_eq!(
        col("home"),
        (
            Value::Map(vec![(Value::text("city"), Value::text("Oslo")), (Value::text("zip"), Value::Int(150))]),
            // Result metadata does not say `frozen`.
            "addr".into()
        )
    );
    assert_eq!(col("pair").0, Value::Array(vec![Value::Int(1), Value::text("one")]));
    assert_eq!(col("took").0, Value::text("1h30m"));
    assert_eq!(col("note").0, Value::text("static!"));
    let out = ok(d, "SELECT c FROM counts WHERE k = 'hits'").await;
    assert_eq!(table(&out).rows[0][0], Value::Int(3));

    // Paging and truncation: 31 rows, pages smaller than that.
    let out = run(d, "SELECT * FROM events", 10).await.unwrap();
    assert_eq!(table(&out).rows.len(), 10);
    assert!(table(&out).truncated);
    let out = run(d, "SELECT * FROM events", 31).await.unwrap();
    assert_eq!(table(&out).rows.len(), 31);
    assert!(!table(&out).truncated);
    let out = run(d, "SELECT n FROM events", 5000).await.unwrap();
    assert_eq!(table(&out).rows.len(), 31);
    // An LWT answers with its [applied] row.
    let lwt = format!("INSERT INTO events (id, at) VALUES ({id}, 1) IF NOT EXISTS");
    let out = ok(d, &lwt).await;
    assert_eq!(table(&out).rows[0][0], Value::Bool(true));
    let out = ok(d, &lwt).await;
    assert_eq!(table(&out).rows[0][0], Value::Bool(false));

    // DESCRIBE, rebuilt from system_schema.
    let cql = text(&ok(d, "DESCRIBE TABLE conduit_test.events").await).to_owned();
    assert!(cql.contains("CREATE TABLE conduit_test.events ("), "{cql}");
    assert!(cql.contains("PRIMARY KEY (id, at)"), "{cql}");
    assert!(cql.contains("CLUSTERING ORDER BY (at DESC)"), "{cql}");
    assert!(cql.contains("note text static"), "{cql}");
    assert!(cql.contains("CREATE INDEX events_by_n ON conduit_test.events (n);"), "{cql}");
    let cql = text(&ok(d, "DESCRIBE KEYSPACE").await).to_owned();
    assert!(cql.starts_with("CREATE KEYSPACE conduit_test WITH replication = {"), "{cql}");
    assert!(cql.contains("CREATE TYPE conduit_test.addr"), "{cql}");
    assert!(table(&ok(d, "DESCRIBE KEYSPACES").await).rows.iter().any(|r| r[0] == Value::text("conduit_test")));
    assert_eq!(table(&ok(d, "DESC TABLES").await).rows.len(), 2);
    // The rebuilt CREATE TABLE runs.
    let recreate = text(&ok(d, "DESCRIBE TABLE counts").await).replace("conduit_test.counts", "conduit_test.counts2");
    ok(d, recreate.trim_end().trim_end_matches(';')).await;

    // Errors: server errors with their name and code; a dead node.
    let e = run(d, "SELEC * FROM events", 10).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("SyntaxError")), "{e}");
    let e = run(d, "SELECT * FROM nope", 10).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("Invalid")), "{e}");
    assert!(matches!(run(d, "DESCRIBE TABLE", 10).await.unwrap_err(), Error::Parse(_)));

    // The tree.
    let roots = d.children(&[]).await.unwrap();
    let ks = roots.iter().find(|n| n.id == "conduit_test").expect("the test keyspace");
    assert_eq!(ks.kind, NodeKind::Keyspace);
    assert!(ks.detail.as_deref().unwrap_or("").contains("SimpleStrategy"), "{:?}", ks.detail);
    assert!(roots.iter().any(|n| n.id == "System"));
    let system = d.children(&["System".into()]).await.unwrap();
    assert!(system.iter().any(|n| n.id == "system_schema"));
    let p = |parts: &[&str]| parts.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(d.children(&p(&["conduit_test"])).await.unwrap().len(), 3);
    let tables = d.children(&p(&["conduit_test", "Tables"])).await.unwrap();
    let events = tables.iter().find(|n| n.id == "events").unwrap();
    let out = ok(d, events.query.as_deref().unwrap()).await;
    assert_eq!(table(&out).rows.len(), 32);
    for a in &events.actions {
        ok(d, &a.query).await;
    }
    let cols = d.children(&p(&["conduit_test", "Tables", "events", "Columns"])).await.unwrap();
    assert_eq!(cols[0].id, "id");
    assert_eq!(cols[0].detail.as_deref(), Some("uuid · partition key 1"));
    assert_eq!(cols[1].detail.as_deref(), Some("timestamp · clustering 1 desc"));
    let ix = d.children(&p(&["conduit_test", "Tables", "events", "Indexes"])).await.unwrap();
    assert_eq!(ix[0].id, "events_by_n");
    let types = d.children(&p(&["conduit_test", "Types"])).await.unwrap();
    assert_eq!(types[0].id, "addr");
    let fields = d.children(&p(&["conduit_test", "Types", "addr"])).await.unwrap();
    assert_eq!(fields.len(), 2);
    let _ = d.children(&p(&["conduit_test", "Materialized views"])).await.unwrap();
    let _ = d.children(&p(&["System", "system_schema", "Tables"])).await.unwrap();

    // Completions.
    let items = d.completions().await.unwrap();
    assert!(items.len() <= 5000);
    assert!(items.iter().any(|c| c.label == "events"));
    assert!(items.iter().any(|c| c.label == "scores"));
    assert!(items.iter().any(|c| c.label == "SELECT"));

    ok(d, "DROP KEYSPACE conduit_test").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_is_a_connection_error() {
    if url().is_none() {
        return;
    }
    let Err(e) = (DRIVER.connect)(ConnUrl::parse("cassandra://127.0.0.1:1?timeout=2").unwrap()).await else { panic!() };
    assert!(e.is_connection(), "{e}");
}
