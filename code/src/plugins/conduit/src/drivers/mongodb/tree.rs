//! The sidebar tree (databases → collections → Indexes / Fields) and
//! completion items.

use crate::core::{Completion, CompletionKind, Error, Node, NodeKind, Result};
use futures::{StreamExt, TryStreamExt, stream};
use mongodb::{
    bson::{Document, doc},
    results::CollectionType,
};

use crate::drivers::mongodb::{
    client::Mongo,
    command::{COLLECTION_METHODS, CURSOR_METHODS, DB_METHODS},
    convert::{human_bytes, to_json},
    error::mongo,
    fields, run,
};

/// How many documents the Fields folder samples.
const FIELD_SAMPLE: i64 = 100;
/// Above this many collections, a database's listing skips the counts.
const MAX_COUNTED: usize = 200;
/// The most completion items.
const MAX_COMPLETIONS: usize = 5000;
/// Databases whose collections completion lists.
const MAX_COMPLETION_DBS: usize = 50;
/// Collections of the current database sampled for field names.
const MAX_SAMPLED_COLLECTIONS: usize = 20;

/// Literal constructors, for completion.
const CONSTRUCTORS: &[&str] =
    &["ObjectId", "ISODate", "NumberLong", "NumberInt", "NumberDecimal", "UUID", "Timestamp", "BinData", "RegExp"];

/// Query and update operators and aggregation stages, for completion.
const OPERATORS: &[&str] = &[
    "$eq",
    "$ne",
    "$gt",
    "$gte",
    "$lt",
    "$lte",
    "$in",
    "$nin",
    "$and",
    "$or",
    "$nor",
    "$not",
    "$exists",
    "$type",
    "$regex",
    "$options",
    "$expr",
    "$elemMatch",
    "$size",
    "$all",
    "$text",
    "$search",
    "$set",
    "$unset",
    "$inc",
    "$push",
    "$pull",
    "$addToSet",
    "$pop",
    "$rename",
    "$min",
    "$max",
    "$mul",
    "$currentDate",
    "$setOnInsert",
    "$match",
    "$project",
    "$group",
    "$sort",
    "$limit",
    "$skip",
    "$unwind",
    "$lookup",
    "$count",
    "$addFields",
    "$replaceRoot",
    "$facet",
    "$bucket",
    "$sample",
    "$out",
    "$merge",
    "$sum",
    "$avg",
    "$first",
    "$last",
];

/// `"name"` as a string literal.
fn quote(name: &str) -> String {
    serde_json::to_string(name).unwrap_or_else(|_| format!("{name:?}"))
}

/// `db.getSiblingDB("d").getCollection("c")`: names the database, so it
/// runs the same whatever `use` made current.
fn coll_ref(db: &str, coll: &str) -> String {
    format!("db.getSiblingDB({}).getCollection({})", quote(db), quote(coll))
}

impl Mongo {
    pub(crate) async fn tree(&self, path: &[String]) -> Result<Vec<Node>> {
        match path {
            [] => self.databases().await,
            [db] => self.collections(db).await,
            [db, coll] => Ok(vec![
                Node::branch("Indexes", NodeKind::Folder).query(format!("{}.getIndexes()", coll_ref(db, coll))),
                Node::branch("Fields", NodeKind::Folder)
                    .detail(format!("from {FIELD_SAMPLE} sampled documents"))
                    .query(format!("{}.sampleFields({FIELD_SAMPLE})", coll_ref(db, coll))),
            ]),
            [db, coll, folder] if folder == "Indexes" => self.indexes(db, coll).await,
            [db, coll, folder] if folder == "Fields" => self.fields(db, coll).await,
            _ => Ok(Vec::new()),
        }
    }

    async fn databases(&self) -> Result<Vec<Node>> {
        let dbs = self.client.list_databases().await.map_err(mongo)?;
        Ok(dbs
            .into_iter()
            .map(|d| {
                let sibling = format!("db.getSiblingDB({})", quote(&d.name));
                Node::branch(&d.name, NodeKind::Database)
                    .detail(human_bytes(d.size_on_disk as f64))
                    .action("Collections", format!("{sibling}.getCollectionNames()"))
                    .action("Stats", format!("{sibling}.stats()"))
            })
            .collect())
    }

