//! Running [`Command`]s: each one's server calls and what it shows.

use std::time::Duration;

use crate::core::{Error, Exec, Output, Result, Table, Value};
use futures::TryStreamExt;
use mongodb::{
    Collection, Cursor,
    bson::{self, Bson, Document, doc},
    options::{
        AggregateOptions, CountOptions, FindOneAndDeleteOptions, FindOneAndReplaceOptions, FindOneAndUpdateOptions,
        FindOneOptions, FindOptions, Hint, ReplaceOptions, UpdateModifications, UpdateOptions,
    },
};
use serde::de::DeserializeOwned;

use crate::drivers::mongodb::{
    client::Mongo,
    command::{CollOp, Command, DbOp, Find, Target, Update},
    convert::{cell, docs_table, human_bytes, pretty, to_json},
    error::mongo,
    fields,
};

impl Mongo {
    /// Run one command, sending what it shows to `exec.sink`.
    pub(crate) async fn run(&self, cmd: Command, exec: &Exec) -> Result<()> {
        let out = match cmd {
            Command::ShowDbs => self.show_dbs().await?,
            Command::ShowCollections => self.show_collections(&Target::Current, exec).await?,
            Command::Use(name) => {
                self.set_current(&name);
                Output::status(format!("switched to db {name}"))
            },
            Command::Db(target, op) => self.db_op(target, op, exec).await?,
            Command::Coll(target, name, op) => {
                let coll = self.db(&target).collection::<Document>(&name);
                self.coll_op(coll, op, exec).await?
            },
        };
        exec.sink.emit(out);
        Ok(())
    }

    async fn show_dbs(&self) -> Result<Output> {
        let dbs = self.client.list_databases().await.map_err(mongo)?;
        let mut t = Table::new(["name", "size", "empty"]);
        for d in dbs {
            t.push(vec![d.name.into(), human_bytes(d.size_on_disk as f64).into(), d.empty.into()]);
        }
        Ok(t.into())
    }

    async fn show_collections(&self, target: &Target, exec: &Exec) -> Result<Output> {
        let mut specs: Vec<_> =
            self.db(target).list_collections().await.map_err(mongo)?.try_collect().await.map_err(mongo)?;
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        let mut t = Table::new(["name", "type"]);
        t.truncated = specs.len() > exec.max_rows;
        for s in specs.into_iter().take(exec.max_rows) {
            t.push(vec![s.name.into(), format!("{:?}", s.collection_type).to_lowercase().into()]);
        }
        Ok(t.into())
    }

    async fn db_op(&self, target: Target, op: DbOp, exec: &Exec) -> Result<Output> {
        let db = self.db(&target);
        Ok(match op {
            DbOp::RunCommand(cmd) => self.command_reply(&db, cmd, exec).await?,
            DbOp::AdminCommand(cmd) => self.command_reply(&self.client.database("admin"), cmd, exec).await?,
            DbOp::Stats => Output::text_as(pretty(&db.run_command(doc! {"dbStats": 1}).await.map_err(mongo)?), "json"),
            DbOp::CollectionNames => {
                let mut names = db.list_collection_names().await.map_err(mongo)?;
                names.sort();
                let mut t = Table::new(["name"]);
                t.truncated = names.len() > exec.max_rows;
                names.into_iter().take(exec.max_rows).for_each(|n| t.push_row([n]));
                t.into()
            },
            DbOp::GetName => Output::text(db.name()),
            DbOp::Version => {
                let info = self.client.database("admin").run_command(doc! {"buildInfo": 1}).await.map_err(mongo)?;
                Output::text(info.get_str("version").unwrap_or("unknown"))
            },
            DbOp::CreateCollection(name, options) => {
                let mut cmd = doc! {"create": &name};
                cmd.extend(options);
                db.run_command(cmd).await.map_err(mongo)?;
                Output::status(format!("created collection {name}"))
            },
            DbOp::DropDatabase => {
                db.drop().await.map_err(mongo)?;
                Output::status(format!("dropped database {}", db.name()))
            },
        })
    }

