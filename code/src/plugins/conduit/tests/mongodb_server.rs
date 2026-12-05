//! Against a real server: set `CONDUIT_TEST_MONGODB_URL`
//! (`mongodb://localhost:27017`); skipped when unset. Uses (and drops) the
//! database `conduit_test`.
#![cfg(feature = "mongodb")]

use std::sync::{Arc, Mutex};

use abstract_conduit::core::{ConnUrl, Driver, Error, Exec, NodeKind, Output, Sink, Value};
use abstract_conduit::drivers::mongodb::DRIVER;

async fn connect() -> Option<Box<dyn Driver>> {
    let Ok(url) = std::env::var("CONDUIT_TEST_MONGODB_URL") else {
        eprintln!("CONDUIT_TEST_MONGODB_URL is unset: skipping");
        return None;
    };
    Some((DRIVER.connect)(ConnUrl::parse(&url).unwrap()).await.unwrap())
}

async fn run(d: &dyn Driver, stmt: &str, max_rows: usize) -> Result<Vec<Output>, Error> {
    let (sink, kept): (Sink, Arc<Mutex<Vec<Output>>>) = Sink::collect();
    let exec = Exec { sink, max_rows };
    d.execute(stmt, &exec).await?;
    let out = kept.lock().unwrap().clone();
    Ok(out)
}

async fn ok(d: &dyn Driver, stmt: &str) -> Vec<Output> {
    run(d, stmt, 1000).await.unwrap_or_else(|e| panic!("{stmt}: {e}"))
}

fn table(out: &[Output]) -> &abstract_conduit::core::Table {
    out.iter().find_map(|o| if let Output::Table(t) = o { Some(t) } else { None }).expect("a table")
}

fn status(out: &[Output]) -> &str {
    out.iter()
        .find_map(|o| if let Output::Status(s) = o { Some(s.as_str()) } else { None })
        .expect("a status")
}