    async fn collections(&self, db: &str) -> Result<Vec<Node>> {
        let database = self.client.database(db);
        let mut specs: Vec<_> = database.list_collections().await.map_err(mongo)?.try_collect().await.map_err(mongo)?;
        // System collections last.
        specs.sort_by(|a, b| (a.name.starts_with("system."), &a.name).cmp(&(b.name.starts_with("system."), &b.name)));
        let count = specs.len() <= MAX_COUNTED;
        let nodes = stream::iter(specs)
            .map(|spec| {
                let database = database.clone();
                async move {
                    let r = coll_ref(db, &spec.name);
                    let (kind, detail) = match spec.collection_type {
                        CollectionType::View => (NodeKind::View, Some("view".to_owned())),
                        _ if !count => (NodeKind::Collection, None),
                        _ => {
                            let n = database.collection::<Document>(&spec.name).estimated_document_count().await;
                            (NodeKind::Collection, n.ok().map(|n| format!("~{n} docs")))
                        },
                    };
                    let mut node = Node::branch(&spec.name, kind)
                        .query(format!("{r}.find({{}}).limit(50)"))
                        .action("Count", format!("{r}.countDocuments({{}})"))
                        .action("Indexes", format!("{r}.getIndexes()"))
                        .action("Stats", format!("{r}.stats()"))
                        .action("Sample fields", format!("{r}.sampleFields({FIELD_SAMPLE})"));
                    if let Some(d) = detail {
                        node = node.detail(d);
                    }
                    node
                }
            })
            .buffered(8)
            .collect()
            .await;
        Ok(nodes)
    }

    async fn indexes(&self, db: &str, coll: &str) -> Result<Vec<Node>> {
        let reply = self.client.database(db).run_command(doc! {"listIndexes": coll}).await.map_err(mongo)?;
        let batch = reply.get_document("cursor").and_then(|c| c.get_array("firstBatch")).map_err(Error::query)?;
        Ok(batch
            .iter()
            .filter_map(|b| b.as_document())
            .map(|ix| {
                let name = ix.get_str("name").unwrap_or("?");
                let mut detail =
                    ix.get_document("key").map(|k| to_json(&k.clone().into()).to_string()).unwrap_or_default();
                for flag in ["unique", "sparse", "hidden"] {
                    if ix.get_bool(flag).unwrap_or(false) {
                        detail.push(' ');
                        detail.push_str(flag);
                    }
                }
                if let Some(ttl) = ix.get("expireAfterSeconds") {
                    detail.push_str(&format!(" ttl {ttl}s"));
                }
                Node::leaf(name, NodeKind::Index).detail(detail)
            })
            .collect())
    }

    async fn fields(&self, db: &str, coll: &str) -> Result<Vec<Node>> {
        let docs = run::sample(&self.client.database(db).collection(coll), FIELD_SAMPLE).await?;
        Ok(fields::infer(&docs)
            .into_iter()
            .map(|f| Node::leaf(&f.path, NodeKind::Column).detail(f.types.join(" | ")))
            .collect())
    }

    pub(crate) async fn complete(&self) -> Result<Vec<Completion>> {
        let mut out = Vec::new();
        for (name, syntax) in COLLECTION_METHODS.iter().chain(DB_METHODS) {
            out.push(Completion::new(*name, CompletionKind::Function).detail(*syntax));
        }
        for name in CURSOR_METHODS.iter().chain(CONSTRUCTORS) {
            out.push(Completion::new(*name, CompletionKind::Function));
        }
        for op in OPERATORS {
            out.push(Completion::new(*op, CompletionKind::Keyword));
        }
        for kw in ["show dbs", "show collections", "use"] {
            out.push(Completion::new(kw, CompletionKind::Command));
        }
        let dbs = self.client.list_database_names().await.map_err(mongo)?;
        for db in &dbs {
            out.push(Completion::new(db, CompletionKind::Database));
        }
        let current = self.current();
        for db in dbs.iter().take(MAX_COMPLETION_DBS) {
            let Ok(names) = self.client.database(db).list_collection_names().await else { continue };
            for name in names {
                if out.len() >= MAX_COMPLETIONS {
                    return Ok(out);
                }
                out.push(Completion::new(name, CompletionKind::Collection).detail(db.clone()));
            }
        }
        // Field names from a sample of the current database's collections.
        let database = self.client.database(&current);
        let names = database.list_collection_names().await.unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        for name in names.iter().filter(|n| !n.starts_with("system.")).take(MAX_SAMPLED_COLLECTIONS) {
            let Ok(docs) = run::sample(&database.collection(name), 50).await else { continue };
            for f in fields::infer(&docs) {
                if out.len() >= MAX_COMPLETIONS {
                    return Ok(out);
                }
                if seen.insert(f.path.clone()) {
                    out.push(Completion::new(f.path, CompletionKind::Column).detail(name.clone()));
                }
            }
        }
        out.truncate(MAX_COMPLETIONS);
        Ok(out)
    }
}