    /// A command's reply: a table when it opened a cursor (`find`,
    /// `aggregate`, `listCollections`…), the reply as JSON otherwise.
    async fn command_reply(&self, db: &mongodb::Database, cmd: Document, exec: &Exec) -> Result<Output> {
        let reply = db.run_command(cmd).await.map_err(mongo)?;
        let Ok(cursor) = reply.get_document("cursor") else {
            return Ok(Output::text_as(pretty(&reply), "json"));
        };
        let Ok(batch) = cursor.get_array("firstBatch") else {
            return Ok(Output::text_as(pretty(&reply), "json"));
        };
        let docs: Vec<Document> = batch.iter().filter_map(|b| b.as_document().cloned()).collect();
        let id = cursor.get_i64("id").unwrap_or(0);
        // Don't leave the server cursor open for its idle timeout.
        if id != 0
            && let Some(ns) = cursor.get_str("ns").ok().and_then(|ns| ns.split_once('.'))
        {
            let kill = doc! {"killCursors": ns.1, "cursors": [id]};
            let _ = self.client.database(ns.0).run_command(kill).await;
        }
        let truncated = id != 0 || docs.len() > exec.max_rows;
        Ok(docs_output(docs.into_iter().take(exec.max_rows).collect(), truncated))
    }

    async fn coll_op(&self, coll: Collection<Document>, op: CollOp, exec: &Exec) -> Result<Output> {
        Ok(match op {
            CollOp::Find(find) => return find_docs(&coll, *find, exec).await,
            CollOp::FindOne { filter, projection } => {
                let mut options = FindOneOptions::default();
                options.projection = projection;
                let found = coll.find_one(filter).with_options(options).await.map_err(mongo)?;
                one_doc(found)
            },
            CollOp::Aggregate { pipeline, options, limit } => {
                let options: AggregateOptions = options_from(options)?;
                let cursor = coll.aggregate(pipeline).with_options(options).await.map_err(mongo)?;
                let (docs, truncated) = read_cursor(cursor, limit, exec.max_rows).await?;
                docs_output(docs, truncated)
            },
            CollOp::CountDocuments { filter, options } => {
                let options: CountOptions = options_from(options)?;
                count_output(coll.count_documents(filter).with_options(options).await.map_err(mongo)?)
            },
            CollOp::EstimatedCount => count_output(coll.estimated_document_count().await.map_err(mongo)?),
            CollOp::Distinct { field, filter } => {
                let values = coll.distinct(&field, filter).await.map_err(mongo)?;
                let mut t = Table::new([field.as_str()]);
                t.truncated = values.len() > exec.max_rows;
                for v in values.iter().take(exec.max_rows) {
                    t.push(vec![cell(v)]);
                }
                t.into()
            },
            CollOp::InsertOne(d) => {
                let r = coll.insert_one(d).await.map_err(mongo)?;
                Output::status(format!("inserted 1, _id: {}", id_text(&r.inserted_id)))
            },
            CollOp::InsertMany(docs) => {
                if docs.is_empty() {
                    return Err(Error::parse("insertMany: the array is empty"));
                }
                let r = coll.insert_many(docs).await.map_err(mongo)?;
                Output::status(format!("inserted {}", r.inserted_ids.len()))
            },
            CollOp::Update { filter, update, many, options } => {
                let options: UpdateOptions = options_from(options)?;
                let update = modifications(update);
                let r = if many {
                    coll.update_many(filter, update).with_options(options).await
                } else {
                    coll.update_one(filter, update).with_options(options).await
                }
                .map_err(mongo)?;
                update_status(r.matched_count, r.modified_count, r.upserted_id.as_ref())
            },
            CollOp::Replace { filter, replacement, options } => {
                let options: ReplaceOptions = options_from(options)?;
                let r = coll.replace_one(filter, replacement).with_options(options).await.map_err(mongo)?;
                update_status(r.matched_count, r.modified_count, r.upserted_id.as_ref())
            },
            CollOp::Delete { filter, many } => {
                let r =
                    if many { coll.delete_many(filter).await } else { coll.delete_one(filter).await }.map_err(mongo)?;
                Output::status(format!("deleted {}", r.deleted_count))
            },
            CollOp::FindOneAndUpdate { filter, update, options } => {
                let options: FindOneAndUpdateOptions = options_from(return_document(options))?;
                let found = coll
                    .find_one_and_update(filter, modifications(update))
                    .with_options(options)
                    .await
                    .map_err(mongo)?;
                one_doc(found)
            },
            CollOp::FindOneAndReplace { filter, replacement, options } => {
                let options: FindOneAndReplaceOptions = options_from(return_document(options))?;
                let found =
                    coll.find_one_and_replace(filter, replacement).with_options(options).await.map_err(mongo)?;
                one_doc(found)
            },
            CollOp::FindOneAndDelete { filter, options } => {
                let options: FindOneAndDeleteOptions = options_from(options)?;
                one_doc(coll.find_one_and_delete(filter).with_options(options).await.map_err(mongo)?)
            },
            CollOp::CreateIndex { keys, options } => {
                let mut index = doc! {"key": &keys};
                if !options.contains_key("name") {
                    index.insert("name", index_name(&keys));
                }
                index.extend(options);
                let name = index.get_str("name").unwrap_or_default().to_owned();
                let cmd = doc! {"createIndexes": coll.name(), "indexes": [index]};
                let reply = coll_db(self, &coll).run_command(cmd).await.map_err(mongo)?;
                let before = reply.get("numIndexesBefore").and_then(crate::drivers::mongodb::syntax::number);
                let after = reply.get("numIndexesAfter").and_then(crate::drivers::mongodb::syntax::number);
                if before.is_some() && before == after {
                    Output::status(format!("index {name} already exists"))
                } else {
                    Output::status(format!("created index {name}"))
                }
            },
            CollOp::GetIndexes => {
                let reply = coll_db(self, &coll).run_command(doc! {"listIndexes": coll.name()}).await.map_err(mongo)?;
                let docs: Vec<Document> = reply
                    .get_document("cursor")
                    .and_then(|c| c.get_array("firstBatch"))
                    .map(|b| b.iter().filter_map(|d| d.as_document().cloned()).collect())
                    .unwrap_or_default();
                docs_output(docs, false)
            },
            CollOp::DropIndex(index) => {
                let label = match &index {
                    Bson::String(s) => s.clone(),
                    other => to_json(other).to_string(),
                };
                let cmd = doc! {"dropIndexes": coll.name(), "index": index};
                coll_db(self, &coll).run_command(cmd).await.map_err(mongo)?;
                Output::status(format!("dropped index {label}"))
            },
            CollOp::Drop => {
                coll.drop().await.map_err(mongo)?;
                Output::status(format!("dropped collection {}", coll.name()))
            },
            CollOp::Stats => {
                let pipeline = [doc! {"$collStats": {"storageStats": {}}}];
                let mut cursor = coll.aggregate(pipeline).await.map_err(mongo)?;
                match cursor.try_next().await.map_err(mongo)? {
                    Some(stats) => Output::text_as(pretty(&stats), "json"),
                    None => Output::status("no stats"),
                }
            },
            CollOp::SampleFields(n) => {
                let docs = sample(&coll, n).await?;
                let found = fields::infer(&docs);
                let mut t = Table::new(["field", "types", "present"]);
                for f in found.iter().take(exec.max_rows) {
                    let share = f.count as f64 * 100.0 / docs.len().max(1) as f64;
                    t.push(vec![f.path.clone().into(), f.types.join(" | ").into(), format!("{share:.0}%").into()]);
                }
                t.truncated = found.len() > exec.max_rows;
                Output::from(t.titled(format!("fields of {} sampled documents", docs.len())))
            },
        })
    }
}