#[tokio::test(flavor = "multi_thread")]
async fn mongodb_end_to_end() {
    let Some(d) = connect().await else { return };
    let d = d.as_ref();
    ok(d, "db.getSiblingDB('conduit_test').dropDatabase()").await;

    // `use` is stateful.
    assert_eq!(status(&ok(d, "use conduit_test").await), "switched to db conduit_test");
    let out = ok(d, "db.getName()").await;
    assert_eq!(out, vec![Output::text("conduit_test")]);

    // Writes.
    let out = ok(d, "db.people.insertOne({_id: 1, name: 'ann', age: 31, tags: ['a'], addr: {city: 'Oslo'}, at: ISODate('2024-01-31T12:00:00Z')})").await;
    assert_eq!(status(&out), "inserted 1, _id: 1");
    let out = ok(d, "db.people.insertMany([{_id: 2, name: 'bob', age: 25}, {_id: 3, name: 'cy', age: 40, oid: ObjectId('65a1b2c3d4e5f60718293a4b')}])").await;
    assert_eq!(status(&out), "inserted 2");
    let out = ok(d, "db.people.updateMany({age: {$gte: 30}}, {$set: {senior: true}})").await;
    assert_eq!(status(&out), "matched 2, modified 2");
    let out = ok(d, "db.people.updateOne({_id: 9}, {$set: {name: 'zed'}}, {upsert: true})").await;
    assert_eq!(status(&out), "matched 0, modified 0, upserted _id: 9");
    assert_eq!(status(&ok(d, "db.people.deleteOne({_id: 9})").await), "deleted 1");

    // Reads: columns are the union of fields, `_id` first; types mapped.
    let out = ok(d, "db.people.find({}, {senior: 0}).sort({_id: 1})").await;
    let t = table(&out);
    let names: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["_id", "name", "age", "tags", "addr", "at", "oid"]);
    assert_eq!(t.rows.len(), 3);
    assert_eq!(t.rows[0][5], Value::text("2024-01-31T12:00:00Z"));
    assert_eq!(t.rows[0][4], Value::Json(serde_json::json!({"city": "Oslo"})));
    assert_eq!(t.rows[2][6], Value::text("65a1b2c3d4e5f60718293a4b"));
    assert!(!t.truncated);

    // Chained modifiers and a paragraph of several statements.
    let out =
        ok(d, "use conduit_test\ndb.people\n  .find({age: {$gt: 20}})\n  .sort({age: -1})\n  .skip(1)\n  .limit(1)")
            .await;
    let t = table(&out);
    assert_eq!(t.rows.len(), 1);
    assert_eq!(t.rows[0][1], Value::text("ann"));
    let out = ok(d, "db.people.find({name: /^A/i}).count()").await;
    assert_eq!(table(&out).rows[0][0], Value::UInt(1));
    assert_eq!(table(&ok(d, "db.people.countDocuments({})").await).rows[0][0], Value::UInt(3));
    assert_eq!(table(&ok(d, "db.people.estimatedDocumentCount()").await).rows[0][0], Value::UInt(3));
    assert_eq!(table(&ok(d, "db.people.distinct('name')").await).rows.len(), 3);

    // Truncation.
    let out = run(d, "db.people.find()", 2).await.unwrap();
    assert!(table(&out).truncated);
    assert_eq!(table(&out).rows.len(), 2);
    let out = run(d, "db.people.find().limit(2)", 2).await.unwrap();
    assert!(!table(&out).truncated);
    let out = run(d, "db.people.aggregate([{$match: {}}])", 1).await.unwrap();
    assert!(table(&out).truncated);

    // Single documents as JSON.
    let out = ok(d, "db.people.findOne({_id: 1})").await;
    let Output::Text { text, filetype } = &out[0] else { panic!("{out:?}") };
    assert_eq!(filetype.as_deref(), Some("json"));
    assert!(text.contains("\"$date\": \"2024-01-31T12:00:00Z\""), "{text}");
    let out = ok(d, "db.people.findOneAndUpdate({_id: 2}, {$inc: {age: 1}}, {returnNewDocument: true})").await;
    let Output::Text { text, .. } = &out[0] else { panic!() };
    assert!(text.contains("\"age\": 26"), "{text}");

    // Aggregation.
    let out = ok(d, "db.people.aggregate([{$group: {_id: '$senior', n: {$sum: 1}}}, {$sort: {n: -1}}])").await;
    assert_eq!(table(&out).rows.len(), 2);

    // Indexes.
    assert_eq!(status(&ok(d, "db.people.createIndex({name: 1}, {unique: true})").await), "created index name_1");
    assert_eq!(status(&ok(d, "db.people.createIndex({name: 1}, {unique: true})").await), "index name_1 already exists");
    assert_eq!(table(&ok(d, "db.people.getIndexes()").await).rows.len(), 2);

    // Commands: a raw document, runCommand with a cursor reply.
    let out = ok(d, "{ping: 1}").await;
    assert!(matches!(&out[0], Output::Text { text, .. } if text.contains("\"ok\"")));
    let out = ok(d, "db.runCommand({find: 'people', filter: {}, batchSize: 1})").await;
    let t = table(&out);
    assert_eq!(t.rows.len(), 1);
    assert!(t.truncated, "an open cursor means more");
    assert!(matches!(&ok(d, "db.stats()").await[0], Output::Text { .. }));
    assert!(matches!(&ok(d, "db.people.stats()").await[0], Output::Text { .. }));
    let out = ok(d, "db.getCollection('people').sampleFields(10)").await;
    assert!(table(&out).rows.iter().any(|r| r[0] == Value::text("addr.city")));
    let out = ok(d, "show collections").await;
    assert_eq!(table(&out).rows[0][0], Value::text("people"));
    assert!(table(&ok(d, "show dbs").await).rows.iter().any(|r| r[0] == Value::text("conduit_test")));

    // Errors: server errors keep their code, bad input says how to fix it.
    let e = run(d, "db.people.insertOne({_id: 1})", 10).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("duplicate key") && m.contains("11000")), "{e}");
    let e = run(d, "db.runCommand({frobnicate: 1})", 10).await.unwrap_err();
    assert!(matches!(&e, Error::Query(m) if m.contains("CommandNotFound")), "{e}");
    let e = run(d, "db.people.find({a: })", 10).await.unwrap_err();
    assert!(matches!(e, Error::Parse(_)));
    let e = run(d, "db.people.updateOne({}, {name: 'x'})", 10).await.unwrap_err();
    assert!(matches!(e, Error::Query(_) | Error::Parse(_)), "{e}");

    // The tree, one level at a time.
    let roots = d.children(&[]).await.unwrap();
    let db = roots.iter().find(|n| n.id == "conduit_test").expect("the test database");
    assert_eq!(db.kind, NodeKind::Database);
    let colls = d.children(&["conduit_test".into()]).await.unwrap();
    let people = colls.iter().find(|n| n.id == "people").unwrap();
    assert_eq!(people.detail.as_deref(), Some("~3 docs"));
    // The node's query names its database, so it runs whatever `use` says.
    ok(d, "use admin").await;
    let out = ok(d, people.query.as_deref().unwrap()).await;
    assert_eq!(table(&out).rows.len(), 3);
    for a in &people.actions {
        ok(d, &a.query).await;
    }
    let folders = d.children(&["conduit_test".into(), "people".into()]).await.unwrap();
    assert_eq!(folders.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["Indexes", "Fields"]);
    let path = |f: &str| vec!["conduit_test".to_owned(), "people".to_owned(), f.to_owned()];
    let indexes = d.children(&path("Indexes")).await.unwrap();
    assert!(indexes.iter().any(|n| n.id == "name_1" && n.detail.as_deref().unwrap_or("").contains("unique")));
    let fields = d.children(&path("Fields")).await.unwrap();
    assert_eq!(fields[0].id, "_id");
    assert!(fields.iter().any(|n| n.id == "addr.city" && n.detail.as_deref() == Some("string")));

    // Completions.
    ok(d, "use conduit_test").await;
    let items = d.completions().await.unwrap();
    assert!(items.len() <= 5000);
    assert!(items.iter().any(|c| c.label == "people"));
    assert!(items.iter().any(|c| c.label == "find"));
    assert!(items.iter().any(|c| c.label == "addr.city"));

    assert_eq!(status(&ok(d, "db.people.drop()").await), "dropped collection people");
    ok(d, "db.dropDatabase()").await;
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_server_is_a_connection_error() {
    if std::env::var("CONDUIT_TEST_MONGODB_URL").is_err() {
        return;
    }
    let url = ConnUrl::parse("mongodb://127.0.0.1:1/?serverSelectionTimeoutMS=500").unwrap();
    let Err(e) = (DRIVER.connect)(url).await else { panic!("connected to nothing") };
    assert!(e.is_connection(), "{e}");
}
