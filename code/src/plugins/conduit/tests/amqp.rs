//! Against a real broker: set `CONDUIT_TEST_AMQP_URL` (e.g.
//! `amqp://guest:guest@127.0.0.1:55672/%2f?management=http://127.0.0.1:55673`;
//! the management URL may be left to its default). Each test passes with a
//! note when it is unset.
#![cfg(feature = "amqp")]

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use abstract_conduit::core::{ConnUrl, Driver, Error, Exec, Message, NodeKind, Output, Sink, Value};
use abstract_conduit::drivers::amqp::DRIVER;

fn url() -> Option<String> {
    let v = std::env::var("CONDUIT_TEST_AMQP_URL").ok().filter(|v| !v.is_empty());
    if v.is_none() {
        eprintln!("skipped: CONDUIT_TEST_AMQP_URL is not set");
    }
    v
}

async fn connect(url: &str) -> Box<dyn Driver> {
    (DRIVER.connect)(ConnUrl::parse(url).unwrap()).await.unwrap()
}

async fn run(d: &dyn Driver, stmt: &str) -> abstract_conduit::core::Result<Vec<Output>> {
    let (sink, kept) = Sink::collect();
    d.execute(stmt, &Exec::new(sink)).await?;
    Ok(kept.lock().unwrap().clone())
}

fn messages(out: &[Output]) -> Vec<Message> {
    out.iter()
        .filter_map(|o| if let Output::Messages(m) = o { Some(m.clone()) } else { None })
        .flatten()
        .collect()
}

fn table(out: &[Output]) -> abstract_conduit::core::Table {
    out.iter()
        .find_map(|o| if let Output::Table(t) = o { Some(t.clone()) } else { None })
        .expect("a table")
}

fn status(out: &[Output]) -> String {
    out.iter()
        .find_map(|o| match o {
            Output::Status(s) | Output::Notice(s) => Some(s.clone()),
            _ => None,
        })
        .expect("a status")
}

fn uniq() -> String {
    format!(
        "{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() % 1_000_000_000
    )
}

fn header<'a>(m: &'a Message, k: &str) -> Option<&'a Value> {
    m.headers.iter().find(|(n, _)| n == k).map(|(_, v)| v)
}

/// How many messages `queue` holds, by peeking at all of them (which
/// leaves them there).
async fn count(d: &dyn Driver, queue: &str) -> usize {
    messages(&run(d, &format!("consume {queue}")).await.unwrap()).len()
}

