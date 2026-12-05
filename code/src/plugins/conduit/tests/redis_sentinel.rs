//! Through real Sentinels:
//! `CONDUIT_TEST_REDIS_SENTINEL_URL=redis+sentinel://127.0.0.1:26379/mymaster`
//! (skipped when unset).
#![cfg(feature = "redis")]

use abstract_conduit::core::{ConnUrl, Exec, NodeKind, Output, Sink, Value};
use abstract_conduit::drivers::redis::DRIVER;

#[tokio::test(flavor = "multi_thread")]
async fn connects_to_the_master() {
    let Ok(url) = std::env::var("CONDUIT_TEST_REDIS_SENTINEL_URL") else {
        eprintln!("skipped: set CONDUIT_TEST_REDIS_SENTINEL_URL=redis+sentinel://127.0.0.1:26379/mymaster");
        return;
    };
    let d = (DRIVER.connect)(ConnUrl::parse(&url).unwrap()).await.unwrap();
    let run = async |stmt: &str| {
        let (sink, kept) = Sink::collect();
        d.execute(stmt, &Exec::new(sink)).await.unwrap();
        kept.lock().unwrap().clone()
    };
    let key = format!("conduit-test-{}-sentinel", std::process::id());
    assert_eq!(run(&format!("SET {key} v")).await, vec![Output::status("OK")]);
    let out = run(&format!("GET {key}")).await;
    assert!(matches!(&out[0], Output::Table(t) if t.rows[0][0] == Value::text("v")));
    let out = run("ROLE").await;
    assert!(matches!(&out[0], Output::Table(t) if t.rows[0][1] == Value::text("master")));
    run(&format!("DEL {key}")).await;

    let roots = d.children(&[]).await.unwrap();
    assert_eq!(roots[0].kind, NodeKind::Info);
    assert!(roots[0].detail.as_deref().is_some_and(|s| s.contains("via sentinel")), "{:?}", roots[0]);
}
