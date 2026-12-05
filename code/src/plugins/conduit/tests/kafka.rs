//! Against a real broker: set `CONDUIT_TEST_KAFKA_URL` (a single-broker
//! cluster is enough, e.g. `kafka://127.0.0.1:9092`). Without it the tests
//! pass with a note.
//!
//! `CONDUIT_TEST_KAFKA_AUTH_URLS` (space-separated) adds URLs that must
//! connect and list topics (SASL and TLS listeners);
//! `CONDUIT_TEST_KAFKA_BAD_AUTH_URL` one that must fail to authenticate.
#![cfg(feature = "kafka")]

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use abstract_conduit::core::{
    CompletionKind, ConnUrl, Driver, Error, Exec, Message, NodeKind, Output, Sink, Table, Value,
};
use abstract_conduit::drivers::kafka::DRIVER;

fn url() -> Option<String> {
    let url = std::env::var("CONDUIT_TEST_KAFKA_URL").ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("CONDUIT_TEST_KAFKA_URL is not set: skipping the Kafka integration tests");
    }
    url
}

async fn connect(url: &str) -> abstract_conduit::core::Result<Box<dyn Driver>> {
    (DRIVER.connect)(ConnUrl::parse(url).unwrap()).await
}

async fn run_with(driver: &dyn Driver, line: &str, max_rows: usize) -> abstract_conduit::core::Result<Vec<Output>> {
    let (sink, kept) = Sink::collect();
    driver.execute(line, &Exec { sink, max_rows }).await?;
    Ok(kept.lock().unwrap().clone())
}

async fn run(driver: &dyn Driver, line: &str) -> Vec<Output> {
    run_with(driver, line, 1000).await.unwrap_or_else(|e| panic!("{line}: {e}"))
}

