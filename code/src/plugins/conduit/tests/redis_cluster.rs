//! Against a real cluster (3 masters at least):
//! `CONDUIT_TEST_REDIS_CLUSTER_URL=redis+cluster://127.0.0.1:7000,127.0.0.1:7001`
//! (skipped when unset). Keys live under a prefix unique to the run (deleted
//! afterwards).
#![cfg(feature = "redis")]

use std::{collections::HashSet, sync::Arc, time::Duration};

use abstract_conduit::core::{ConnUrl, Driver, Error, Exec, NodeKind, Output, Sink, Table, Value};
use abstract_conduit::drivers::redis::{DRIVER, RedisDriver};

fn url() -> Option<String> {
    let url = std::env::var("CONDUIT_TEST_REDIS_CLUSTER_URL").ok();
    if url.is_none() {
        eprintln!("skipped: set CONDUIT_TEST_REDIS_CLUSTER_URL=redis+cluster://127.0.0.1:7000");
    }
    url
}

async fn connect(url: &str) -> Box<dyn Driver> {
    (DRIVER.connect)(ConnUrl::parse(url).unwrap()).await.unwrap()
}

async fn run_max(d: &dyn Driver, stmt: &str, max: usize) -> Result<Vec<Output>, Error> {
    let (sink, kept) = Sink::collect();
    d.execute(stmt, &Exec { sink, max_rows: max }).await?;
    Ok(kept.lock().unwrap().clone())
}

async fn run(d: &dyn Driver, stmt: &str) -> Vec<Output> {
    run_max(d, stmt, 1000).await.unwrap_or_else(|e| panic!("{stmt}: {e}"))
}

