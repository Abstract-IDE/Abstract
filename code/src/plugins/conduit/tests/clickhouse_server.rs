//! Against a real server: set `CONDUIT_TEST_CLICKHOUSE_URL` (e.g.
//! `clickhouse://default@127.0.0.1:8123`). Skipped otherwise.
#![cfg(feature = "clickhouse")]

use abstract_conduit::core::{
    CompletionKind, ConnUrl, Driver, Error, Exec, Node, NodeKind, Output, Sink, Table, Value,
};

fn url() -> Option<String> {
    std::env::var("CONDUIT_TEST_CLICKHOUSE_URL").ok().filter(|u| !u.is_empty())
}

async fn connect() -> Option<Box<dyn Driver>> {
    let Some(url) = url() else {
        eprintln!("CONDUIT_TEST_CLICKHOUSE_URL not set: skipped");
        return None;
    };
    Some(
        (abstract_conduit::drivers::clickhouse::DRIVER.connect)(ConnUrl::parse(&url).unwrap())
            .await
            .expect("connect"),
    )
}

async fn run_max(d: &dyn Driver, sql: &str, max_rows: usize) -> Result<Vec<Output>, Error> {
    let (sink, kept) = Sink::collect();
    d.execute(sql, &Exec { sink, max_rows }).await?;
    Ok(kept.lock().unwrap().clone())
}

