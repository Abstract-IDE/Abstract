//! Against a real server: set `CONDUIT_TEST_NATS_URL` (JetStream enabled,
//! e.g. `nats://admin:admin@127.0.0.1:54222`). Optional:
//! `CONDUIT_TEST_NATS_LIMITED_URL`, a user denied `secret.>`;
//! `CONDUIT_TEST_NATS_WS_URL`, the same server's websocket listener.
//! Each test passes with a note when its variable is unset.
#![cfg(feature = "nats")]

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use abstract_conduit::core::{ConnUrl, Driver, Error, Exec, Message, NodeKind, Output, Sink, Value};
use abstract_conduit::drivers::nats::DRIVER;

fn url(var: &str) -> Option<String> {
    let v = std::env::var(var).ok().filter(|v| !v.is_empty());
    if v.is_none() {
        eprintln!("skipped: {var} is not set");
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

fn uniq() -> String {
    format!(
        "{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() % 1_000_000_000
    )
}

/// A raw client for setting things up.
async fn raw(url: &str) -> async_nats::Client {
    let u = ConnUrl::parse(url).unwrap();
    let addr = format!("nats://{}", u.host().unwrap().address(4222));
    let mut opts = async_nats::ConnectOptions::new();
    if let (Some(user), Some(pass)) = (u.user, u.password) {
        opts = opts.user_and_password(user, pass);
    }
    opts.connect(addr).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_subscribe_roundtrip() {
    let Some(url) = url("CONDUIT_TEST_NATS_URL") else { return };
    let d: Arc<dyn Driver> = connect(&url).await.into();
    let subject = format!("conduit.test.{}", uniq());
    let sub = {
        let (d, s) = (d.clone(), subject.clone());
        tokio::spawn(async move { run(&*d, &format!("sub {s}.> --limit 2 --timeout 5s")).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let out = run(&*d, &format!(r#"pub {subject}.a {{"n": 1}} --header x=1"#)).await.unwrap();
    assert!(matches!(&out[0], Output::Status(s) if s.contains("published")), "{out:?}");
    run(&*d, &format!("pub {subject}.b 'plain text'")).await.unwrap();
    let got = messages(&sub.await.unwrap().unwrap());
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].source, format!("{subject}.a"));
    assert_eq!(got[0].payload, Value::Json(serde_json::json!({"n": 1})));
    assert_eq!(got[0].headers, vec![("x".to_owned(), Value::text("1"))]);
    assert_eq!(got[1].payload, Value::text("plain text"));

    // Nothing arrives: a status after the timeout.
    let out = run(&*d, &format!("sub {subject}.none --timeout 200ms")).await.unwrap();
    assert!(matches!(&out[..], [Output::Status(s)] if s.contains("no messages")), "{out:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn follow_stops_when_the_sink_stops() {
    let Some(url) = url("CONDUIT_TEST_NATS_URL") else { return };
    let d: Arc<dyn Driver> = connect(&url).await.into();
    let subject = format!("conduit.follow.{}", uniq());
    let seen = Arc::new(AtomicUsize::new(0));
    let sub = {
        let (d, s, seen) = (d.clone(), subject.clone(), seen.clone());
        tokio::spawn(async move {
            let sink = Sink::new(move |_| {
                seen.fetch_add(1, Ordering::SeqCst);
                false
            });
            d.execute(&format!("sub {s} --follow"), &Exec::new(sink)).await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    run(&*d, &format!("pub {subject} one")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), sub).await.expect("follow ended").unwrap().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 1);

    // Dropping a follow mid-way unsubscribes: the server ends up with no
    // subscription on the subject (a request finds no responders).
    let f = {
        let (d, s) = (d.clone(), subject.clone());
        tokio::spawn(async move { run(&*d, &format!("sub {s}.svc --follow")).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    f.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let e = run(&*d, &format!("req {subject}.svc ping --timeout 1s")).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("no responders")), "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn request_reply() {
    let Some(url) = url("CONDUIT_TEST_NATS_URL") else { return };
    let d = connect(&url).await;
    let client = raw(&url).await;
    let subject = format!("conduit.svc.{}", uniq());
    let mut sub = client.subscribe(subject.clone()).await.unwrap();
    client.flush().await.unwrap();
    let responder = tokio::spawn(async move {
        use futures::StreamExt as _;
        let m = sub.next().await.unwrap();
        let body = format!("pong:{}", String::from_utf8_lossy(&m.payload));
        client.publish(m.reply.unwrap(), body.into()).await.unwrap();
        client.flush().await.unwrap();
    });
    let out = run(&*d, &format!("req {subject} ping --timeout 2s")).await.unwrap();
    let got = messages(&out);
    assert_eq!(got[0].payload, Value::text("pong:ping"));
    assert_eq!(got[0].source, subject);
    responder.await.unwrap();

    let e = run(&*d, "req conduit.nobody.home x --timeout 500ms").await.unwrap_err();
    assert!(matches!(e, Error::Query(_)), "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn jetstream_streams_and_consume() {
    let Some(url) = url("CONDUIT_TEST_NATS_URL") else { return };
    let d = connect(&url).await;
    let js = async_nats::jetstream::new(raw(&url).await);
    let name = format!("CONDUIT_{}", uniq());
    let prefix = name.to_lowercase();
    js.create_stream(async_nats::jetstream::stream::Config {
        name: name.clone(),
        subjects: vec![format!("{prefix}.>")],
        ..Default::default()
    })
    .await
    .unwrap();

    for i in 1..=5 {
        let out = run(&*d, &format!(r#"pub {prefix}.{} {{"i":{i}}} --js"#, if i % 2 == 0 { "even" } else { "odd" }))
            .await
            .unwrap();
        assert!(matches!(&out[0], Output::Status(s) if s.contains(&format!("sequence {i}"))), "{out:?}");
    }
    run(&*d, &format!("js pub {prefix}.odd last --header h=v")).await.unwrap();

    let t = table(&run(&*d, "streams").await.unwrap());
    let row = t.rows.iter().find(|r| r[0] == Value::text(name.as_str())).expect("our stream");
    assert_eq!(row[2], Value::UInt(6));

    let out = run(&*d, &format!("stream {name}")).await.unwrap();
    assert!(
        matches!(&out[0], Output::Text { text, filetype: Some(f) } if f == "json" && text.contains("\"messages\": 6"))
    );

    let t = table(&run(&*d, &format!("subjects {name}")).await.unwrap());
    assert_eq!(
        t.rows,
        vec![
            vec![Value::text(format!("{prefix}.even")), Value::UInt(2)],
            vec![Value::text(format!("{prefix}.odd")), Value::UInt(4)],
        ]
    );

    // From the start, bounded by --limit.
    let got = messages(&run(&*d, &format!("consume {name} --limit 3")).await.unwrap());
    assert_eq!(got.iter().map(|m| m.offset).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
    assert_eq!(got[0].payload, Value::Json(serde_json::json!({"i": 1})));
    assert!(got[0].timestamp.unwrap() > 1_700_000_000_000);

    // The last two, then nothing more within the timeout.
    let out = run(&*d, &format!("consume {name} --from -2 --timeout 1s")).await.unwrap();
    let got = messages(&out);
    assert_eq!(got.iter().map(|m| m.offset).collect::<Vec<_>>(), [Some(5), Some(6)]);
    assert_eq!(got[1].headers, vec![("h".to_owned(), Value::text("v"))]);

    // Filtered by subject, from a sequence.
    let got =
        messages(&run(&*d, &format!("consume {name} --subject {prefix}.even --from 3 --timeout 1s")).await.unwrap());
    assert_eq!(got.iter().map(|m| m.offset).collect::<Vec<_>>(), [Some(4)]);

    // Only new messages: none.
    let out = run(&*d, &format!("consume {name} --from new --timeout 300ms")).await.unwrap();
    assert!(messages(&out).is_empty());

    // No consumer is left behind.
    let t = table(&run(&*d, &format!("consumers {name}")).await.unwrap());
    assert!(t.rows.is_empty(), "{t:?}");

    let got = messages(&run(&*d, &format!("get {name} 2")).await.unwrap());
    assert_eq!((got[0].offset, got[0].source.as_str()), (Some(2), format!("{prefix}.even").as_str()));
    let got = messages(&run(&*d, &format!("get {name} last")).await.unwrap());
    assert_eq!(got[0].payload, Value::text("last"));
    assert_eq!(got[0].headers, vec![("h".to_owned(), Value::text("v"))]);
    let got = messages(&run(&*d, &format!("get {name} last --subject {prefix}.even")).await.unwrap());
    assert_eq!(got[0].offset, Some(4));

    // A durable consumer shows up in the listing and the tree.
    js.get_stream(&name)
        .await
        .unwrap()
        .create_consumer(async_nats::jetstream::consumer::pull::Config {
            durable_name: Some("worker".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let t = table(&run(&*d, &format!("consumers {name}")).await.unwrap());
    assert_eq!(t.rows[0][0], Value::text("worker"));
    assert_eq!(t.rows[0][5], Value::UInt(6));

    // The tree, level by level.
    let roots = d.children(&[]).await.unwrap();
    assert!(roots.iter().any(|n| n.id == "server" && n.kind == NodeKind::Server));
    assert!(roots.iter().any(|n| n.id == "streams" && n.expandable));
    let streams = d.children(&["streams".into()]).await.unwrap();
    let node = streams.iter().find(|n| n.id == name).expect("stream node");
    assert_eq!(node.detail.as_deref(), Some("6 msgs"));
    assert_eq!(node.query.as_deref(), Some(format!("consume {name} --from -50 --limit 50").as_str()));
    let kids = d.children(&["streams".into(), name.clone()]).await.unwrap();
    assert_eq!(kids.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["consumers", "subjects"]);
    let cons = d.children(&["streams".into(), name.clone(), "consumers".into()]).await.unwrap();
    assert_eq!(cons[0].id, "worker");
    let subs = d.children(&["streams".into(), name.clone(), "subjects".into()]).await.unwrap();
    assert_eq!(subs.len(), 2);
    // Every query the tree offers runs.
    for q in node.query.iter().chain(node.actions.iter().map(|a| &a.query)).filter(|q| !q.contains("--follow")) {
        run(&*d, q).await.unwrap_or_else(|e| panic!("{q}: {e}"));
    }
    run(&*d, subs[0].query.as_deref().unwrap()).await.unwrap();

    let comps = d.completions().await.unwrap();
    assert!(comps.iter().any(|c| c.label == name));
    assert!(comps.iter().any(|c| c.label == "consume"));

    js.delete_stream(&name).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn kv_buckets() {
    let Some(url) = url("CONDUIT_TEST_NATS_URL") else { return };
    let d = connect(&url).await;
    let js = async_nats::jetstream::new(raw(&url).await);
    let bucket = format!("conduit_{}", uniq());
    js.create_key_value(async_nats::jetstream::kv::Config { bucket: bucket.clone(), history: 5, ..Default::default() })
        .await
        .unwrap();

    let out = run(&*d, &format!(r#"kv put {bucket} app.cfg {{"debug": true}}"#)).await.unwrap();
    assert!(matches!(&out[0], Output::Status(s) if s.contains("revision 1")), "{out:?}");
    run(&*d, &format!("kv put {bucket} app.cfg v2")).await.unwrap();
    run(&*d, &format!("kv put {bucket} other x")).await.unwrap();

    let got = messages(&run(&*d, &format!("kv get {bucket} app.cfg")).await.unwrap());
    assert_eq!((got[0].payload.clone(), got[0].offset), (Value::text("v2"), Some(2)));
    assert_eq!(got[0].key, Some(Value::text("app.cfg")));
    let got = messages(&run(&*d, &format!("kv get {bucket} app.cfg --revision 1")).await.unwrap());
    assert_eq!(got[0].payload, Value::Json(serde_json::json!({"debug": true})));

    let t = table(&run(&*d, &format!("kv keys {bucket}")).await.unwrap());
    assert_eq!(t.rows, vec![vec![Value::text("app.cfg")], vec![Value::text("other")]]);
    let got = messages(&run(&*d, &format!("kv history {bucket} app.cfg")).await.unwrap());
    assert_eq!(got.len(), 2);

    let t = table(&run(&*d, "kv").await.unwrap());
    assert!(t.rows.iter().any(|r| r[0] == Value::text(bucket.as_str())));
    let out = run(&*d, &format!("kv info {bucket}")).await.unwrap();
    assert!(matches!(&out[0], Output::Text { .. }));

    run(&*d, &format!("kv del {bucket} other")).await.unwrap();
    let e = run(&*d, &format!("kv get {bucket} other")).await.unwrap_err();
    assert!(matches!(e, Error::Query(_)), "{e:?}");
    let e = run(&*d, "kv get no_such_bucket_x k").await.unwrap_err();
    assert!(matches!(e, Error::Query(_)), "{e:?}");

    let buckets = d.children(&["kv".into()]).await.unwrap();
    assert!(buckets.iter().any(|n| n.id == bucket && n.kind == NodeKind::Bucket));
    let keys = d.children(&["kv".into(), bucket.clone()]).await.unwrap();
    assert_eq!(keys.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["app.cfg"]);
    run(&*d, keys[0].query.as_deref().unwrap()).await.unwrap();
    assert!(d.completions().await.unwrap().iter().any(|c| c.label == bucket));

    js.delete_key_value(&bucket).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn errors() {
    let Some(url) = url("CONDUIT_TEST_NATS_URL") else { return };
    let d = connect(&url).await;
    assert!(matches!(run(&*d, "stream NO_SUCH_STREAM").await, Err(Error::Query(m)) if m.contains("not found")));
    assert!(matches!(run(&*d, "consume NO_SUCH_STREAM --timeout 1s").await, Err(Error::Query(_))));
    assert!(matches!(run(&*d, "js pub nobody.takes.this x").await, Err(Error::Query(m)) if m.contains("no stream")));
    assert!(matches!(run(&*d, "frob").await, Err(Error::Parse(_))));
    assert!(matches!(run(&*d, "server").await, Ok(o) if matches!(&o[0], Output::Table(_))));
    assert!(matches!(run(&*d, "account").await, Ok(o) if matches!(&o[0], Output::Text { .. })));

    let refused = (DRIVER.connect)(ConnUrl::parse("nats://127.0.0.1:1?connect_timeout=1s").unwrap()).await;
    assert!(matches!(refused, Err(Error::Connection(_))));
    let mut bad = ConnUrl::parse(&url).unwrap();
    bad.password = Some("wrong".into());
    assert!(matches!((DRIVER.connect)(bad).await, Err(Error::Connection(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn permission_violations() {
    let Some(url) = url("CONDUIT_TEST_NATS_LIMITED_URL") else { return };
    let d = connect(&url).await;
    let e = run(&*d, "pub secret.x data").await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.to_lowercase().contains("permissions violation")), "{e:?}");
    let e = run(&*d, "sub secret.> --timeout 2s").await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.to_lowercase().contains("permissions violation")), "{e:?}");
    run(&*d, "pub open.x data").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn websocket() {
    let Some(url) = url("CONDUIT_TEST_NATS_WS_URL") else { return };
    let d = connect(&url).await;
    assert!(matches!(&run(&*d, "pub conduit.ws hi").await.unwrap()[0], Output::Status(_)));
}
