//! Against a real server: set `CONDUIT_TEST_MYSQL_URL` (a user that can
//! create databases, e.g. `mysql://root:pw@127.0.0.1:3306`). Skipped
//! otherwise.
#![cfg(feature = "mysql")]

use abstract_conduit::core::{ConnUrl, Driver, Error, Exec, NodeKind, Output, Sink, Table, Value};

fn url() -> Option<String> {
    std::env::var("CONDUIT_TEST_MYSQL_URL").ok().filter(|u| !u.is_empty())
}

async fn connect() -> Option<Box<dyn Driver>> {
    let Some(url) = url() else {
        eprintln!("CONDUIT_TEST_MYSQL_URL not set: skipped");
        return None;
    };
    Some(
        (abstract_conduit::drivers::mysql::DRIVER.connect)(ConnUrl::parse(&url).unwrap())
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

/// A fresh database named `name`.
async fn database(d: &dyn Driver, name: &str) {
    run(d, &format!("DROP DATABASE IF EXISTS {name}")).await;
    run(d, &format!("CREATE DATABASE {name}")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mixed_types_and_statuses() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    database(d, "conduit_types").await;
    run(
        d,
        "CREATE TABLE conduit_types.t (id INT AUTO_INCREMENT PRIMARY KEY, big BIGINT UNSIGNED, dec_ DECIMAL(10,4), \
         dbl DOUBLE, name VARCHAR(20), bin VARBINARY(4), doc JSON, day DATE, at DATETIME(6), flag BIT(1), \
         dur TIME, yr YEAR, tiny TINYINT, note TEXT, blob_ BLOB)",
    )
    .await;
    let out = run(
        d,
        "INSERT INTO conduit_types.t (big, dec_, dbl, name, bin, doc, day, at, flag, dur, yr, tiny, note, blob_) VALUES \
         (18446744073709551615, 12.34, 1.5, 'héllo', X'00FF', '{\"a\": [1, 2]}', '2024-01-02', \
          '2024-01-02 03:04:05.123456', b'1', '-26:03:04', 2024, -5, 'line1\\nline2', X'DEADBEEF'), \
         (NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
    )
    .await;
    assert_eq!(status(&out), "2 rows affected, last insert id 1 (Records: 2  Duplicates: 0  Warnings: 0)");

    let out = run(d, "SELECT * FROM conduit_types.t ORDER BY id").await;
    let t = tables(&out)[0];
    let types: Vec<&str> = t.columns.iter().map(|c| c.type_name.as_deref().unwrap()).collect();
    assert_eq!(&types[..5], ["INT", "BIGINT UNSIGNED", "DECIMAL", "DOUBLE", "VARCHAR"]);
    assert_eq!(types[5], "VARBINARY");
    let r = &t.rows[0];
    assert_eq!(r[0], Value::Int(1));
    assert_eq!(r[1], Value::UInt(u64::MAX));
    assert_eq!(r[2], Value::Decimal("12.3400".into()));
    assert_eq!(r[3], Value::Float(1.5));
    assert_eq!(r[4], Value::text("héllo"));
    assert_eq!(r[5], Value::Bytes(vec![0, 0xff]));
    // MariaDB's JSON is LONGTEXT with a check: text there, JSON on MySQL.
    assert!(matches!(&r[6], Value::Json(_) | Value::Text(_)), "{:?}", r[6]);
    assert_eq!(r[7], Value::text("2024-01-02"));
    assert_eq!(r[8], Value::text("2024-01-02 03:04:05.123456"));
    assert_eq!(r[9], Value::Bool(true));
    assert_eq!(r[10], Value::text("-26:03:04"));
    assert_eq!(r[11], Value::UInt(2024));
    assert_eq!(r[12], Value::Int(-5));
    assert_eq!(r[13], Value::text("line1\nline2"));
    assert_eq!(r[14], Value::Bytes(vec![0xde, 0xad, 0xbe, 0xef]));
    assert!(t.rows[1][1..].iter().all(Value::is_null));

    let out = run(d, "UPDATE conduit_types.t SET tiny = 1 WHERE id = 1").await;
    assert!(status(&out).starts_with("1 row affected"), "{out:?}");
    run(d, "DROP DATABASE conduit_types").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_warnings_and_session() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    let err = run_max(d, "SELECT * FROM conduit_nowhere.nothing", 10).await.unwrap_err();
    assert!(matches!(err, Error::Query(_)), "{err:?}");
    assert!(err.to_string().starts_with("ERROR 1146 (42S02)") || err.to_string().starts_with("ERROR 1049"), "{err}");
    let err = run_max(d, "SELEC 1", 10).await.unwrap_err();
    assert!(err.to_string().contains("1064"), "{err}");

    // Still usable, and session state carries over.
    run(d, "SET @conduit = 41").await;
    let out = run(d, "SELECT @conduit + 1 AS answer").await;
    assert_eq!(tables(&out)[0].rows[0][0], Value::Int(42));

    let out = run(d, "SELECT CAST('12abc' AS SIGNED) AS n").await;
    assert_eq!(tables(&out)[0].rows[0][0], Value::Int(12));
    let notices: Vec<&String> = out
        .iter()
        .filter_map(|o| match o {
            Output::Notice(n) => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 1, "{out:?}");
    assert!(notices[0].starts_with("Warning 1292"), "{notices:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn truncation_and_result_sets() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    let seq = "WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 50) SELECT n FROM s";
    let out = run_max(d, seq, 10).await.unwrap();
    let t = tables(&out)[0];
    assert_eq!(t.rows.len(), 10);
    assert!(t.truncated);
    let out = run_max(d, seq, 50).await.unwrap();
    assert!(!tables(&out)[0].truncated);
    // The session is clean after a truncated result.
    let out = run(d, "SELECT 7").await;
    assert_eq!(tables(&out)[0].rows[0][0], Value::Int(7));

    database(d, "conduit_procs").await;
    run(d, "CREATE PROCEDURE conduit_procs.two() BEGIN SELECT 1 AS a; SELECT 'x' AS b, 2 AS c; END").await;
    let out = run_max(d, "CALL conduit_procs.two()", 1000).await.unwrap();
    let t = tables(&out);
    assert_eq!(t.len(), 2, "{out:?}");
    assert_eq!(t[1].columns[0].name, "b");
    assert_eq!(t[1].rows[0], vec![Value::text("x"), Value::Int(2)]);
    // A truncated first set still lets the second through.
    run(d, &format!("CREATE PROCEDURE conduit_procs.big() BEGIN {seq}; SELECT 'after' AS z; END")).await;
    let out = run_max(d, "CALL conduit_procs.big()", 5).await.unwrap();
    let t = tables(&out);
    assert_eq!(t.len(), 2, "{out:?}");
    assert!(t[0].truncated && t[0].rows.len() == 5);
    assert_eq!(t[1].rows[0][0], Value::text("after"));
    run(d, "DROP DATABASE conduit_procs").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tree_and_completions() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    database(d, "conduit_tree").await;
    for sql in [
        "CREATE TABLE conduit_tree.users (id INT PRIMARY KEY, email VARCHAR(80) NOT NULL, UNIQUE KEY by_email (email))",
        "CREATE TABLE conduit_tree.orders (id INT PRIMARY KEY, user_id INT, FOREIGN KEY fk_user (user_id) REFERENCES conduit_tree.users (id))",
        "CREATE VIEW conduit_tree.emails AS SELECT email FROM conduit_tree.users",
        "CREATE PROCEDURE conduit_tree.p() SELECT 1",
        "CREATE FUNCTION conduit_tree.f() RETURNS INT DETERMINISTIC RETURN 1",
        "CREATE TRIGGER conduit_tree.tr BEFORE INSERT ON conduit_tree.users FOR EACH ROW SET NEW.email = LOWER(NEW.email)",
    ] {
        run(d, sql).await;
    }
    let p = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let names = |nodes: &[abstract_conduit::core::Node]| nodes.iter().map(|n| n.id.clone()).collect::<Vec<_>>();

    let roots = d.children(&[]).await.unwrap();
    let ours = roots.iter().position(|n| n.id == "conduit_tree").expect("database listed");
    let mysql = roots.iter().position(|n| n.id == "mysql").expect("system database listed");
    assert!(ours < mysql, "system databases last");
    assert_eq!(roots[mysql].detail.as_deref(), Some("system"));

    let folders = d.children(&p(&["conduit_tree"])).await.unwrap();
    assert_eq!(names(&folders), ["Tables", "Views", "Procedures", "Functions", "Triggers"]);
    let tables = d.children(&p(&["conduit_tree", "Tables"])).await.unwrap();
    assert_eq!(names(&tables), ["orders", "users"]);
    assert_eq!(tables[1].query.as_deref(), Some("SELECT * FROM `conduit_tree`.`users` LIMIT 100"));
    assert!(tables[1].detail.as_deref().unwrap().starts_with("InnoDB"));
    // Every action runs.
    for action in &tables[0].actions {
        run(d, &action.query).await;
    }
    let views = d.children(&p(&["conduit_tree", "Views"])).await.unwrap();
    assert_eq!(names(&views), ["emails"]);
    assert_eq!(views[0].kind, NodeKind::View);
    for action in &views[0].actions {
        run(d, &action.query).await;
    }
    let view_cols = d.children(&p(&["conduit_tree", "Views", "emails"])).await.unwrap();
    assert_eq!(names(&view_cols), ["email"]);
    let procs = d.children(&p(&["conduit_tree", "Procedures"])).await.unwrap();
    assert_eq!(names(&procs), ["p"]);
    run(d, procs[0].query.as_deref().unwrap()).await;
    let funcs = d.children(&p(&["conduit_tree", "Functions"])).await.unwrap();
    assert_eq!(names(&funcs), ["f"]);
    assert!(funcs[0].detail.as_deref().unwrap().starts_with("returns int"), "{:?}", funcs[0].detail);
    let triggers = d.children(&p(&["conduit_tree", "Triggers"])).await.unwrap();
    assert_eq!(triggers[0].detail.as_deref(), Some("BEFORE INSERT ON users"));
    run(d, triggers[0].query.as_deref().unwrap()).await;

    let table = d.children(&p(&["conduit_tree", "Tables", "users"])).await.unwrap();
    assert_eq!(names(&table), ["Columns", "Indexes", "Foreign keys"]);
    let cols = d.children(&p(&["conduit_tree", "Tables", "users", "Columns"])).await.unwrap();
    assert_eq!(names(&cols), ["id", "email"]);
    // MariaDB says `int(11)`, MySQL 8 `int`.
    let id = cols[0].detail.as_deref().unwrap();
    assert!(id.starts_with("int") && id.ends_with(" · not null · PRI"), "{id}");
    assert!(cols[1].detail.as_deref().unwrap().contains("varchar(80) · not null"), "{:?}", cols[1].detail);
    let idx = d.children(&p(&["conduit_tree", "Tables", "users", "Indexes"])).await.unwrap();
    assert_eq!(names(&idx), ["PRIMARY", "by_email"]);
    assert_eq!(idx[1].detail.as_deref(), Some("unique BTREE (email)"));
    let fks = d.children(&p(&["conduit_tree", "Tables", "orders", "Foreign keys"])).await.unwrap();
    assert_eq!(fks.len(), 1);
    assert_eq!(fks[0].detail.as_deref(), Some("(user_id) → conduit_tree.users(id)"));

    let items = d.completions().await.unwrap();
    let has = |label: &str, kind: abstract_conduit::core::CompletionKind| {
        items.iter().any(|c| c.label == label && c.kind == kind)
    };
    use abstract_conduit::core::CompletionKind as K;
    assert!(has("conduit_tree", K::Database));
    assert!(has("users", K::Table));
    assert!(has("emails", K::View));
    assert!(has("f", K::Function));
    assert!(items.iter().any(|c| c.kind == K::Column && c.detail.as_deref() == Some("users.email varchar(80)")));
    run(d, "DROP DATABASE conduit_tree").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_password_is_a_connection_error() {
    let Some(url) = url() else { return };
    let mut u = ConnUrl::parse(&url).unwrap();
    u.password = Some("definitely-wrong".into());
    match (abstract_conduit::drivers::mysql::DRIVER.connect)(u).await {
        Err(e) => assert!(e.is_connection() && e.to_string().contains("1045"), "{e}"),
        Ok(_) => panic!("connected with a wrong password"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_run_leaves_a_usable_connection() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    let (sink, _) = Sink::collect();
    let exec = Exec { sink, max_rows: 10 };
    let stopped =
        tokio::time::timeout(std::time::Duration::from_millis(200), d.execute("SELECT SLEEP(3)", &exec)).await;
    assert!(stopped.is_err(), "the run should have been stopped");
    let started = std::time::Instant::now();
    let out = run(d, "SELECT 1").await;
    assert_eq!(tables(&out)[0].rows[0][0], Value::Int(1));
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "waited for the stopped run");
}

/// `Ssl_cipher` of a connection made with `ssl-mode=mode`.
async fn cipher(mode: &str) -> Result<String, Error> {
    let url = format!("{}?ssl-mode={mode}", url().unwrap());
    let d = (abstract_conduit::drivers::mysql::DRIVER.connect)(ConnUrl::parse(&url).unwrap()).await?;
    let out = run(d.as_ref(), "SHOW SESSION STATUS LIKE 'Ssl_cipher'").await;
    Ok(tables(&out)[0].rows[0][1].to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_modes() {
    if url().is_none() {
        return;
    }
    assert_eq!(cipher("disabled").await.unwrap(), "");
    let preferred = cipher("preferred").await.unwrap();
    if preferred.is_empty() {
        // The server has no TLS: required must refuse.
        assert!(cipher("required").await.unwrap_err().is_connection());
    } else {
        assert!(!cipher("required").await.unwrap().is_empty());
        // A self-signed test server's certificate does not verify.
        if let Err(e) = cipher("verify_identity").await {
            assert!(e.is_connection(), "{e}");
        }
    }
}