/// The database `coll` is in.
fn coll_db(m: &Mongo, coll: &Collection<Document>) -> mongodb::Database {
    m.client.database(&coll.namespace().db)
}

/// Up to `n` random documents of `coll`.
pub(crate) async fn sample(coll: &Collection<Document>, n: i64) -> Result<Vec<Document>> {
    let cursor = coll.aggregate([doc! {"$sample": {"size": n}}]).await.map_err(mongo)?;
    cursor.try_collect().await.map_err(mongo)
}

async fn find_docs(coll: &Collection<Document>, f: Find, exec: &Exec) -> Result<Output> {
    let hint = f.hint.map(|h| match h {
        Bson::Document(keys) => Ok(Hint::Keys(keys)),
        Bson::String(name) => Ok(Hint::Name(name)),
        _ => Err(Error::parse("hint: expected an index name or key document")),
    });
    let hint = hint.transpose()?;
    if f.count {
        let mut options = CountOptions::default();
        options.skip = f.skip;
        options.limit = f.limit.filter(|&l| l != 0).map(i64::unsigned_abs);
        options.hint = hint;
        options.max_time = f.max_time_ms.map(Duration::from_millis);
        return Ok(count_output(coll.count_documents(f.filter).with_options(options).await.map_err(mongo)?));
    }
    // One more than shown, to know whether there were more.
    let cap = exec.max_rows as i64 + 1;
    let limit = match f.limit.map(i64::abs).filter(|&l| l > 0) {
        Some(l) if l < cap => l,
        _ => cap,
    };
    let mut options = FindOptions::default();
    options.projection = f.projection;
    options.sort = f.sort;
    options.skip = f.skip;
    options.limit = Some(limit);
    options.hint = hint;
    options.max_time = f.max_time_ms.map(Duration::from_millis);
    let cursor = coll.find(f.filter).with_options(options).await.map_err(mongo)?;
    let (docs, truncated) = read_cursor(cursor, None, exec.max_rows).await?;
    Ok(docs_output(docs, truncated))
}