fn table(out: &[Output]) -> &Table {
    out.iter()
        .find_map(|o| match o {
            Output::Table(t) => Some(t),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no table in {out:?}"))
}

fn columns(t: &Table) -> Vec<&str> {
    t.columns.iter().map(|c| c.name.as_str()).collect()
}

fn prefix(test: &str) -> String {
    format!("conduit-test-{}-{test}", std::process::id())
}

async fn cleanup(d: &dyn Driver, p: &str) {
    let out = run_max(d, &format!("find {p}*"), 100_000).await.unwrap();
    for row in &table(&out).rows {
        run(d, &format!("DEL \"{}\"", row[1].cell())).await;
    }
}

/// The distinct values of column `i`.
fn distinct(t: &Table, i: usize) -> HashSet<String> {
    t.rows.iter().map(|r| r[i].cell()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn routes_and_fans_out() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let d = d.as_ref();
    let p = prefix("fan");
    // Keys spread over every slot range.
    for i in 0..30 {
        run(d, &format!("SET {p}:{i} v{i}")).await;
    }
    let out = run(d, &format!("GET {p}:17")).await;
    assert_eq!(table(&out).rows[0][0], Value::text("v17"));
    // Cross-slot MGET, split by the client.
    let out = run(d, &format!("MGET {p}:1 {p}:2 {p}:3")).await;
    assert_eq!(table(&out).rows[2], vec![Value::text(format!("{p}:3")), Value::text("v3")]);

    let out = run(d, &format!("KEYS {p}:*")).await;
    let t = table(&out);
    assert_eq!(columns(t), vec!["node", "key"]);
    assert_eq!(t.rows.len(), 30);
    assert!(distinct(t, 0).len() >= 3, "keys on every master: {:?}", distinct(t, 0));

    let out = run(d, &format!("SCAN 0 MATCH {p}:* COUNT 5")).await;
    assert!(matches!(&out[0], Output::Notice(_)));
    let t = table(&out);
    assert_eq!(t.rows.len(), 30);
    assert!(distinct(t, 0).len() >= 3);
    let out = run_max(d, &format!("SCAN 0 MATCH {p}:*"), 10).await.unwrap();
    assert!(table(&out).truncated);

    let out = run(d, "DBSIZE").await;
    let t = table(&out);
    assert_eq!(t.rows.last().unwrap()[0], Value::text("total"));
    assert!(t.rows.len() >= 4);
    let out = run(d, "INFO keyspace").await;
    assert!(matches!(&out[0], Output::Text { text, .. } if text.matches("# Node").count() >= 3));
    let out = run(d, "PING").await;
    assert!(table(&out).rows.iter().all(|r| r[1] == Value::text("PONG")));

    let out = run(d, "CLUSTER NODES").await;
    let t = table(&out);
    assert!(t.rows.len() >= 3);
    assert_eq!(columns(t)[..2], ["address", "role"]);
    let out = run(d, "CLUSTER SHARDS").await;
    assert!(table(&out).rows.len() >= 3);
    let out = run(d, "CLUSTER SLOTS").await;
    assert_eq!(columns(table(&out)), vec!["start", "end", "master", "replicas"]);
    let out = run(d, "CLUSTER INFO").await;
    assert!(table(&out).rows.iter().any(|r| r[0] == Value::text("cluster_state")));

    // One node, by address.
    let node = table(&run(d, "DBSIZE").await).rows[0][0].cell();
    let out = run(d, &format!("@{node} DBSIZE")).await;
    assert!(matches!(&out[0], Output::Status(s) if s.starts_with("(integer)")));

    let out = run(d, &format!("show {p}:5")).await;
    assert_eq!(table(&out).rows[0][0], Value::text("v5"));

    assert!(matches!(run_max(d, "SELECT 1", 10).await, Err(Error::Unsupported(_))));
    assert_eq!(run(d, "SELECT 0").await, vec![Output::status("OK")]);
    assert!(matches!(run_max(d, "@2 GET x", 10).await, Err(Error::Unsupported(_))));
    assert!(matches!(run_max(d, "MULTI", 10).await, Err(Error::Unsupported(_))));
    let e = run_max(d, &format!("HGETALL {p}:1"), 10).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.starts_with("WRONGTYPE")), "{e:?}");

    let out = run(d, &format!("find {p}:1*")).await;
    assert_eq!(table(&out).rows.len(), 11);
    cleanup(d, &p).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tree_and_completions() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let d = d.as_ref();
    let p = prefix("tree");
    for k in ["a:1", "a:2", "b:1", "c"] {
        run(d, &format!("SET {p}:{k} x")).await;
    }
    let roots = d.children(&[]).await.unwrap();
    let ids: Vec<&str> = roots.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, vec!["server", "nodes", "db0"]);
    let nodes = d.children(&["nodes".to_owned()]).await.unwrap();
    assert!(nodes.len() >= 3 && nodes.iter().all(|n| n.kind == NodeKind::Server));
    let out = run(d, nodes[0].query.as_deref().unwrap()).await;
    assert!(matches!(&out[0], Output::Text { .. }));

    let top = d.children(&["db0".to_owned()]).await.unwrap();
    let folder = top.iter().find(|n| n.id == format!("{p}:")).expect("prefix folder");
    assert_eq!(folder.detail.as_deref(), Some("4 keys"));
    let level = d.children(&["db0".to_owned(), format!("{p}:")]).await.unwrap();
    let got: Vec<(&str, Option<&str>)> = level.iter().map(|n| (n.label.as_str(), n.detail.as_deref())).collect();
    assert_eq!(got, vec![("a", Some("2 keys")), ("b", Some("1 key")), ("c", Some("string"))]);
    let out = run(d, level[0].query.as_deref().unwrap()).await;
    assert_eq!(table(&out).rows.len(), 2);

    let completions = d.completions().await.unwrap();
    assert!(completions.iter().any(|c| c.label == "CLUSTER NODES"));
    assert!(completions.iter().any(|c| c.label == format!("{p}:c")));
    cleanup(d, &p).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_url_to_a_node_becomes_a_cluster() {
    let Some(url) = url() else { return };
    let first = ConnUrl::parse(&url).unwrap().hosts[0].address(6379);
    let d = RedisDriver::connect(ConnUrl::parse(&format!("redis://{first}")).unwrap()).await.unwrap();
    assert!(d.is_cluster());
    let d = RedisDriver::connect(ConnUrl::parse(&format!("redis://{first}?cluster=false")).unwrap())
        .await
        .unwrap();
    assert!(!d.is_cluster());
    // A key on another node: MOVED, with a hint.
    let mut moved = false;
    for i in 0..20 {
        if let Err(Error::Query(m)) = run_max(&d, &format!("GET probe{i}"), 10).await {
            assert!(m.starts_with("MOVED") && m.contains("redis+cluster://"), "{m}");
            moved = true;
            break;
        }
    }
    assert!(moved);
}

#[tokio::test(flavor = "multi_thread")]
async fn subscriptions() {
    let Some(url) = url() else { return };
    let d: Arc<dyn Driver> = Arc::from(connect(&url).await);
    let ch = prefix("chan");
    for (sub, publish) in [("SUBSCRIBE", "PUBLISH"), ("SSUBSCRIBE", "SPUBLISH"), ("PSUBSCRIBE", "PUBLISH")] {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sink = Sink::new(move |o| {
            let more = !matches!(o, Output::Messages(_));
            let _ = tx.send(o);
            more
        });
        let d2 = d.clone();
        let name = if sub == "PSUBSCRIBE" { format!("{ch}*") } else { ch.clone() };
        let stmt = format!("{sub} {name}");
        let task = tokio::spawn(async move { d2.execute(&stmt, &Exec::new(sink)).await });
        let ready = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ready, Output::Notice(_)), "{sub}: {ready:?}");
        // Publish until it arrives (a subscription confirms asynchronously).
        let msgs = loop {
            run(d.as_ref(), &format!("{publish} {ch} hello")).await;
            if let Ok(Some(o)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
                break o;
            }
        };
        let Output::Messages(msgs) = msgs else { panic!("{msgs:?}") };
        assert_eq!((msgs[0].source.as_str(), &msgs[0].payload), (ch.as_str(), &Value::text("hello")), "{sub}");
        tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap().unwrap();
    }
}
