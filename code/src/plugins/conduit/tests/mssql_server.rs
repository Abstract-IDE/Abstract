//! Against a real server: set `CONDUIT_TEST_MSSQL_URL` (a login that can
//! create databases, e.g.
//! `sqlserver://sa:Passw0rd!@127.0.0.1:1433?trustServerCertificate=true`).
//! Skipped otherwise.
#![cfg(feature = "mssql")]

use abstract_conduit::core::{
    CompletionKind, ConnUrl, Driver, Error, Exec, Node, NodeKind, Output, Sink, Table, Value,
};

fn url() -> Option<String> {
    std::env::var("CONDUIT_TEST_MSSQL_URL").ok().filter(|u| !u.is_empty())
}

async fn connect() -> Option<Box<dyn Driver>> {
    let Some(url) = url() else {
        eprintln!("CONDUIT_TEST_MSSQL_URL not set: skipped");
        return None;
    };
    Some(
        (abstract_conduit::drivers::mssql::DRIVER.connect)(ConnUrl::parse(&url).unwrap())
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

fn tables(outputs: &[Output]) -> Vec<&Table> {
    outputs
        .iter()
        .filter_map(|o| match o {
            Output::Table(t) => Some(t),
            _ => None,
        })
        .collect()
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

/// A fresh database named `name`.
async fn database(d: &dyn Driver, name: &str) {
    run(d, &format!("IF DB_ID('{name}') IS NOT NULL DROP DATABASE [{name}]")).await;
    run(d, &format!("CREATE DATABASE [{name}]")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn types_statuses_errors() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    database(d, "conduit_types").await;
    run(
        d,
        "CREATE TABLE conduit_types.dbo.t (id INT IDENTITY PRIMARY KEY, big BIGINT, tiny TINYINT, dec_ DECIMAL(10, 4), \
         f FLOAT, m MONEY, name NVARCHAR(20), bin VARBINARY(4), flag BIT, day DATE, at DATETIME2(3), \
         ofs DATETIMEOFFSET, g UNIQUEIDENTIFIER, x XML)",
    )
    .await;
    let out = run(
        d,
        "INSERT INTO conduit_types.dbo.t (big, tiny, dec_, f, m, name, bin, flag, day, at, ofs, g, x) VALUES \
         (-9223372036854775808, 200, 12.34, 1.5, 3.25, N'héllo', 0x00FF, 1, '2024-01-02', '2024-01-02 03:04:05.123', \
          '2024-01-02 03:04:05 +01:00', 'A1A2A3A4-B1B2-C1C2-D1D2-D3D4D5D6D7D8', '<a>1</a>'), \
         (NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
    )
    .await;
    assert_eq!(status(&out), "2 rows affected");

    let out = run(d, "SELECT * FROM conduit_types.dbo.t ORDER BY id").await;
    let t = tables(&out)[0];
    let r = &t.rows[0];
    assert_eq!(r[0], Value::Int(1));
    assert_eq!(r[1], Value::Int(i64::MIN));
    assert_eq!(r[2], Value::UInt(200));
    assert_eq!(r[3], Value::Decimal("12.3400".into()));
    assert_eq!(r[4], Value::Float(1.5));
    assert_eq!(r[5], Value::Decimal("3.2500".into()));
    assert_eq!(r[6], Value::text("héllo"));
    assert_eq!(r[7], Value::Bytes(vec![0, 0xff]));
    assert_eq!(r[8], Value::Bool(true));
    assert_eq!(r[9], Value::text("2024-01-02"));
    assert_eq!(r[10], Value::text("2024-01-02 03:04:05.123"));
    assert_eq!(r[11], Value::text("2024-01-02 03:04:05 +01:00"));
    assert_eq!(r[12], Value::text("A1A2A3A4-B1B2-C1C2-D1D2-D3D4D5D6D7D8"));
    assert_eq!(r[13], Value::text("<a>1</a>"));
    assert!(t.rows[1][1..].iter().all(Value::is_null));

    let err = run_max(d, "SELECT * FROM conduit_types.dbo.nope", 10).await.unwrap_err();
    assert!(matches!(err, Error::Query(_)), "{err:?}");
    assert!(err.to_string().starts_with("Msg 208, Level 16"), "{err}");
    // Still usable, and session state carries over.
    run(d, "SET LANGUAGE us_english").await;
    run(d, "CREATE TABLE #conduit_tmp (x INT)").await;
    run(d, "INSERT INTO #conduit_tmp VALUES (5)").await;
    let out = run(d, "SELECT x FROM #conduit_tmp").await;
    assert_eq!(tables(&out)[0].rows[0][0], Value::Int(5));
    run(d, "USE master").await;
    run(d, "DROP DATABASE conduit_types").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn truncation_and_result_sets() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    let seq = "SELECT TOP 50 ROW_NUMBER() OVER (ORDER BY (SELECT NULL)) AS n FROM sys.all_objects";
    let out = run_max(d, seq, 10).await.unwrap();
    let t = tables(&out)[0];
    assert_eq!(t.rows.len(), 10);
    assert!(t.truncated);
    // A truncated set still lets the rest of the batch through.
    let out = run_max(d, &format!("{seq}\nSELECT 'after' AS z, 2 AS c"), 10).await.unwrap();
    let t = tables(&out);
    assert_eq!(t.len(), 2);
    assert!(t[0].truncated);
    assert_eq!(t[1].rows[0], vec![Value::text("after"), Value::Int(2)]);
    let out = run(d, "EXEC sp_help 'sys.objects'").await;
    assert!(tables(&out).len() > 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn tree_and_completions() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    database(d, "conduit_tree").await;
    for sql in [
        "CREATE TABLE conduit_tree.dbo.users (id INT PRIMARY KEY, email NVARCHAR(80) NOT NULL)",
        "CREATE UNIQUE INDEX by_email ON conduit_tree.dbo.users (email)",
        "USE conduit_tree",
        "CREATE VIEW dbo.emails AS SELECT email FROM dbo.users",
        "CREATE PROCEDURE dbo.p AS SELECT 1",
        "CREATE FUNCTION dbo.f() RETURNS INT AS BEGIN RETURN 1 END",
        "USE master",
    ] {
        run(d, sql).await;
    }
    let roots = d.children(&[]).await.unwrap();
    let ours = roots.iter().position(|n| n.id == "conduit_tree").expect("database listed");
    let master = roots.iter().position(|n| n.id == "master").expect("master listed");
    assert!(ours < master);
    assert_eq!(roots[master].detail.as_deref(), Some("system"));
    assert_eq!(ids(&d.children(&path(&["conduit_tree"])).await.unwrap()), ["dbo"]);
    let folders = d.children(&path(&["conduit_tree", "dbo"])).await.unwrap();
    assert_eq!(ids(&folders), ["Tables", "Views", "Procedures", "Functions"]);
    let tables_ = d.children(&path(&["conduit_tree", "dbo", "Tables"])).await.unwrap();
    assert_eq!(ids(&tables_), ["users"]);
    assert_eq!(tables_[0].query.as_deref(), Some("SELECT TOP 100 * FROM [conduit_tree].[dbo].[users]"));
    for action in &tables_[0].actions {
        run(d, &action.query).await;
    }
    let views = d.children(&path(&["conduit_tree", "dbo", "Views"])).await.unwrap();
    assert_eq!(views[0].kind, NodeKind::View);
    for action in &views[0].actions {
        run(d, &action.query).await;
    }
    assert_eq!(ids(&d.children(&path(&["conduit_tree", "dbo", "Views", "emails"])).await.unwrap()), ["email"]);
    let procs = d.children(&path(&["conduit_tree", "dbo", "Procedures"])).await.unwrap();
    assert_eq!(ids(&procs), ["p"]);
    run(d, procs[0].query.as_deref().unwrap()).await;
    assert_eq!(ids(&d.children(&path(&["conduit_tree", "dbo", "Functions"])).await.unwrap()), ["f"]);
    let cols = d.children(&path(&["conduit_tree", "dbo", "Tables", "users", "Columns"])).await.unwrap();
    assert_eq!(ids(&cols), ["id", "email"]);
    assert_eq!(cols[0].detail.as_deref(), Some("int · PK · not null"));
    assert_eq!(cols[1].detail.as_deref(), Some("nvarchar(80) · not null"));
    let idx = d.children(&path(&["conduit_tree", "dbo", "Tables", "users", "Indexes"])).await.unwrap();
    assert_eq!(idx.len(), 2);
    assert_eq!(idx[1].detail.as_deref(), Some("nonclustered unique (email)"));

    let items = d.completions().await.unwrap();
    assert!(items.iter().any(|c| c.label == "conduit_tree" && c.kind == CompletionKind::Database));
    run(d, "DROP DATABASE conduit_tree").await;
}
