//! The PostgreSQL driver against a real server: set
//! `CONDUIT_TEST_POSTGRES_URL` (e.g. `postgres://postgres@127.0.0.1:55432/postgres`)
//! to run these; without it they pass without doing anything.
//!
//! Each test works in a schema of its own, dropped before and after.
#![cfg(feature = "postgres")]

use std::time::{Duration, Instant};

use abstract_conduit::core::{ConnUrl, Driver, Error, Exec, Node, Output, Sink, Table, Value};
use abstract_conduit::drivers::postgres::DRIVER;

fn url() -> Option<String> {
    let url = std::env::var("CONDUIT_TEST_POSTGRES_URL").ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("CONDUIT_TEST_POSTGRES_URL is not set: skipping");
    }
    url
}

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
    out.into_iter()
        .find_map(|o| match o {
            Output::Table(t) => Some(t),
            _ => None,
        })
        .expect("a table")
}

fn ids(nodes: &[Node]) -> Vec<&str> {
    nodes.iter().map(|n| n.id.as_str()).collect()
}

fn path(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| s.to_string()).collect()
}

/// A connection with a fresh, empty `schema`.
async fn fresh(url: &str, schema: &str) -> Box<dyn Driver> {
    let db = connect(url).await.unwrap();
    run(&*db, &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
    run(&*db, &format!("CREATE SCHEMA {schema}")).await;
    db
}

#[tokio::test(flavor = "multi_thread")]
async fn statements_types_and_notices() {
    let Some(url) = url() else { return };
    let db = fresh(&url, "ct_types").await;
    run(
        &*db,
        "CREATE TABLE ct_types.items (id serial PRIMARY KEY, name text NOT NULL, price numeric(10,2), qty int2, \
         big int8, ratio float8, ok bool, raw bytea, doc jsonb, tags text[], grid int4[][], made date, \
         at timestamptz, span interval, uid uuid, addr inet, mood_x text)",
    )
    .await;
    let out = run(
        &*db,
        "INSERT INTO ct_types.items (name, price, qty, big, ratio, ok, raw, doc, tags, grid, made, at, span, uid, addr) VALUES \
         ('a', 12.30, 3, 9007199254740993, 1.5, true, '\\x00ff', '{\"k\": [1, null]}', '{x,\"y z\",NULL}', '{{1,2},{3,4}}', \
          '2024-02-29', '2024-01-02 03:04:05+00', '1 day 02:03:04', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', '10.0.0.1/8'), \
         ('b', NULL, NULL, NULL, 'NaN', false, NULL, 'null', '{}', NULL, NULL, NULL, NULL, NULL, NULL), \
         ('c', -0.5, 0, 0, '-Infinity', NULL, NULL, '3', NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
    )
    .await;
    assert_eq!(out, vec![Output::status("INSERT 0 3")]);
    assert_eq!(
        run(&*db, "UPDATE ct_types.items SET qty = 1 WHERE qty IS NULL").await,
        vec![Output::status("UPDATE 1")]
    );
    assert_eq!(run(&*db, "CREATE TEMP TABLE scratch (a int)").await, vec![Output::status("CREATE TABLE")]);
    run(&*db, "SET TIME ZONE 'UTC'").await;

    let t = table(run(&*db, "SELECT * FROM ct_types.items ORDER BY id").await);
    let types: Vec<&str> = t.columns.iter().map(|c| c.type_name.as_deref().unwrap()).collect();
    assert_eq!(
        types,
        [
            "int4",
            "text",
            "numeric",
            "int2",
            "int8",
            "float8",
            "bool",
            "bytea",
            "jsonb",
            "text[]",
            "int4[]",
            "date",
            "timestamptz",
            "interval",
            "uuid",
            "inet",
            "text"
        ]
    );
    let a = &t.rows[0];
    assert_eq!(a[0], Value::Int(1));
    assert_eq!(a[1], Value::text("a"));
    assert_eq!(a[2], Value::Decimal("12.30".into()));
    assert_eq!(a[3], Value::Int(3));
    assert_eq!(a[4], Value::Int(9007199254740993));
    assert_eq!(a[5], Value::Float(1.5));
    assert_eq!(a[6], Value::Bool(true));
    assert_eq!(a[7], Value::Bytes(vec![0, 255]));
    assert_eq!(a[8], Value::Json(serde_json::json!({"k": [1, null]})));
    assert_eq!(a[9], Value::Array(vec![Value::text("x"), Value::text("y z"), Value::Null]));
    assert_eq!(
        a[10],
        Value::Array(vec![Value::Array(vec![1i64.into(), 2i64.into()]), Value::Array(vec![3i64.into(), 4i64.into()])])
    );
    assert_eq!(a[11], Value::text("2024-02-29"));
    assert_eq!(a[12], Value::text("2024-01-02 03:04:05+00"));
    assert_eq!(a[13], Value::text("1 day 02:03:04"));
    assert_eq!(a[14], Value::text("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"));
    assert_eq!(a[15], Value::text("10.0.0.1/8"));
    assert_eq!(a[16], Value::Null);
    let b = &t.rows[1];
    assert!(matches!(b[5], Value::Float(f) if f.is_nan()));
    assert_eq!(b[8], Value::Json(serde_json::Value::Null));
    assert_eq!(b[9], Value::Array(vec![]));
    assert_eq!(t.rows[2][5], Value::Float(f64::NEG_INFINITY));
    assert_eq!(t.rows[2][8], Value::Json(serde_json::json!(3)));

    // The server describes a domain as its base type; an enum by its name.
    run(&*db, "CREATE DOMAIN ct_types.pos AS int4 CHECK (VALUE > 0)").await;
    run(&*db, "CREATE TYPE ct_types.mood AS ENUM ('ok', 'meh')").await;
    let t = table(run(&*db, "SELECT 5::ct_types.pos AS p, 'meh'::ct_types.mood AS m").await);
    assert_eq!(t.columns[0].type_name.as_deref(), Some("int4"));
    assert_eq!(t.columns[1].type_name.as_deref(), Some("mood"));
    assert_eq!(t.rows[0], vec![Value::Int(5), Value::text("meh")]);

    // Notices arrive with the statement that raised them.
    let out = run(&*db, "DO $$ BEGIN RAISE NOTICE 'hello %', 42; END $$").await;
    assert_eq!(out, vec![Output::notice("NOTICE: hello 42"), Output::status("DO")]);
    let out = run(&*db, "DROP TABLE IF EXISTS ct_types.nope").await;
    assert!(matches!(&out[0], Output::Notice(n) if n.contains("does not exist, skipping")), "{out:?}");

    // EXPLAIN reads as text.
    assert!(matches!(&run(&*db, "EXPLAIN SELECT 1").await[0], Output::Text { text, .. } if text.contains("Result")));
    // COPY TO STDOUT is text; FROM STDIN would hang the connection, so it is refused.
    let out = run(&*db, "COPY (SELECT id, name FROM ct_types.items ORDER BY id) TO STDOUT WITH (FORMAT csv)").await;
    assert_eq!(out, vec![Output::text("1,a\n2,b\n3,c\n")]);
    assert!(matches!(run_max(&*db, "COPY ct_types.items FROM STDIN", 10).await, Err(Error::Unsupported(_))));
    // Several statements in one string still run (untyped).
    let out = run(&*db, "SELECT 1 AS one; SELECT 2 AS two").await;
    assert_eq!(out.len(), 2);
    assert_eq!(table(out).rows, vec![vec![Value::text("1")]]);

    run(&*db, "DROP SCHEMA ct_types CASCADE").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn errors() {
    let Some(url) = url() else { return };
    let db = connect(&url).await.unwrap();
    match run_max(&*db, "SELECT *\nFROM nope_missing", 10).await {
        Err(Error::Query(msg)) => {
            assert!(msg.starts_with("ERROR 42P01: relation \"nope_missing\" does not exist"), "{msg}");
            assert!(msg.contains("LINE 2: FROM nope_missing\n             ^"), "{msg}");
        },
        other => panic!("{other:?}"),
    }
    match run_max(&*db, "DO $$ BEGIN RAISE EXCEPTION 'bad' USING DETAIL = 'd', HINT = 'h'; END $$", 10).await {
        Err(Error::Query(msg)) => {
            assert!(msg.contains("ERROR P0001: bad") && msg.contains("DETAIL: d") && msg.contains("HINT: h"), "{msg}")
        },
        other => panic!("{other:?}"),
    }
    // Still usable after errors, and after an aborted transaction is rolled back.
    run(&*db, "BEGIN").await;
    assert!(run_max(&*db, "SELECT 1/0", 10).await.is_err());
    assert!(matches!(run_max(&*db, "SELECT 1", 10).await, Err(Error::Query(m)) if m.contains("25P02")));
    assert_eq!(run(&*db, "ROLLBACK").await, vec![Output::status("ROLLBACK")]);
    assert_eq!(table(run(&*db, "SELECT 1").await).rows, vec![vec![Value::Int(1)]]);

    // Connecting to nothing is a connection error.
    let mut bad = ConnUrl::parse(&url).unwrap();
    bad.hosts[0].port = Some(1);
    assert!(matches!((DRIVER.connect)(bad).await, Err(Error::Connection(_))));
    let wrong_db = format!("{}?connect_timeout=5", url.rsplit_once('/').unwrap().0.to_owned() + "/no_such_db_conduit");
    assert!(matches!(connect(&wrong_db).await, Err(Error::Connection(m)) if m.contains("3D000")));
}

#[tokio::test(flavor = "multi_thread")]
async fn truncation_and_cancel() {
    let Some(url) = url() else { return };
    let db = connect(&url).await.unwrap();
    // Cut short: the rest is cancelled on the server, the next statement is
    // unaffected.
    let start = Instant::now();
    let t = table(run_max(&*db, "SELECT generate_series(1, 1000000000) AS g", 10).await.unwrap());
    assert_eq!(t.rows.len(), 10);
    assert!(t.truncated);
    // Reading all of it would take minutes.
    assert!(start.elapsed() < Duration::from_secs(15), "took {:?}", start.elapsed());
    assert_eq!(table(run(&*db, "SELECT 7").await).rows, vec![vec![Value::Int(7)]]);
    // Just over the limit: read to the end, nothing cancelled.
    let t = table(run_max(&*db, "SELECT generate_series(1, 11) AS g", 10).await.unwrap());
    assert!(t.truncated);
    assert_eq!(table(run(&*db, "SELECT 8").await).rows, vec![vec![Value::Int(8)]]);
    // Inside a transaction a cut result is read to the end, not cancelled
    // (which would abort the transaction).
    run(&*db, "BEGIN").await;
    let t = table(run_max(&*db, "SELECT generate_series(1, 300000) AS g", 10).await.unwrap());
    assert!(t.truncated);
    assert_eq!(table(run(&*db, "SELECT 9").await).rows, vec![vec![Value::Int(9)]]);
    assert_eq!(run(&*db, "COMMIT").await, vec![Output::status("COMMIT")]);

    // A dropped run is cancelled on the server.
    let r = tokio::time::timeout(Duration::from_millis(300), run_max(&*db, "SELECT pg_sleep(30)", 10)).await;
    assert!(r.is_err());
    let start = Instant::now();
    assert_eq!(table(run(&*db, "SELECT 10").await).rows, vec![vec![Value::Int(10)]]);
    assert!(start.elapsed() < Duration::from_secs(3), "the sleep was not cancelled: {:?}", start.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn tree_and_completions() {
    let Some(url) = url() else { return };
    let db = fresh(&url, "ct_tree").await;
    for sql in [
        "CREATE TABLE ct_tree.people (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name text NOT NULL DEFAULT 'x')",
        "CREATE TABLE ct_tree.\"Order\" (id serial PRIMARY KEY, who int REFERENCES ct_tree.people (id), total numeric CHECK (total >= 0))",
        "CREATE INDEX order_who ON ct_tree.\"Order\" (who)",
        "COMMENT ON TABLE ct_tree.people IS 'everyone'",
        "CREATE VIEW ct_tree.big AS SELECT * FROM ct_tree.\"Order\" WHERE total > 100",
        "CREATE MATERIALIZED VIEW ct_tree.totals AS SELECT who, sum(total) FROM ct_tree.\"Order\" GROUP BY who",
        "CREATE FUNCTION ct_tree.add(a int, b int) RETURNS int LANGUAGE sql AS 'SELECT a + b'",
        "CREATE PROCEDURE ct_tree.noop() LANGUAGE sql AS 'SELECT 1'",
        "CREATE SEQUENCE ct_tree.seq",
        "CREATE FUNCTION ct_tree.touch() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
        "CREATE TRIGGER touch_it BEFORE INSERT OR UPDATE ON ct_tree.people FOR EACH ROW EXECUTE FUNCTION ct_tree.touch()",
    ] {
        run(&*db, sql).await;
    }

    let roots = db.children(&[]).await.unwrap();
    let root_ids = ids(&roots);
    assert!(root_ids.contains(&"ct_tree") && root_ids.contains(&"public"));
    assert!(!root_ids.iter().any(|i| i.starts_with("pg_")), "{root_ids:?}");
    assert_eq!(root_ids[root_ids.len() - 3..], ["@system", "@databases", "@version"]);
    assert!(roots.last().unwrap().label.starts_with("PostgreSQL "));
    assert_eq!(ids(&db.children(&path(&["@system"])).await.unwrap()), ["pg_catalog", "information_schema"]);
    let dbs = db.children(&path(&["@databases"])).await.unwrap();
    assert!(dbs.iter().any(|d| d.detail.as_deref().is_some_and(|x| x.starts_with("current"))), "{dbs:?}");

    let folders = db.children(&path(&["ct_tree"])).await.unwrap();
    assert_eq!(ids(&folders), ["@tables", "@views", "@matviews", "@functions", "@sequences"]);
    assert_eq!(folders[0].detail.as_deref(), Some("2"));
    assert_eq!(folders[3].detail.as_deref(), Some("3"));

    let tables = db.children(&path(&["ct_tree", "@tables"])).await.unwrap();
    assert_eq!(ids(&tables), ["Order", "people"]);
    let order = &tables[0];
    assert_eq!(order.query.as_deref(), Some("SELECT * FROM ct_tree.\"Order\" LIMIT 100"));
    let labels: Vec<&str> = order.actions.iter().map(|a| a.label.as_str()).collect();
    assert_eq!(labels, ["Count rows", "Columns", "Indexes", "Constraints", "Size", "DDL"]);
    for action in tables.iter().flat_map(|t| &t.actions) {
        run(&*db, &action.query).await;
    }
    let people_ddl = &tables[1].actions.last().unwrap().query;
    match run(&*db, people_ddl).await.pop() {
        Some(Output::Text { text, filetype }) => {
            assert_eq!(filetype.as_deref(), Some("sql"));
            assert!(
                text.starts_with("CREATE TABLE ct_tree.people (\n    id integer GENERATED ALWAYS AS IDENTITY NOT NULL"),
                "{text}"
            );
            assert!(text.contains("name text DEFAULT 'x'::text NOT NULL"), "{text}");
            assert!(text.contains("CONSTRAINT people_pkey PRIMARY KEY (id)"), "{text}");
            assert!(text.contains("CREATE TRIGGER touch_it BEFORE INSERT OR UPDATE ON ct_tree.people"), "{text}");
            assert!(text.contains("COMMENT ON TABLE ct_tree.people IS 'everyone';"), "{text}");
        },
        other => panic!("{other:?}"),
    }
    let order_ddl = &order.actions.last().unwrap().query;
    match run(&*db, order_ddl).await.pop() {
        Some(Output::Text { text, .. }) => {
            assert!(text.contains("FOREIGN KEY (who) REFERENCES ct_tree.people(id)"), "{text}");
            assert!(text.contains("CREATE INDEX order_who ON ct_tree.\"Order\" USING btree (who);"), "{text}");
        },
        other => panic!("{other:?}"),
    }

    let parts = db.children(&path(&["ct_tree", "@tables", "Order"])).await.unwrap();
    assert_eq!(ids(&parts), ["@columns", "@indexes", "@constraints"]);
    let cols = db.children(&path(&["ct_tree", "@tables", "Order", "@columns"])).await.unwrap();
    assert_eq!(ids(&cols), ["id", "who", "total"]);
    assert!(cols[0].detail.as_deref().unwrap().starts_with("integer PK default nextval("), "{cols:?}");
    assert_eq!(cols[1].detail.as_deref(), Some("integer"));
    let idx = db.children(&path(&["ct_tree", "@tables", "Order", "@indexes"])).await.unwrap();
    assert_eq!(ids(&idx), ["Order_pkey", "order_who"]);
    assert_eq!(idx[0].detail.as_deref(), Some("primary btree (id)"));
    for node in &idx {
        assert!(matches!(&run(&*db, node.query.as_deref().unwrap()).await[0], Output::Text { .. }));
    }
    let cons = db.children(&path(&["ct_tree", "@tables", "Order", "@constraints"])).await.unwrap();
    assert_eq!(cons.len(), 3);
    for node in &cons {
        assert!(
            matches!(&run(&*db, node.query.as_deref().unwrap()).await[0], Output::Text { text, .. } if text.starts_with("ALTER TABLE"))
        );
    }
    let people = db.children(&path(&["ct_tree", "@tables", "people"])).await.unwrap();
    assert_eq!(ids(&people), ["@columns", "@indexes", "@constraints", "@triggers"]);
    let trg = db.children(&path(&["ct_tree", "@tables", "people", "@triggers"])).await.unwrap();
    assert_eq!((trg[0].id.as_str(), trg[0].detail.as_deref()), ("touch_it", Some("BEFORE INSERT OR UPDATE")));
    run(&*db, trg[0].query.as_deref().unwrap()).await;

    let views = db.children(&path(&["ct_tree", "@views"])).await.unwrap();
    assert_eq!(ids(&views), ["big"]);
    for action in &views[0].actions {
        run(&*db, &action.query).await;
    }
    assert_eq!(ids(&db.children(&path(&["ct_tree", "@views", "big"])).await.unwrap()), ["@columns"]);
    let mv = db.children(&path(&["ct_tree", "@matviews"])).await.unwrap();
    assert_eq!(ids(&mv), ["totals"]);
    for action in &mv[0].actions {
        run(&*db, &action.query).await;
    }
    assert_eq!(
        ids(&db.children(&path(&["ct_tree", "@matviews", "totals", "@columns"])).await.unwrap()),
        ["who", "sum"]
    );

    let funcs = db.children(&path(&["ct_tree", "@functions"])).await.unwrap();
    let labels: Vec<&str> = funcs.iter().map(|f| f.label.as_str()).collect();
    assert_eq!(labels, ["add(a integer, b integer)", "noop()", "touch()"]);
    assert_eq!(funcs[0].detail.as_deref(), Some("→ integer"));
    assert_eq!(funcs[1].detail.as_deref(), Some("procedure"));
    assert!(
        matches!(&run(&*db, funcs[0].query.as_deref().unwrap()).await[0], Output::Text { text, .. } if text.contains("CREATE OR REPLACE FUNCTION ct_tree.add"))
    );
    let seqs = db.children(&path(&["ct_tree", "@sequences"])).await.unwrap();
    assert!(ids(&seqs).contains(&"seq"));
    run(&*db, seqs[0].query.as_deref().unwrap()).await;

    // System schemas browse like the others.
    let sys = db.children(&path(&["@system", "pg_catalog", "@views"])).await.unwrap();
    assert!(ids(&sys).contains(&"pg_stat_activity"));
    let cols = db
        .children(&path(&["@system", "pg_catalog", "@views", "pg_stat_activity", "@columns"]))
        .await
        .unwrap();
    assert!(ids(&cols).contains(&"pid"));

    let items = db.completions().await.unwrap();
    let has = |label: &str, detail: &str| items.iter().any(|c| c.label == label && c.detail.as_deref() == Some(detail));
    assert!(items.iter().any(|c| c.label == "ct_tree"));
    assert!(has("ct_tree.people", "ct_tree.people"), "{:?}", &items[..items.len().min(20)]);
    assert!(has("name", "people.name text"));
    assert!(items.iter().any(|c| c.label == "add"));
    assert!(items.len() <= 5000);

    run(&*db, "DROP SCHEMA ct_tree CASCADE").await;
}

/// TLS modes, when the server has TLS on and `CONDUIT_TEST_POSTGRES_CA` names
/// the CA (PEM) that signed its certificate (for `localhost`).
#[tokio::test(flavor = "multi_thread")]
async fn tls() {
    let Some(url) = url() else { return };
    let Some(ca) = std::env::var("CONDUIT_TEST_POSTGRES_CA").ok() else {
        eprintln!("CONDUIT_TEST_POSTGRES_CA is not set: skipping");
        return;
    };
    let base = ConnUrl::parse(&url).unwrap();
    let port = base.host().and_then(|h| h.port).unwrap_or(5432);
    let user = base.user.clone().unwrap_or_else(|| "postgres".into());
    let at = |host: &str, params: &str| format!("postgres://{user}@{host}:{port}/postgres?{params}");
    async fn encrypted(url: &str) -> abstract_conduit::core::Result<Value> {
        let db = connect(url).await?;
        let t = table(run_max(&*db, "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()", 1).await?);
        Ok(t.rows[0][0].clone())
    }
    assert_eq!(encrypted(&at("127.0.0.1", "sslmode=disable")).await.unwrap(), Value::Bool(false));
    assert_eq!(encrypted(&at("127.0.0.1", "sslmode=prefer")).await.unwrap(), Value::Bool(true));
    assert_eq!(encrypted(&at("127.0.0.1", "sslmode=require")).await.unwrap(), Value::Bool(true));
    assert_eq!(
        encrypted(&at("127.0.0.1", &format!("sslmode=verify-ca&sslrootcert={ca}"))).await.unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        encrypted(&at("localhost", &format!("sslmode=verify-full&sslrootcert={ca}"))).await.unwrap(),
        Value::Bool(true)
    );
    // The bundled roots don't know the test CA.
    assert!(matches!(encrypted(&at("localhost", "sslmode=verify-full")).await, Err(Error::Connection(_))));
    // The certificate names localhost and 127.0.0.1, not this.
    let name = std::fs::read_to_string("/etc/hostname").unwrap_or_default().trim().to_owned();
    if !name.is_empty() && name != "localhost" {
        let wrong = at(&name, &format!("sslmode=verify-full&sslrootcert={ca}"));
        if let Err(e) = encrypted(&wrong).await {
            assert!(matches!(e, Error::Connection(_)), "{e}");
        }
        // verify-ca doesn't care about the name.
        let _ = encrypted(&at(&name, &format!("sslmode=verify-ca&sslrootcert={ca}"))).await;
    }
}