fn messages(outs: &[Output]) -> Vec<Message> {
    outs.iter()
        .filter_map(|o| match o {
            Output::Messages(m) => Some(m.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn table(outs: &[Output]) -> Table {
    outs.iter()
        .find_map(|o| match o {
            Output::Table(t) => Some(t.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no table in {outs:?}"))
}

fn status(outs: &[Output]) -> String {
    outs.iter()
        .find_map(|o| match o {
            Output::Status(s) => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no status in {outs:?}"))
}

fn col(t: &Table, name: &str) -> usize {
    t.columns.iter().position(|c| c.name == name).unwrap_or_else(|| panic!("no column {name}"))
}

fn int(v: &Value) -> i64 {
    match v {
        Value::Int(n) => *n,
        Value::UInt(n) => i64::try_from(*n).unwrap(),
        other => panic!("not a number: {other:?}"),
    }
}

fn unique(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("{prefix}-{nanos}")
}

#[tokio::test(flavor = "multi_thread")]
async fn topics_produce_consume_groups_tree() {
    let Some(url) = url() else { return };
    let k = connect(&url).await.unwrap();
    let k = k.as_ref();
    let topic = unique("conduit-test");
    let group = unique("conduit-group");

    // Create.
    assert!(
        status(&run(k, &format!("create topic {topic} --partitions 3 --replication 1")).await)
            .contains("created topic")
    );
    let t = table(&run(k, "topics").await);
    let row = t.rows.iter().find(|r| r[0] == Value::text(&topic)).expect("new topic listed");
    assert_eq!(int(&row[col(&t, "partitions")]), 3);
    assert_eq!(row[col(&t, "internal")], Value::Bool(false));

    // Produce: keys, headers, a JSON payload.
    for i in 0..5 {
        let payload = if i == 4 { r#"'{"n": 4, "ok": true}'"#.to_owned() } else { format!("msg-{i}") };
        let out = status(&run(k, &format!("produce {topic} {payload} --key k{i} --header h=v{i} --header x=1")).await);
        assert!(out.starts_with(&format!("produced to {topic} partition ")), "{out}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Same key, same partition.
    let p1 = status(&run(k, &format!("produce {topic} again --key k0")).await);
    let p2 = status(&run(k, &format!("produce {topic} again2 --key k0")).await);
    let part = |s: &str| s.split("partition ").nth(1).unwrap().split(' ').next().unwrap().to_owned();
    assert_eq!(part(&p1), part(&p2));
    let explicit = status(&run(k, &format!("pub {topic} on-zero --partition 0")).await);
    assert!(explicit.contains("partition 0 at offset"), "{explicit}");
    let total = 8;

    // Consume from the beginning.
    let all = messages(&run(k, &format!("consume {topic} --from beginning")).await);
    assert_eq!(all.len(), total);
    let m4 = all.iter().find(|m| m.key == Some(Value::text("k4"))).unwrap();
    assert_eq!(m4.payload, Value::Json(serde_json::json!({"n": 4, "ok": true})));
    assert_eq!(m4.headers, vec![("h".into(), Value::text("v4")), ("x".into(), Value::text("1"))]);
    assert_eq!(m4.source, topic);
    assert!(m4.partition.is_some() && m4.offset.is_some() && m4.timestamp.is_some());
    let m0 = all.iter().find(|m| m.payload == Value::text("msg-0")).unwrap();
    assert_eq!(m0.key, Some(Value::text("k0")));

    // The newest N across partitions, oldest first.
    let last2 = messages(&run(k, &format!("consume {topic} --from -2")).await);
    let payloads: Vec<_> = last2.iter().map(|m| m.payload.clone()).collect();
    assert_eq!(payloads, [Value::text("again2"), Value::text("on-zero")]);
    // Default: the newest 50.
    assert_eq!(messages(&run(k, &format!("sub {topic}")).await).len(), total);

    // Limits: --limit, and the row limit.
    let outs = run(k, &format!("consume {topic} --from beginning --limit 3")).await;
    assert_eq!(messages(&outs).len(), 3);
    assert!(outs.iter().any(|o| matches!(o, Output::Notice(n) if n.contains("--limit"))));
    let capped = run_with(k, &format!("consume {topic} --from beginning"), 2).await.unwrap();
    assert_eq!(messages(&capped).len(), 2);

    // One partition, from an offset.
    let p0 = messages(&run(k, &format!("consume {topic} --partition 0 --from beginning")).await);
    assert!(p0.iter().all(|m| m.partition == Some(0)));
    assert!(p0.iter().any(|m| m.payload == Value::text("on-zero")));
    let off = p0.last().unwrap().offset.unwrap();
    let from_off = messages(&run(k, &format!("consume {topic} --partition 0 --from {off}")).await);
    assert_eq!(from_off.len(), 1);
    assert_eq!(from_off[0].offset, Some(off));
    // By time: everything since a minute ago; nothing from the future.
    assert_eq!(messages(&run(k, &format!("consume {topic} --from 1m")).await).len(), total);
    let future = run(k, &format!("consume {topic} --from @{}", i64::MAX / 2)).await;
    assert!(messages(&future).is_empty());
    assert!(status(&future).contains("no messages"));

    // Watermarks.
    let d = table(&run(k, &format!("describe {topic}")).await);
    assert_eq!(d.rows.len(), 3);
    let sum: i64 = d.rows.iter().map(|r| int(&r[col(&d, "messages")])).sum();
    assert_eq!(sum, total as i64);
    let highs: i64 = d.rows.iter().map(|r| int(&r[col(&d, "high")])).sum();
    assert_eq!(highs, total as i64);
    assert!(d.rows.iter().all(|r| int(&r[col(&d, "low")]) == 0));
    assert_eq!(table(&run(k, &format!("partitions {topic}")).await).rows.len(), 3);

    // Configuration.
    let c = table(&run(k, &format!("config {topic}")).await);
    assert!(c.rows.iter().any(|r| r[0] == Value::text("cleanup.policy")));
    let brokers = table(&run(k, "brokers").await);
    assert!(!brokers.rows.is_empty());
    assert!(
        brokers.rows.iter().any(|r| r[col(&brokers, "controller")] == Value::Bool(true)) || brokers.rows.len() == 1
    );
    let id = int(&brokers.rows[0][0]);
    assert!(!table(&run(k, &format!("config --broker {id}")).await).rows.is_empty());

    // Groups and lag: commit offsets for a new group.
    let committed = table(&run(k, &format!("commit {group} {topic} --to beginning")).await);
    assert_eq!(committed.rows.len(), 3);
    let lag_of = |t: &Table| t.rows.iter().map(|r| int(&r[col(t, "lag")])).sum::<i64>();
    let g = table(&run(k, &format!("group {group}")).await);
    assert_eq!(g.rows.len(), 3);
    assert_eq!(lag_of(&g), total as i64);
    assert!(g.title.as_deref().unwrap().contains(&format!("total lag {total}")));
    run(k, &format!("commit {group} {topic} --to end")).await;
    assert_eq!(lag_of(&table(&run(k, &format!("group {group}")).await)), 0);
    run(k, &format!("commit {group} {topic} --to -1 --partition 0")).await;
    let g = table(&run(k, &format!("group {group}")).await);
    assert_eq!(lag_of(&g), 1);
    let groups = table(&run(k, "groups").await);
    assert!(groups.rows.iter().any(|r| r[0] == Value::text(&group)), "{groups:?}");

    // The tree.
    let roots = k.children(&[]).await.unwrap();
    assert_eq!(roots.iter().map(|n| n.label.as_str()).collect::<Vec<_>>(), ["Topics", "Consumer groups", "Brokers"]);
    let topics = k.children(&["topics".into()]).await.unwrap();
    let node = topics.iter().find(|n| n.id == topic).expect("topic node");
    assert_eq!((node.kind, node.detail.as_deref(), node.expandable), (NodeKind::Topic, Some("3 partitions"), true));
    assert_eq!(node.query.as_deref(), Some(format!("consume {topic} --from -50").as_str()));
    assert!(node.actions.iter().any(|a| a.label == "Tail" && a.query.contains("--follow")));
    let parts = k.children(&["topics".into(), topic.clone()]).await.unwrap();
    assert_eq!(parts.len(), 3);
    assert!(
        parts
            .iter()
            .all(|p| p.kind == NodeKind::Partition && p.detail.as_deref().unwrap().starts_with("offsets 0.."))
    );
    if let Some(internal) = topics.iter().find(|n| n.id == "(internal)") {
        let inner = k.children(&["topics".into(), internal.id.clone()]).await.unwrap();
        assert!(inner.iter().all(|n| n.id.starts_with("__") || n.kind == NodeKind::Topic));
    }
    let gnodes = k.children(&["groups".into()]).await.unwrap();
    let gnode = gnodes.iter().find(|n| n.id == group).expect("group node");
    assert_eq!(
        (gnode.kind, gnode.query.as_deref()),
        (NodeKind::ConsumerGroup, Some(format!("group {group}").as_str()))
    );
    let bnodes = k.children(&["brokers".into()]).await.unwrap();
    assert!(!bnodes.is_empty() && bnodes.iter().all(|n| n.kind == NodeKind::Server));
    assert!(k.children(&["nope".into()]).await.is_err());

    // Completions.
    let comps = k.completions().await.unwrap();
    assert!(comps.iter().any(|c| c.label == "consume" && c.kind == CompletionKind::Command));
    assert!(comps.iter().any(|c| c.label == topic && c.kind == CompletionKind::Topic));
    assert!(comps.iter().any(|c| c.label == group));

    // Clean up.
    assert!(status(&run(k, &format!("delete group {group}")).await).contains("deleted group"));
    assert!(status(&run(k, &format!("delete topic {topic}")).await).contains("deleted topic"));
}

#[tokio::test(flavor = "multi_thread")]
async fn follow_streams_until_the_sink_stops() {
    let Some(url) = url() else { return };
    let k = connect(&url).await.unwrap();
    let k = k.as_ref();
    let topic = unique("conduit-follow");
    run(k, &format!("create topic {topic} --partitions 2")).await;
    run(k, &format!("produce {topic} old")).await;

    let seen = Arc::new(Mutex::new(Vec::<Message>::new()));
    let stopped = Arc::new(AtomicBool::new(false));
    let sink = {
        let (seen, stopped) = (seen.clone(), stopped.clone());
        Sink::new(move |out| {
            if let Output::Messages(batch) = out {
                let live = batch.iter().any(|m| m.payload == Value::text("live"));
                seen.lock().unwrap().extend(batch);
                if live {
                    stopped.store(true, Ordering::SeqCst);
                    return false;
                }
            }
            true
        })
    };
    let exec = Exec { sink, max_rows: 1000 };
    let line = format!("consume {topic} --follow");
    let follow = k.execute(&line, &exec);
    let produce = async {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        run(k, &format!("produce {topic} live --key a")).await;
    };
    let (res, ()) = tokio::time::timeout(Duration::from_secs(30), async { tokio::join!(follow, produce) })
        .await
        .expect("follow ended once the sink stopped");
    res.unwrap();
    assert!(stopped.load(Ordering::SeqCst));
    {
        let seen = seen.lock().unwrap();
        assert!(seen.iter().all(|m| m.payload != Value::text("old")), "--follow starts at the end");
        assert!(seen.iter().any(|m| m.payload == Value::text("live")));
    }

    // A follow with backlog: --from -1 shows the newest first.
    let (sink, kept) = Sink::collect();
    let exec = Exec { sink, max_rows: 1000 };
    let line = format!("consume {topic} --from -1 --follow");
    let dropped = tokio::time::timeout(Duration::from_secs(2), k.execute(&line, &exec)).await;
    assert!(dropped.is_err(), "still following when dropped");
    assert_eq!(
        messages(&kept.lock().unwrap()).iter().map(|m| m.payload.clone()).collect::<Vec<_>>(),
        [Value::text("live")]
    );
    // The connection is still good after the dropped run; --timeout ends one.
    let outs = run(k, &format!("consume {topic} --follow --timeout 1s")).await;
    assert!(outs.iter().any(|o| matches!(o, Output::Notice(n) if n.contains("--timeout"))));
    assert_eq!(messages(&run(k, &format!("consume {topic} --from beginning")).await).len(), 2);
    run(k, &format!("delete topic {topic}")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_are_mapped() {
    let Some(url) = url() else { return };
    let k = connect(&url).await.unwrap();
    let k = k.as_ref();
    let missing = unique("conduit-missing");
    for line in [format!("consume {missing}"), format!("describe {missing}"), format!("produce {missing} x")] {
        match run_with(k, &line, 100).await {
            Err(Error::Query(m)) => assert!(m.contains("UNKNOWN_TOPIC_OR_PARTITION"), "{line}: {m}"),
            other => panic!("{line}: {other:?}"),
        }
    }
    match run_with(k, &format!("config {missing}"), 100).await {
        Err(Error::Query(m)) => assert!(m.contains("UNKNOWN_TOPIC_OR_PARTITION"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(run_with(k, "consume", 100).await, Err(Error::Parse(_))));
    assert!(matches!(run_with(k, "frobnicate", 100).await, Err(Error::Parse(_))));

    let topic = unique("conduit-err");
    run(k, &format!("create topic {topic}")).await;
    match run_with(k, &format!("create topic {topic}"), 100).await {
        Err(Error::Query(m)) => assert!(m.contains("TOPIC_ALREADY_EXISTS"), "{m}"),
        other => panic!("{other:?}"),
    }
    match run_with(k, &format!("consume {topic} --partition 7"), 100).await {
        Err(Error::Query(m)) => assert!(m.contains("partition 7"), "{m}"),
        other => panic!("{other:?}"),
    }
    match run_with(k, &format!("group {}", unique("no-such-group")), 100).await {
        Err(Error::Query(m)) => assert!(m.contains("GROUP_ID_NOT_FOUND"), "{m}"),
        other => panic!("{other:?}"),
    }
    run(k, &format!("delete topic {topic}")).await;

    // Nobody listening there.
    match connect("kafka://127.0.0.1:1?timeout=3").await {
        Err(e) => assert!(e.is_connection(), "{e}"),
        Ok(_) => panic!("connected to port 1"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn authenticated_listeners() {
    if url().is_none() {
        return;
    }
    let urls = std::env::var("CONDUIT_TEST_KAFKA_AUTH_URLS").unwrap_or_default();
    for u in urls.split_whitespace() {
        let k = connect(u).await.unwrap_or_else(|e| panic!("{u}: {e}"));
        assert!(!table(&run(k.as_ref(), "brokers").await).rows.is_empty(), "{u}");
        let topic = unique("conduit-auth");
        run(k.as_ref(), &format!("create topic {topic}")).await;
        run(k.as_ref(), &format!("produce {topic} hi")).await;
        assert_eq!(messages(&run(k.as_ref(), &format!("consume {topic}")).await).len(), 1, "{u}");
        run(k.as_ref(), &format!("delete topic {topic}")).await;
    }
    if let Ok(bad) = std::env::var("CONDUIT_TEST_KAFKA_BAD_AUTH_URL") {
        match connect(&bad).await {
            Err(e) => assert!(e.is_connection() && e.to_string().contains("authentication failed"), "{e}"),
            Ok(_) => panic!("{bad}: authenticated with a wrong password"),
        }
    }
}
