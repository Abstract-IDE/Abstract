//! Against a real server: `CONDUIT_TEST_REDIS_URL=redis://127.0.0.1:6379`
//! (skipped when unset). Uses databases 0, 3 and 9, and keys under a prefix
//! unique to the run (deleted afterwards).
#![cfg(feature = "redis")]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use abstract_conduit::core::{CompletionKind, ConnUrl, Driver, Error, Exec, NodeKind, Output, Sink, Table, Value};
use abstract_conduit::drivers::redis::DRIVER;

fn url() -> Option<String> {
    let url = std::env::var("CONDUIT_TEST_REDIS_URL").ok();
    if url.is_none() {
        eprintln!("skipped: set CONDUIT_TEST_REDIS_URL=redis://127.0.0.1:6379");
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

/// A key prefix unique to this run and test.
fn prefix(test: &str) -> String {
    format!("conduit-test-{}-{test}", std::process::id())
}

async fn cleanup(d: &dyn Driver, db: i64, p: &str) {
    let found = run_max(d, &format!("@{db} find {p}*"), 100_000).await.unwrap();
    if let Some(Output::Table(t)) = found.first() {
        for row in &t.rows {
            run(d, &format!("@{db} DEL \"{}\"", row[0].cell())).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn renders_replies() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let d = d.as_ref();
    let p = prefix("render");

    assert_eq!(run(d, &format!("SET {p}:s \"hello world\"")).await, vec![Output::status("OK")]);
    let out = run(d, &format!("get {p}:s")).await;
    assert_eq!(table(&out).rows, vec![vec![Value::text("hello world")]]);
    assert_eq!(run(d, &format!("GET {p}:missing")).await, vec![Output::status("(nil)")]);
    assert_eq!(run(d, &format!("INCRBY {p}:n 3")).await, vec![Output::status("(integer) 3")]);

    run(d, &format!(r#"SET {p}:json '{{"a":[1,2],"b":"x"}}'"#)).await;
    let out = run(d, &format!("GET {p}:json")).await;
    assert!(matches!(&out[0], Output::Text { filetype: Some(f), text } if f == "json" && text.contains("\n  \"a\"")));

    run(d, &format!("HSET {p}:h f1 v1 f2 v2")).await;
    let out = run(d, &format!("HGETALL {p}:h")).await;
    let t = table(&out);
    assert_eq!(columns(t), vec!["field", "value"]);
    assert_eq!(t.rows.len(), 2);

    run(d, &format!("ZADD {p}:z 1 a 2.5 b")).await;
    let out = run(d, &format!("ZRANGE {p}:z 0 -1 WITHSCORES")).await;
    let t = table(&out);
    assert_eq!(columns(t), vec!["member", "score"]);
    assert_eq!(t.rows[1], vec![Value::text("b"), Value::Float(2.5)]);

    run(d, &format!("XADD {p}:x 1-1 temp 20 unit c")).await;
    run(d, &format!("XADD {p}:x 1-2 temp 21")).await;
    let out = run(d, &format!("XRANGE {p}:x - +")).await;
    let t = table(&out);
    assert_eq!(columns(t), vec!["id", "temp", "unit"]);
    assert_eq!(t.rows[1][2], Value::Null);

    let out = run(d, "INFO server").await;
    assert!(matches!(&out[0], Output::Text { text, .. } if text.contains("redis_version")));
    let out = run(d, "CONFIG GET maxmemory*").await;
    assert_eq!(columns(table(&out)), vec!["parameter", "value"]);
    let out = run(d, "CLIENT LIST").await;
    assert!(columns(table(&out)).contains(&"addr"));

    // show, by type.
    let out = run(d, &format!("show {p}:h")).await;
    let t = table(&out);
    assert_eq!(columns(t), vec!["field", "value"]);
    assert!(t.title.as_deref().is_some_and(|s| s.contains("hash, 2 fields")));
    let out = run(d, &format!("show {p}:z")).await;
    assert_eq!(columns(table(&out)), vec!["member", "score"]);
    let out = run(d, &format!("SHOW {p}:x")).await;
    assert!(table(&out).title.as_deref().is_some_and(|s| s.contains("stream, 2 entries")));
    let out = run(d, &format!("show {p}:json")).await;
    assert!(matches!(&out[0], Output::Text { filetype: Some(f), .. } if f == "json"));
    let out = run(d, &format!("show {p}:missing")).await;
    assert!(matches!(&out[0], Output::Status(s) if s.starts_with("(nil)")));

    let out = run(d, &format!("find {p}:*")).await;
    assert_eq!(table(&out).rows.len(), 6);
    let out = run(d, &format!("find {p}:* TYPE hash")).await;
    assert_eq!(table(&out).rows, vec![vec![Value::text(format!("{p}:h"))]]);

    cleanup(d, 0, &p).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn errors() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let d = d.as_ref();
    let p = prefix("errors");
    run(d, &format!("SET {p}:s v")).await;
    let e = run_max(d, &format!("HGETALL {p}:s"), 10).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.starts_with("WRONGTYPE")), "{e:?}");
    let e = run_max(d, "NOSUCHCOMMAND x", 10).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("unknown command")), "{e:?}");
    assert!(matches!(run_max(d, "GET \"open", 10).await, Err(Error::Parse(_))));
    assert!(matches!(run_max(d, "HELLO 3", 10).await, Err(Error::Unsupported(_))));
    assert!(matches!(run_max(d, "show", 10).await, Err(Error::Parse(_))));
    // Still usable.
    assert_eq!(run(d, "PING").await, vec![Output::status("PONG")]);
    // A transaction's failed command stays a cell.
    run(d, "MULTI").await;
    run(d, &format!("INCR {p}:s")).await;
    run(d, "PING").await;
    let out = run(d, "EXEC").await;
    let t = table(&out);
    assert!(t.rows[0][1].cell().starts_with("(error) ERR"), "{t:?}");
    assert_eq!(t.rows[1][1], Value::text("PONG"));
    cleanup(d, 0, &p).await;

    let bad = (DRIVER.connect)(ConnUrl::parse("redis://127.0.0.1:1?timeout=1").unwrap()).await;
    assert!(matches!(bad, Err(Error::Connection(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn truncates() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let d = d.as_ref();
    let p = prefix("trunc");
    let items: Vec<String> = (0..50).map(|i| i.to_string()).collect();
    run(d, &format!("RPUSH {p}:l {}", items.join(" "))).await;
    let out = run_max(d, &format!("LRANGE {p}:l 0 -1"), 10).await.unwrap();
    let t = table(&out);
    assert_eq!((t.rows.len(), t.truncated), (10, true));
    assert_eq!(columns(t), vec!["index", "value"]);
    let out = run_max(d, &format!("show {p}:l"), 10).await.unwrap();
    let t = table(&out);
    assert_eq!((t.rows.len(), t.truncated), (10, true));
    let out = run_max(d, &format!("show {p}:l"), 100).await.unwrap();
    assert!(!table(&out).truncated);
    cleanup(d, 0, &p).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn select_is_remembered() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let d = d.as_ref();
    let p = prefix("select");
    assert_eq!(run(d, "SELECT 9").await, vec![Output::status("OK")]);
    run(d, &format!("SET {p}:k nine")).await;
    run(d, "select 0").await;
    assert_eq!(run(d, &format!("GET {p}:k")).await, vec![Output::status("(nil)")]);
    let out = run(d, &format!("@9 GET {p}:k")).await;
    assert_eq!(table(&out).rows[0][0], Value::text("nine"));
    // A bad index is refused and changes nothing.
    let e = run_max(d, "SELECT 999", 10).await.unwrap_err();
    assert!(matches!(e, Error::Query(_)), "{e:?}");
    assert_eq!(run(d, &format!("GET {p}:k")).await, vec![Output::status("(nil)")]);
    run(d, "SELECT 9").await;
    assert_eq!(table(&run(d, &format!("GET {p}:k")).await).rows[0][0], Value::text("nine"));
    cleanup(d, 9, &p).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_commands_get_their_own_connection() {
    let Some(url) = url() else { return };
    let d: Arc<dyn Driver> = Arc::from(connect(&url).await);
    let p = prefix("block");
    let started = std::time::Instant::now();
    let out = run(d.as_ref(), &format!("XREAD BLOCK 200 STREAMS {p}:none $")).await;
    assert_eq!(out, vec![Output::status("(nil)")]);
    assert!(started.elapsed() >= Duration::from_millis(150));

    let d2 = d.clone();
    let key = format!("{p}:q");
    let pop = tokio::spawn(async move { run(d2.as_ref(), &format!("BLPOP {key} 5")).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Not stuck behind the BLPOP.
    assert_eq!(run(d.as_ref(), "PING").await, vec![Output::status("PONG")]);
    run(d.as_ref(), &format!("RPUSH {p}:q job")).await;
    let out = pop.await.unwrap();
    assert_eq!(table(&out).rows[1][1], Value::text("job"));
}

#[tokio::test(flavor = "multi_thread")]
async fn children_and_completions() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let d = d.as_ref();
    let p = prefix("tree");
    for k in ["user:1:name", "user:1:email", "user:2:name", "plain"] {
        run(d, &format!("@3 SET {p}:{k} x")).await;
    }
    run(d, &format!("@3 HSET {p}:user:1:profile a b")).await;
    run(d, &format!("@3 EXPIRE {p}:plain 100")).await;

    let roots = d.children(&[]).await.unwrap();
    assert_eq!(roots[0].kind, NodeKind::Info);
    let db3 = roots.iter().find(|n| n.id == "db3").expect("db3");
    assert_eq!(db3.kind, NodeKind::Database);
    assert!(db3.detail.as_deref().is_some_and(|s| s.ends_with("keys")));
    assert!(roots.iter().any(|n| n.id == "db0"));

    let path = |parts: &[&str]| -> Vec<String> { parts.iter().map(|s| (*s).to_owned()).collect() };
    let top = d.children(&path(&["db3"])).await.unwrap();
    let group = top.iter().find(|n| n.id == format!("{p}:")).expect("prefix folder");
    assert_eq!((group.kind, group.detail.as_deref()), (NodeKind::Folder, Some("5 keys")));

    let p1 = format!("{p}:");
    let level = d.children(&path(&["db3", &p1])).await.unwrap();
    let labels: Vec<&str> = level.iter().map(|n| n.label.as_str()).collect();
    assert_eq!(labels, vec!["user", "plain"]);
    let plain = &level[1];
    assert_eq!(plain.kind, NodeKind::Key);
    assert!(plain.detail.as_deref().is_some_and(|s| s.starts_with("string · ttl")), "{plain:?}");
    assert_eq!(plain.query.as_deref(), Some(format!("@3 show {p}:plain").as_str()));

    let p2 = format!("{p}:user:");
    let p3 = format!("{p}:user:1:");
    let users = d.children(&path(&["db3", &p1, &p2])).await.unwrap();
    assert_eq!(users.iter().map(|n| n.label.as_str()).collect::<Vec<_>>(), vec!["1", "2"]);
    let one = d.children(&path(&["db3", &p1, &p2, &p3])).await.unwrap();
    let details: Vec<(&str, &str)> = one.iter().map(|n| (n.label.as_str(), n.detail.as_deref().unwrap())).collect();
    assert_eq!(details, vec![("email", "string"), ("name", "string"), ("profile", "hash")]);
    // The node's query runs.
    let out = run(d, one[2].query.as_deref().unwrap()).await;
    assert_eq!(columns(table(&out)), vec!["field", "value"]);
    for a in &one[2].actions {
        run(d, &a.query).await;
    }

    run(d, &format!("SET {p}:completion x")).await;
    let completions = d.completions().await.unwrap();
    let get = completions.iter().find(|c| c.label == "GET").expect("GET");
    assert_eq!(get.kind, CompletionKind::Command);
    assert!(get.detail.as_deref().is_some_and(|s| s.contains("key")), "{get:?}");
    assert!(completions.iter().any(|c| c.label == "CONFIG GET"));
    assert!(completions.iter().any(|c| c.label == "show"));
    assert!(completions.iter().any(|c| c.kind == CompletionKind::Key && c.label == format!("{p}:completion")));
    cleanup(d, 3, &p).await;
    cleanup(d, 0, &p).await;
}

/// A sink forwarding outputs to a channel, saying "stop" after `stop_after`
/// message batches.
fn channel_sink(stop_after: usize) -> (Sink, tokio::sync::mpsc::UnboundedReceiver<Output>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let batches = Mutex::new(0);
    let sink = Sink::new(move |o| {
        let is_msg = matches!(o, Output::Messages(_));
        let _ = tx.send(o);
        if is_msg {
            let mut n = batches.lock().unwrap();
            *n += 1;
            return *n < stop_after;
        }
        true
    });
    (sink, rx)
}

#[tokio::test(flavor = "multi_thread")]
async fn subscribe_streams_until_stopped() {
    let Some(url) = url() else { return };
    let d: Arc<dyn Driver> = Arc::from(connect(&url).await);
    let ch = prefix("chan");
    for (cmd, publish) in [("SUBSCRIBE", ch.clone()), ("PSUBSCRIBE", format!("{ch}*"))] {
        let (sink, mut rx) = channel_sink(1);
        let d2 = d.clone();
        let stmt = format!("{cmd} {publish}");
        let sub = tokio::spawn(async move { d2.execute(&stmt, &Exec::new(sink)).await });
        let ready = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ready, Output::Notice(_)), "{ready:?}");
        run(d.as_ref(), &format!("PUBLISH {ch} \"hi there\"")).await;
        let msgs = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
        let Output::Messages(msgs) = msgs else { panic!("{msgs:?}") };
        assert_eq!(msgs[0].source, ch);
        assert_eq!(msgs[0].payload, Value::text("hi there"));
        assert!(msgs[0].timestamp.is_some());
        if cmd == "PSUBSCRIBE" {
            assert_eq!(msgs[0].headers, vec![("pattern".to_owned(), Value::text(format!("{ch}*")))]);
        }
        // The sink said stop: the run ends by itself.
        tokio::time::timeout(Duration::from_secs(5), sub).await.unwrap().unwrap().unwrap();
    }

    // MONITOR, stopped after the first batch.
    let (sink, mut rx) = channel_sink(1);
    let d2 = d.clone();
    let mon = tokio::spawn(async move { d2.execute("MONITOR", &Exec::new(sink)).await });
    assert!(matches!(rx.recv().await, Some(Output::Notice(_))));
    run(d.as_ref(), "ECHO monitored").await;
    let msgs = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    assert!(matches!(msgs, Output::Messages(m) if !m.is_empty()));
    tokio::time::timeout(Duration::from_secs(5), mon).await.unwrap().unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn tls() {
    let Ok(url) = std::env::var("CONDUIT_TEST_REDIS_TLS_URL") else {
        eprintln!("skipped: set CONDUIT_TEST_REDIS_TLS_URL=rediss://localhost:6380?tls_ca=ca.pem");
        return;
    };
    let d = connect(&url).await;
    assert_eq!(run(d.as_ref(), "PING").await, vec![Output::status("PONG")]);
}