async fn run(d: &dyn Driver, sql: &str) -> Vec<Output> {
    run_max(d, sql, 1000).await.unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn table(outputs: &[Output]) -> &Table {
    outputs
        .iter()
        .find_map(|o| match o {
            Output::Table(t) => Some(t),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no table in {outputs:?}"))
}

fn status(outputs: &[Output]) -> &str {
    outputs
        .iter()
        .find_map(|o| match o {
            Output::Status(s) => Some(s.as_str()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no status in {outputs:?}"))
}

fn ids(nodes: &[Node]) -> Vec<&str> {
    nodes.iter().map(|n| n.id.as_str()).collect()
}

fn path(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn types_statuses_and_errors() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    run(d, "DROP DATABASE IF EXISTS conduit_types").await;
    assert_eq!(status(&run(d, "CREATE DATABASE conduit_types").await), "OK");
    run(
        d,
        "CREATE TABLE conduit_types.t (id UInt64, i8 Int8, big Int64, huge UInt256, f Float64, d Decimal(10, 4), \
         s String, ls LowCardinality(String), n Nullable(Int32), b Bool, day Date, at DateTime64(3, 'UTC'), \
         u UUID, e Enum8('a' = 1, 'b' = 2), arr Array(UInt64), m Map(String, Int64), tup Tuple(String, Decimal(5, 2)), \
         ip IPv4) ENGINE = MergeTree ORDER BY id",
    )
    .await;
    let out = run(
        d,
        "INSERT INTO conduit_types.t VALUES \
         (1, -8, -9223372036854775808, 115792089237316195423570985008687907853269984665640564039457584007913129639935, \
          1.5, 12.34, 'héllo\\nworld', 'lc', NULL, true, '2024-01-02', '2024-01-02 03:04:05.123', \
          '61f0c404-5cb3-11e7-907b-a6006ad3dba0', 'b', [1, 18446744073709551615], {'k': 3}, ('x', 1.5), '10.0.0.1'), \
         (2, 0, 0, 0, 0, 0, '', '', 7, false, '1970-01-01', '1970-01-01 00:00:00', \
          '00000000-0000-0000-0000-000000000000', 'a', [], {}, ('', 0), '0.0.0.0')",
    )
    .await;
    assert_eq!(status(&out), "2 rows written");

    let out = run(d, "SELECT * FROM conduit_types.t ORDER BY id").await;
    let t = table(&out);
    assert_eq!(t.columns[0].type_name.as_deref(), Some("UInt64"));
    assert_eq!(t.columns[8].type_name.as_deref(), Some("Nullable(Int32)"));
    let r = &t.rows[0];
    assert_eq!(r[0], Value::UInt(1));
    assert_eq!(r[1], Value::Int(-8));
    assert_eq!(r[2], Value::Int(i64::MIN));
    assert!(matches!(&r[3], Value::Decimal(s) if s.starts_with("115792089237316195423570985008687907853")));
    assert_eq!(r[4], Value::Float(1.5));
    assert_eq!(r[5], Value::Decimal("12.34".into()));
    assert_eq!(r[6], Value::text("héllo\nworld"));
    assert_eq!(r[7], Value::text("lc"));
    assert_eq!(r[8], Value::Null);
    assert_eq!(r[9], Value::Bool(true));
    assert_eq!(r[10], Value::text("2024-01-02"));
    assert_eq!(r[11], Value::text("2024-01-02 03:04:05.123"));
    assert_eq!(r[12], Value::text("61f0c404-5cb3-11e7-907b-a6006ad3dba0"));
    assert_eq!(r[13], Value::text("b"));
    assert_eq!(r[14], Value::Array(vec![Value::UInt(1), Value::UInt(u64::MAX)]));
    assert_eq!(r[15], Value::Map(vec![(Value::text("k"), Value::Int(3))]));
    assert_eq!(r[16], Value::Array(vec![Value::text("x"), Value::Decimal("1.5".into())]));
    assert_eq!(r[17], Value::text("10.0.0.1"));
    assert_eq!(t.rows[1][8], Value::Int(7));

    // An empty result still has its columns.
    let out = run(d, "SELECT id FROM conduit_types.t WHERE id > 100").await;
    assert_eq!(table(&out).columns.len(), 1);
    assert!(table(&out).rows.is_empty());

    // A format of the statement's own comes back as text.
    let out = run(d, "SELECT 1 AS x FORMAT JSONEachRow").await;
    assert_eq!(out, vec![Output::text_as("{\"x\":1}\n", "json")]);

    let err = run_max(d, "SELECT * FROM conduit_types.nope", 10).await.unwrap_err();
    assert!(matches!(err, Error::Query(_)), "{err:?}");
    assert!(err.to_string().starts_with("Code: 60."), "{err}");
    let err = run_max(d, "SELEC 1", 10).await.unwrap_err();
    assert!(err.to_string().contains("Code: 62."), "{err}");
    // An error after the rows started streaming.
    let err =
        run_max(d, "SELECT number, throwIf(number = 100000, 'boom') FROM system.numbers LIMIT 200000", usize::MAX)
            .await
            .unwrap_err();
    assert!(err.to_string().contains("boom"), "{err}");
    run(d, "DROP DATABASE conduit_types").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn truncation_and_session() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    let out = run_max(d, "SELECT number FROM system.numbers", 10).await.unwrap();
    let t = table(&out);
    assert_eq!(t.rows.len(), 10);
    assert!(t.truncated);
    assert_eq!(t.rows[9][0], Value::UInt(9));
    let out = run_max(d, "SELECT number FROM system.numbers LIMIT 10", 10).await.unwrap();
    assert!(!table(&out).truncated);

    // Settings and temporary tables last for the session.
    run(d, "SET max_threads = 3").await;
    let out = run(d, "SELECT getSetting('max_threads')").await;
    assert_eq!(table(&out).rows[0][0].to_string(), "3");
    run(d, "CREATE TEMPORARY TABLE conduit_tmp (x UInt8)").await;
    run(d, "INSERT INTO conduit_tmp VALUES (5)").await;
    let out = run(d, "SELECT x FROM conduit_tmp").await;
    assert_eq!(table(&out).rows[0][0], Value::UInt(5));
    // So does `USE`, over the URL's database.
    run(d, "USE system").await;
    let out = run(d, "SELECT currentDatabase()").await;
    assert_eq!(table(&out).rows[0][0], Value::text("system"));
}

#[tokio::test(flavor = "multi_thread")]
async fn tree_and_completions() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    run(d, "DROP DATABASE IF EXISTS conduit_tree").await;
    run(d, "CREATE DATABASE conduit_tree").await;
    run(
        d,
        "CREATE TABLE conduit_tree.events (ts DateTime DEFAULT now() COMMENT 'when', user_id UInt64, \
         INDEX by_user user_id TYPE minmax GRANULARITY 1) ENGINE = MergeTree ORDER BY ts",
    )
    .await;
    run(d, "INSERT INTO conduit_tree.events (user_id) VALUES (1), (2)").await;
    run(d, "CREATE VIEW conduit_tree.recent AS SELECT * FROM conduit_tree.events").await;

    let roots = d.children(&[]).await.unwrap();
    let ours = roots.iter().position(|n| n.id == "conduit_tree").expect("database listed");
    let system = roots.iter().position(|n| n.id == "system").expect("system listed");
    assert!(ours < system);
    assert_eq!(roots[system].detail.as_deref(), Some("system"));

    let tables = d.children(&path(&["conduit_tree"])).await.unwrap();
    assert_eq!(ids(&tables), ["events", "recent"]);
    assert_eq!(tables[0].detail.as_deref(), Some("MergeTree · 2 rows"));
    assert_eq!(tables[1].kind, NodeKind::View);
    assert_eq!(tables[0].query.as_deref(), Some("SELECT * FROM `conduit_tree`.`events` LIMIT 100"));
    for node in &tables {
        run(d, node.query.as_deref().unwrap()).await;
        for action in &node.actions {
            run(d, &action.query).await;
        }
    }
    let cols = d.children(&path(&["conduit_tree", "events"])).await.unwrap();
    assert_eq!(ids(&cols), ["ts", "user_id"]);
    assert_eq!(cols[0].detail.as_deref(), Some("DateTime · primary key · DEFAULT now() · when"));
    assert_eq!(cols[1].detail.as_deref(), Some("UInt64"));

    let items = d.completions().await.unwrap();
    let has = |label: &str, kind: CompletionKind| items.iter().any(|c| c.label == label && c.kind == kind);
    assert!(has("conduit_tree", CompletionKind::Database));
    assert!(has("events", CompletionKind::Table));
    assert!(has("recent", CompletionKind::View));
    assert!(has("count", CompletionKind::Function));
    let col = items.iter().find(|c| c.label == "user_id" && c.kind == CompletionKind::Column).unwrap();
    assert_eq!(col.detail.as_deref(), Some("events.user_id UInt64"));
    assert!(items.len() <= 5000);
    run(d, "DROP DATABASE conduit_tree").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_password_is_a_connection_error() {
    let Some(url) = url() else { return };
    let mut u = ConnUrl::parse(&url).unwrap();
    u.password = Some("definitely-wrong".into());
    match (abstract_conduit::drivers::clickhouse::DRIVER.connect)(u).await {
        Err(e) => assert!(e.is_connection(), "{e}"),
        Ok(_) => panic!("connected with a wrong password"),
    }
}