/// Wait until the management API lists `queue` with `want` messages and no
/// consumers (its statistics lag by a few seconds).
async fn listed(d: &dyn Driver, queue: &str, want: i64) {
    let mut last = None;
    for _ in 0..60 {
        let t = table(&run(d, "queues").await.unwrap());
        if let Some(row) = t.rows.iter().find(|r| r[0] == Value::text(queue)) {
            if row[2] == Value::Int(want) && row[5] == Value::Int(0) {
                return;
            }
            last = Some(row.clone());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("queue {queue} never listed with {want} messages and no consumers: {last:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn declare_publish_peek_ack() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let q = format!("conduit.q.{}", uniq());
    let ex = format!("conduit.ex.{}", uniq());
    assert!(
        status(&run(&*d, &format!("declare queue {q} --durable --arg x-max-length=100")).await.unwrap())
            .contains("declared")
    );
    run(&*d, &format!("declare exchange {ex} topic")).await.unwrap();
    run(&*d, &format!("bind {q} {ex} orders.*")).await.unwrap();

    let out = run(
        &*d,
        &format!(
            r#"publish {ex} orders.new {{"id": 1}} --header tenant=a --content-type application/json --persistent"#
        ),
    )
    .await
    .unwrap();
    assert!(status(&out).starts_with("published"), "{out:?}");
    run(&*d, &format!(r#"pub "" {q} second --message-id m2"#)).await.unwrap();
    run(&*d, &format!("pub {ex} orders.old third")).await.unwrap();
    // Unroutable: reported.
    let out = run(&*d, &format!("pub {ex} nobody.listens x")).await.unwrap();
    assert!(matches!(&out[0], Output::Notice(n) if n.contains("NO_ROUTE")), "{out:?}");

    // Peek: messages come back to the queue.
    let got = messages(&run(&*d, &format!("consume {q} --limit 2")).await.unwrap());
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].payload, Value::Json(serde_json::json!({"id": 1})));
    assert_eq!(got[0].key, Some(Value::text("orders.new")));
    assert_eq!(header(&got[0], "tenant"), Some(&Value::text("a")));
    assert_eq!(header(&got[0], "content-type"), Some(&Value::text("application/json")));
    assert_eq!(header(&got[0], "delivery-mode"), Some(&Value::Int(2)));
    assert!(got[0].timestamp.unwrap() > 1_700_000_000_000);
    assert_eq!(header(&got[1], "message-id"), Some(&Value::text("m2")));
    assert_eq!(count(&*d, &q).await, 3);

    // Peeked again: still there, now flagged redelivered.
    let got = messages(&run(&*d, &format!("get {q}")).await.unwrap());
    assert_eq!(got.len(), 1);
    assert_eq!(header(&got[0], "redelivered"), Some(&Value::Bool(true)));
    assert_eq!(count(&*d, &q).await, 3);

    // The whole queue, ending when it is empty (no timeout wait).
    let started = std::time::Instant::now();
    let got = messages(&run(&*d, &format!("consume {q}")).await.unwrap());
    assert_eq!(got.len(), 3);
    assert!(started.elapsed() < Duration::from_secs(3));

    // --ack removes what was shown.
    let got = messages(&run(&*d, &format!("consume {q} --limit 1 --ack")).await.unwrap());
    assert_eq!(got.len(), 1);
    assert_eq!(count(&*d, &q).await, 2);

    // Row limit caps a bounded read and says so.
    let (sink, kept) = Sink::collect();
    d.execute(&format!("consume {q}"), &Exec { sink, max_rows: 1 }).await.unwrap();
    let out = kept.lock().unwrap().clone();
    assert_eq!(messages(&out).len(), 1);
    assert!(out.iter().any(|o| matches!(o, Output::Notice(n) if n.contains("row limit"))));
    assert_eq!(count(&*d, &q).await, 2);

    assert!(status(&run(&*d, &format!("purge {q}")).await.unwrap()).contains("purged 2"));
    let out = run(&*d, &format!("consume {q}")).await.unwrap();
    assert!(status(&out).contains("empty"), "{out:?}");
    // An empty queue with --timeout waits, then reports.
    let started = std::time::Instant::now();
    let out = run(&*d, &format!("consume {q} --timeout 600ms")).await.unwrap();
    assert!(messages(&out).is_empty() && started.elapsed() >= Duration::from_millis(500));

    run(&*d, &format!("unbind {q} {ex} orders.*")).await.unwrap();
    run(&*d, &format!("delete queue {q}")).await.unwrap();
    run(&*d, &format!("delete exchange {ex}")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn follow_peek_requeues_and_stops() {
    let Some(url) = url() else { return };
    let d: Arc<dyn Driver> = connect(&url).await.into();
    let q = format!("conduit.follow.{}", uniq());
    run(&*d, &format!("declare queue {q} --durable")).await.unwrap();
    let seen = Arc::new(AtomicUsize::new(0));
    let f = {
        let (d, q, seen) = (d.clone(), q.clone(), seen.clone());
        tokio::spawn(async move {
            let sink = Sink::new(move |_| seen.fetch_add(1, Ordering::SeqCst) < 1);
            d.execute(&format!("consume {q} --follow"), &Exec::new(sink)).await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    run(&*d, &format!(r#"pub "" {q} one"#)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    run(&*d, &format!(r#"pub "" {q} two"#)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), f).await.expect("follow ended").unwrap().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 2);
    // Both went back.
    assert_eq!(count(&*d, &q).await, 2);

    // Dropping a follow mid-way also leaves the queue as it was.
    let f = {
        let (d, q) = (d.clone(), q.clone());
        tokio::spawn(async move { run(&*d, &format!("consume {q} --follow")).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    f.abort();
    // The dropped read's channel closes in the background; its messages
    // come back once the broker has closed it.
    let mut back = 0;
    for _ in 0..20 {
        back = count(&*d, &q).await;
        if back == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(back, 2);
    // No consumer left behind.
    listed(&*d, &q, 2).await;
    run(&*d, &format!("delete queue {q}")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn listings_tree_and_completions() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let q = format!("conduit.tree.{}", uniq());
    run(&*d, &format!("declare queue {q} --durable")).await.unwrap();
    run(&*d, &format!(r#"pub "" {q} x"#)).await.unwrap();
    listed(&*d, &q, 1).await;

    let t = table(&run(&*d, "exchanges").await.unwrap());
    assert!(t.rows.iter().any(|r| r[0] == Value::text("amq.topic") && r[1] == Value::text("topic")));
    let t = table(&run(&*d, &format!("bindings {q}")).await.unwrap());
    assert_eq!(t.rows[0][0], Value::text("(default)"));
    assert!(!table(&run(&*d, "bindings").await.unwrap()).rows.is_empty());
    run(&*d, "bindings --exchange amq.topic").await.unwrap();
    assert!(!table(&run(&*d, "connections").await.unwrap()).rows.is_empty());
    assert!(matches!(&run(&*d, "overview").await.unwrap()[0], Output::Text { .. }));

    let roots = d.children(&[]).await.unwrap();
    assert_eq!(roots.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["queues", "exchanges", "bindings"]);
    let queues = d.children(&["queues".into()]).await.unwrap();
    let node = queues.iter().find(|n| n.id == q).expect("our queue");
    assert_eq!((node.kind, node.detail.as_deref()), (NodeKind::Queue, Some("1 msgs")));
    // Every query on the node leaves the message in place.
    for query in node.query.iter().chain(node.actions.iter().map(|a| &a.query)).filter(|q| !q.contains("--follow")) {
        run(&*d, query).await.unwrap_or_else(|e| panic!("{query}: {e}"));
    }
    assert_eq!(count(&*d, &q).await, 1);
    let exchanges = d.children(&["exchanges".into()]).await.unwrap();
    let topic = exchanges.iter().find(|n| n.id == "amq.topic").unwrap();
    assert_eq!(topic.detail.as_deref(), Some("topic"));
    run(&*d, topic.query.as_deref().unwrap()).await.unwrap();

    let comps = d.completions().await.unwrap();
    assert!(comps.iter().any(|c| c.label == q));
    assert!(comps.iter().any(|c| c.label == "amq.fanout"));
    run(&*d, &format!("delete queue {q}")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn without_management() {
    let Some(url) = url() else { return };
    let mut u = ConnUrl::parse(&url).unwrap();
    u.params.retain(|(k, _)| k != "management");
    u.params.push(("management".into(), "http://127.0.0.1:1".into()));
    let d = (DRIVER.connect)(u).await.unwrap();
    let e = run(&*d, "queues").await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("not reachable")), "{e:?}");
    let roots = d.children(&[]).await.unwrap();
    assert_eq!(roots[0].kind, NodeKind::Info);
    assert!(d.completions().await.unwrap().iter().any(|c| c.label == "consume"));
    // AMQP itself still works.
    let q = format!("conduit.nomgmt.{}", uniq());
    run(&*d, &format!("declare queue {q} --durable --auto-delete")).await.unwrap();
    run(&*d, &format!("delete queue {q}")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn errors() {
    let Some(url) = url() else { return };
    let d = connect(&url).await;
    let e = run(&*d, "consume no.such.queue.x").await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("NOT_FOUND")), "{e:?}");
    let e = run(&*d, "pub no.such.exchange.x rk x").await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("NOT_FOUND")), "{e:?}");
    // The connection survives a channel error.
    let q = format!("conduit.err.{}", uniq());
    run(&*d, &format!("declare queue {q} --durable --arg x-max-length=10")).await.unwrap();
    let e = run(&*d, &format!("declare queue {q} --durable --arg x-max-length=20")).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("PRECONDITION_FAILED")), "{e:?}");
    run(&*d, &format!("delete queue {q}")).await.unwrap();
    assert!(matches!(run(&*d, "frob").await, Err(Error::Parse(_))));

    let mut bad = ConnUrl::parse(&url).unwrap();
    bad.password = Some("wrong".into());
    assert!(matches!((DRIVER.connect)(bad).await, Err(Error::Connection(_))));
    let refused = (DRIVER.connect)(ConnUrl::parse("amqp://127.0.0.1:1/?connect_timeout=1s").unwrap()).await;
    assert!(matches!(refused, Err(Error::Connection(_))));
}