/// Up to `max_rows` documents of `cursor` (and fewer when `limit` says so);
/// whether there were more. Dropping the cursor kills it on the server.
async fn read_cursor(
    mut cursor: Cursor<Document>,
    limit: Option<i64>,
    max_rows: usize,
) -> Result<(Vec<Document>, bool)> {
    let wanted = limit.map(|l| l.unsigned_abs() as usize).filter(|&l| l > 0);
    let mut docs = Vec::new();
    while let Some(d) = cursor.try_next().await.map_err(mongo)? {
        if wanted.is_some_and(|w| docs.len() >= w) {
            break;
        }
        if docs.len() >= max_rows {
            return Ok((docs, true));
        }
        docs.push(d);
    }
    Ok((docs, false))
}

/// Documents as a table, or a status when there are none.
fn docs_output(docs: Vec<Document>, truncated: bool) -> Output {
    if docs.is_empty() {
        return Output::status("no documents");
    }
    let mut t = docs_table(&docs);
    t.truncated = truncated;
    t.into()
}

/// One document as JSON, or a status when nothing matched.
fn one_doc(doc: Option<Document>) -> Output {
    match doc {
        Some(d) => Output::text_as(pretty(&d), "json"),
        None => Output::status("no matching document"),
    }
}

fn count_output(n: u64) -> Output {
    let mut t = Table::new(["count"]);
    t.push(vec![Value::UInt(n)]);
    t.into()
}

fn update_status(matched: u64, modified: u64, upserted: Option<&Bson>) -> Output {
    let mut s = format!("matched {matched}, modified {modified}");
    if let Some(id) = upserted {
        s.push_str(&format!(", upserted _id: {}", id_text(id)));
    }
    Output::status(s)
}

/// An `_id` as mongosh shows it (`ObjectId('…')`).
fn id_text(id: &Bson) -> String {
    match id {
        Bson::ObjectId(oid) => format!("ObjectId('{}')", oid.to_hex()),
        other => to_json(other).to_string(),
    }
}

fn modifications(update: Update) -> UpdateModifications {
    match update {
        Update::Document(d) => UpdateModifications::Document(d),
        Update::Pipeline(p) => UpdateModifications::Pipeline(p),
    }
}

/// mongosh's `returnNewDocument: true` as the driver's `returnDocument`.
fn return_document(mut options: Document) -> Document {
    if let Some(Bson::Boolean(new)) = options.remove("returnNewDocument") {
        options.insert("returnDocument", if new { "after" } else { "before" });
    }
    options
}

/// A method's options document as the driver's options.
fn options_from<T: DeserializeOwned + Default>(options: Document) -> Result<T> {
    if options.is_empty() {
        return Ok(T::default());
    }
    bson::deserialize_from_document(options).map_err(|e| Error::parse(format!("bad options: {e}")))
}

/// The name MongoDB gives an index on `keys` (`a_1_b_-1`).
fn index_name(keys: &Document) -> String {
    keys.iter()
        .map(|(k, v)| {
            let dir = match v {
                Bson::String(s) => s.clone(),
                other => {
                    crate::drivers::mongodb::syntax::number(other).map_or_else(|| other.to_string(), |n| format!("{n}"))
                },
            };
            format!("{k}_{dir}")
        })
        .collect::<Vec<_>>()
        .join("_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_names() {
        assert_eq!(index_name(&doc! {"a": 1, "b": -1}), "a_1_b_-1");
        assert_eq!(index_name(&doc! {"t": "text"}), "t_text");
        assert_eq!(index_name(&doc! {"x": 1.0}), "x_1");
    }

    #[test]
    fn options_parse() {
        let o: UpdateOptions = options_from(doc! {"upsert": true, "arrayFilters": [{"x": 1}]}).unwrap();
        assert_eq!(o.upsert, Some(true));
        assert_eq!(o.array_filters.map(|a| a.len()), Some(1));
        let o: FindOneAndUpdateOptions = options_from(return_document(doc! {"returnNewDocument": true})).unwrap();
        assert!(matches!(o.return_document, Some(mongodb::options::ReturnDocument::After)));
        assert!(options_from::<UpdateOptions>(doc! {"upsert": "yes"}).is_err());
    }
}
