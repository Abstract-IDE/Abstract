//! Against a real broker: set `CONDUIT_TEST_MQTT_URL` (e.g.
//! `mqtt://admin:admin@127.0.0.1:51883`, a user allowed everything and
//! `$SYS/#`). Optional: `CONDUIT_TEST_MQTT_LIMITED_URL`, a user allowed only
//! `open/#`. Each test passes with a note when its variable is unset.
#![cfg(feature = "mqtt")]

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use abstract_conduit::core::{ConnUrl, Driver, Error, Exec, Message, NodeKind, Output, Sink, Value};
use abstract_conduit::drivers::mqtt::DRIVER;

fn url(var: &str) -> Option<String> {
    let v = std::env::var(var).ok().filter(|v| !v.is_empty());
    if v.is_none() {
        eprintln!("skipped: {var} is not set");
    }
    v
}

fn with_param(url: &str, p: &str) -> String {
    format!("{url}{}{p}", if url.contains('?') { '&' } else { '?' })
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

fn header<'a>(m: &'a Message, k: &str) -> Option<&'a Value> {
    m.headers.iter().find(|(n, _)| n == k).map(|(_, v)| v)
}

async fn roundtrip(url: &str) {
    let d: Arc<dyn Driver> = connect(url).await.into();
    let base = format!("conduit/{}", uniq());
    let sub = {
        let (d, b) = (d.clone(), base.clone());
        tokio::spawn(async move { run(&*d, &format!("sub {b}/+/temp --limit 2 --timeout 5s --qos 1")).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let out = run(&*d, &format!(r#"pub {base}/a/temp {{"c": 21}} --qos 1"#)).await.unwrap();
    assert!(matches!(&out[0], Output::Status(s) if s.contains("QoS 1")), "{out:?}");
    run(&*d, &format!("pub {base}/b/other ignored")).await.unwrap();
    run(&*d, &format!("pub {base}/b/temp 'plain text' --qos 2")).await.unwrap();
    let got = messages(&sub.await.unwrap().unwrap());
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0].source, format!("{base}/a/temp"));
    assert_eq!(got[0].payload, Value::Json(serde_json::json!({"c": 21})));
    assert_eq!(got[1].payload, Value::text("plain text"));
    assert_eq!(header(&got[1], "qos"), Some(&Value::Int(1)));
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_subscribe_v311_and_v5() {
    let Some(url) = url("CONDUIT_TEST_MQTT_URL") else { return };
    roundtrip(&url).await;
    roundtrip(&with_param(&url, "protocol=5")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn v5_properties() {
    let Some(url) = url("CONDUIT_TEST_MQTT_URL") else { return };
    let d: Arc<dyn Driver> = connect(&with_param(&url, "protocol=5")).await.into();
    let topic = format!("conduit/props/{}", uniq());
    let sub = {
        let (d, t) = (d.clone(), topic.clone());
        tokio::spawn(async move { run(&*d, &format!("sub {t} --limit 1 --timeout 5s")).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    run(&*d, &format!("pub {topic} x --header unit=C --content-type text/plain --qos 1")).await.unwrap();
    let got = messages(&sub.await.unwrap().unwrap());
    assert_eq!(header(&got[0], "unit"), Some(&Value::text("C")));
    assert_eq!(header(&got[0], "content-type"), Some(&Value::text("text/plain")));

    // MQTT 3.1.1 has no properties.
    let v3 = connect(&url).await;
    assert!(
        matches!(run(&*v3, &format!("pub {topic} x --header a=b")).await, Err(Error::Parse(m)) if m.contains("MQTT 5"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn retained_and_wildcards() {
    let Some(url) = url("CONDUIT_TEST_MQTT_URL") else { return };
    let d = connect(&url).await;
    let base = format!("conduit/ret/{}", uniq());
    for (t, v) in [("room1/temp", "20"), ("room2/temp", "22"), ("room2/hum", "40")] {
        run(&*d, &format!("pub {base}/{t} {v} --retain --qos 1")).await.unwrap();
    }
    let got = messages(&run(&*d, &format!("retained {base}/#")).await.unwrap());
    let mut topics: Vec<_> = got.iter().map(|m| m.source.clone()).collect();
    topics.sort();
    assert_eq!(topics, [format!("{base}/room1/temp"), format!("{base}/room2/hum"), format!("{base}/room2/temp")]);
    assert!(got.iter().all(|m| header(m, "retain") == Some(&Value::Bool(true))));

    // `+` matches one level; retained messages arrive right away.
    let got = messages(&run(&*d, &format!("sub {base}/+/temp --limit 5 --timeout 1s")).await.unwrap());
    assert_eq!(got.len(), 2);

    let t = table(&run(&*d, &format!("topics {base}/# --timeout 1s")).await.unwrap());
    assert_eq!(t.rows.len(), 3);
    assert_eq!(t.rows[0][0], Value::text(format!("{base}/room1/temp")));
    assert_eq!(t.rows[0][2], Value::Bool(true));

    // The tree, level by level (everything under our base is retained).
    let roots = d.children(&[]).await.unwrap();
    assert_eq!(roots.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["topics", "$SYS"]);
    let mut path = vec!["topics".to_owned()];
    path.extend(base.split('/').map(str::to_owned));
    let rooms = d.children(&path).await.unwrap();
    assert_eq!(rooms.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["room1", "room2"]);
    assert!(rooms.iter().all(|n| n.expandable && n.kind == NodeKind::Topic));
    path.push("room2".into());
    let leaves = d.children(&path).await.unwrap();
    assert_eq!(leaves.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["hum", "temp"]);
    assert_eq!(leaves[1].detail.as_deref(), Some("22 (retained)"));
    let got = messages(&run(&*d, leaves[1].query.as_deref().unwrap()).await.unwrap());
    assert_eq!(got[0].payload, Value::text("22"));

    let comps = d.completions().await.unwrap();
    assert!(comps.iter().any(|c| c.label == format!("{base}/room2/hum")));
    assert!(comps.iter().any(|c| c.label == "retained"));

    // Clear the retained messages (an empty retained publish).
    for t in ["room1/temp", "room2/temp", "room2/hum"] {
        run(&*d, &format!("pub {base}/{t} --retain --qos 1")).await.unwrap();
    }
    let out = run(&*d, &format!("retained {base}/# --timeout 500ms")).await.unwrap();
    assert!(messages(&out).is_empty(), "{out:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn follow_stops_when_the_sink_stops() {
    let Some(url) = url("CONDUIT_TEST_MQTT_URL") else { return };
    let d: Arc<dyn Driver> = connect(&url).await.into();
    let topic = format!("conduit/follow/{}", uniq());
    let seen = Arc::new(AtomicUsize::new(0));
    let sub = {
        let (d, t, seen) = (d.clone(), topic.clone(), seen.clone());
        tokio::spawn(async move {
            let sink = Sink::new(move |_| {
                seen.fetch_add(1, Ordering::SeqCst);
                false
            });
            d.execute(&format!("sub {t} --follow"), &Exec::new(sink)).await
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    run(&*d, &format!("pub {topic} one")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), sub).await.expect("follow ended").unwrap().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn sys_topics() {
    let Some(url) = url("CONDUIT_TEST_MQTT_URL") else { return };
    let d = connect(&url).await;
    let t = table(&run(&*d, "sys --timeout 2s").await.unwrap());
    assert!(t.rows.iter().any(|r| r[0] == Value::text("$SYS/broker/version")), "{t:?}");
    let kids = d.children(&["$SYS".into()]).await.unwrap();
    assert_eq!(kids[0].id, "broker");
}

#[tokio::test(flavor = "multi_thread")]
async fn fixed_client_id_takes_turns() {
    let Some(url) = url("CONDUIT_TEST_MQTT_URL") else { return };
    let d: Arc<dyn Driver> = connect(&with_param(&url, &format!("client_id=conduit-fixed-{}", uniq()))).await.into();
    let a = {
        let d = d.clone();
        tokio::spawn(async move { run(&*d, "sub conduit/fixed/none --timeout 300ms").await })
    };
    let b = run(&*d, "pub conduit/fixed/x y").await;
    assert!(b.is_ok(), "{b:?}");
    assert!(a.await.unwrap().is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn errors() {
    let Some(url) = url("CONDUIT_TEST_MQTT_URL") else { return };
    let mut bad = ConnUrl::parse(&url).unwrap();
    bad.password = Some("wrong".into());
    assert!(matches!((DRIVER.connect)(bad).await, Err(Error::Connection(m)) if m.contains("refused")));
    let refused = (DRIVER.connect)(ConnUrl::parse("mqtt://127.0.0.1:1?connect_timeout=1s").unwrap()).await;
    assert!(matches!(refused, Err(Error::Connection(_))));
    let d = connect(&url).await;
    assert!(matches!(run(&*d, "sub a/#/b").await, Err(Error::Parse(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_refusals() {
    let Some(url) = url("CONDUIT_TEST_MQTT_LIMITED_URL") else { return };
    let d = connect(&url).await;
    run(&*d, "pub open/x y --qos 1").await.unwrap();
    // Mosquitto grants a SUBACK for a filter the ACL doesn't allow reading
    // and then delivers nothing: the read just times out.
    let out = run(&*d, "sub secret/# --timeout 300ms").await.unwrap();
    assert!(messages(&out).is_empty());
    // MQTT 5 reports a refused publish in its ack.
    let d5 = connect(&with_param(&url, "protocol=5")).await;
    let e = run(&*d5, "pub secret/x y --qos 1").await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("NotAuthorized")), "{e:?}");
}
