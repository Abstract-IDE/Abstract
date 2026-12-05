//! What a parsed statement asks for: [`syntax::Statement`]s checked and
//! turned into [`Command`]s (method names, argument counts and types), with a
//! usage hint when they don't fit.

use crate::core::{Error, Result};
use mongodb::bson::{Bson, Document};

use crate::drivers::mongodb::syntax::{self, Seg, Statement};

/// One thing to run.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    /// `show dbs`.
    ShowDbs,
    /// `show collections`.
    ShowCollections,
    /// `use <db>`.
    Use(String),
    /// Something on a database.
    Db(Target, DbOp),
    /// Something on a collection.
    Coll(Target, String, CollOp),
}

/// Which database a command runs against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// The current one (`db.…`, changed by `use`).
    Current,
    /// `db.getSiblingDB("name").…`.
    Named(String),
}

/// A database method.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DbOp {
    /// `db.runCommand({…})`, or a document on its own.
    RunCommand(Document),
    /// `db.adminCommand({…})`: a command on `admin`.
    AdminCommand(Document),
    Stats,
    CollectionNames,
    GetName,
    Version,
    CreateCollection(String, Document),
    DropDatabase,
}

/// A collection method (with its chained cursor methods folded in).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CollOp {
    Find(Box<Find>),
    FindOne { filter: Document, projection: Option<Document> },
    Aggregate { pipeline: Vec<Document>, options: Document, limit: Option<i64> },
    CountDocuments { filter: Document, options: Document },
    EstimatedCount,
    Distinct { field: String, filter: Document },
    InsertOne(Document),
    InsertMany(Vec<Document>),
    Update { filter: Document, update: Update, many: bool, options: Document },
    Replace { filter: Document, replacement: Document, options: Document },
    Delete { filter: Document, many: bool },
    FindOneAndUpdate { filter: Document, update: Update, options: Document },
    FindOneAndReplace { filter: Document, replacement: Document, options: Document },
    FindOneAndDelete { filter: Document, options: Document },
    CreateIndex { keys: Document, options: Document },
    GetIndexes,
    DropIndex(Bson),
    Drop,
    Stats,
    SampleFields(i64),
}

/// `find` with its cursor modifiers.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Find {
    pub filter: Document,
    pub projection: Option<Document>,
    pub sort: Option<Document>,
    pub skip: Option<u64>,
    pub limit: Option<i64>,
    pub hint: Option<Bson>,
    pub max_time_ms: Option<u64>,
    /// `.count()` at the end: count the matches instead.
    pub count: bool,
}

/// An update: a document of operators, or an aggregation pipeline.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Update {
    Document(Document),
    Pipeline(Vec<Document>),
}

/// The collection methods, with their syntax (for usage hints and
/// completion).
pub(crate) const COLLECTION_METHODS: &[(&str, &str)] = &[
    ("find", "find(filter?, projection?)[.sort({…})][.skip(n)][.limit(n)][.projection({…})][.count()]"),
    ("findOne", "findOne(filter?, projection?)"),
    ("aggregate", "aggregate([stage, …], options?)"),
    ("countDocuments", "countDocuments(filter?, {limit?, skip?}?)"),
    ("estimatedDocumentCount", "estimatedDocumentCount()"),
    ("count", "count(filter?)"),
    ("distinct", "distinct(\"field\", filter?)"),
    ("insertOne", "insertOne({…})"),
    ("insertMany", "insertMany([{…}, …])"),
    ("insert", "insert({…} | [{…}, …])"),
    ("updateOne", "updateOne(filter, update | [pipeline], {upsert?, arrayFilters?, hint?}?)"),
    ("updateMany", "updateMany(filter, update | [pipeline], {upsert?, arrayFilters?, hint?}?)"),
    ("replaceOne", "replaceOne(filter, replacement, {upsert?}?)"),
    ("deleteOne", "deleteOne(filter)"),
    ("deleteMany", "deleteMany(filter)"),
    (
        "findOneAndUpdate",
        "findOneAndUpdate(filter, update, {upsert?, returnDocument?: \"after\", projection?, sort?}?)",
    ),
    ("findOneAndReplace", "findOneAndReplace(filter, replacement, {upsert?, returnDocument?, projection?, sort?}?)"),
    ("findOneAndDelete", "findOneAndDelete(filter, {projection?, sort?}?)"),
    ("createIndex", "createIndex({field: 1, …}, {name?, unique?, sparse?, expireAfterSeconds?, …}?)"),
    ("getIndexes", "getIndexes()"),
    ("dropIndex", "dropIndex(\"name\" | {field: 1})"),
    ("drop", "drop()"),
    ("stats", "stats()"),
    ("sampleFields", "sampleFields(n?)  (Conduit: the fields of n sampled documents, default 100)"),
];

/// The database methods, with their syntax.
pub(crate) const DB_METHODS: &[(&str, &str)] = &[
    ("runCommand", "db.runCommand({…})"),
    ("adminCommand", "db.adminCommand({…})"),
    ("stats", "db.stats()"),
    ("getCollectionNames", "db.getCollectionNames()"),
    ("getCollection", "db.getCollection(\"name\").<method>(…)"),
    ("getSiblingDB", "db.getSiblingDB(\"name\").<…>"),
    ("getName", "db.getName()"),
    ("version", "db.version()"),
    ("createCollection", "db.createCollection(\"name\", options?)"),
    ("dropDatabase", "db.dropDatabase()"),
];

/// Cursor methods chained after `find` / `aggregate`.
pub(crate) const CURSOR_METHODS: &[&str] =
    &["sort", "limit", "skip", "projection", "count", "toArray", "pretty", "hint", "maxTimeMS", "batchSize"];

/// Parse `src` into the commands it runs, in order.
pub(crate) fn commands(src: &str) -> Result<Vec<Command>> {
    syntax::parse(src)?.into_iter().map(command).collect()
}

fn command(stmt: Statement) -> Result<Command> {
    match stmt {
        Statement::Show(what) => match what.as_str() {
            "dbs" | "databases" => Ok(Command::ShowDbs),
            "collections" | "tables" => Ok(Command::ShowCollections),
            other => Err(Error::parse(format!("show {other}: expected `show dbs` or `show collections`"))),
        },
        Statement::Use(db) => Ok(Command::Use(db)),
        Statement::Document(doc) => Ok(Command::Db(Target::Current, DbOp::RunCommand(doc))),
        Statement::Chain(segs) => chain(segs),
    }
}

/// A call chain's segments, consumed from the front.
struct Chain {
    segs: std::vec::IntoIter<Seg>,
    peeked: Option<Seg>,
}

impl Chain {
    fn next(&mut self) -> Option<Seg> {
        self.peeked.take().or_else(|| self.segs.next())
    }

    fn peek(&mut self) -> Option<&Seg> {
        if self.peeked.is_none() {
            self.peeked = self.segs.next();
        }
        self.peeked.as_ref()
    }

    /// The arguments of the call after method `name`.
    fn call(&mut self, name: &str) -> Result<Vec<Bson>> {
        match self.next() {
            Some(Seg::Call(args)) => Ok(args),
            _ => Err(Error::parse(format!("`{name}` is a method: call it with `(…)`"))),
        }
    }
}

fn chain(segs: Vec<Seg>) -> Result<Command> {
    let mut c = Chain { segs: segs.into_iter(), peeked: None };
    c.next(); // `db`
    let mut target = Target::Current;
    let mut collection: Vec<String> = Vec::new();
    loop {
        let Some(seg) = c.next() else {
            return Err(if collection.is_empty() {
                Error::parse("`db` alone does nothing: call a method (`db.<collection>.find()`, `db.stats()`)")
            } else {
                Error::parse(format!("db.{0}: call a method on it (`db.{0}.find()`)", collection.join(".")))
            });
        };
        match seg {
            Seg::Index(name) if collection.is_empty() => {
                return coll_method(target, name, &mut c);
            },
            Seg::Name(name) if collection.is_empty() && matches!(c.peek(), Some(Seg::Call(_))) => {
                let args = c.call(&name)?;
                match name.as_str() {
                    "getSiblingDB" | "getDB" => {
                        target = Target::Named(string_arg(&args, 0, "db.getSiblingDB(\"name\")")?);
                    },
                    "getCollection" => {
                        let coll = string_arg(&args, 0, "db.getCollection(\"name\")")?;
                        return coll_method(target, coll, &mut c);
                    },
                    _ => {
                        let op = db_method(&name, args)?;
                        no_more(&mut c, &name)?;
                        return Ok(Command::Db(target, op));
                    },
                }
            },
            // `db.a.b.find()` is collection `a.b`.
            Seg::Name(name) if matches!(c.peek(), Some(Seg::Call(_))) => {
                let coll = collection.join(".");
                return coll_method_named(target, coll, name, &mut c);
            },
            Seg::Name(name) => collection.push(name),
            Seg::Call(_) | Seg::Index(_) => {
                return Err(Error::parse("unexpected call: expected `db.<collection>.<method>(…)`"));
            },
        }
    }
}

fn no_more(c: &mut Chain, after: &str) -> Result<()> {
    match c.next() {
        None => Ok(()),
        Some(Seg::Name(n)) => Err(Error::parse(format!("`.{n}` can't follow `{after}(…)`"))),
        Some(_) => Err(Error::parse(format!("unexpected text after `{after}(…)`"))),
    }
}

fn db_method(name: &str, args: Vec<Bson>) -> Result<DbOp> {
    let usage = DB_METHODS.iter().find(|(n, _)| *n == name).map_or("", |(_, u)| *u);
    Ok(match name {
        "runCommand" => DbOp::RunCommand(command_arg(&args, usage)?),
        "adminCommand" => DbOp::AdminCommand(command_arg(&args, usage)?),
        "stats" => DbOp::Stats,
        "getCollectionNames" => DbOp::CollectionNames,
        "getName" => DbOp::GetName,
        "version" => DbOp::Version,
        "createCollection" => {
            DbOp::CreateCollection(string_arg(&args, 0, usage)?, opt_doc(&args, 1, usage)?.unwrap_or_default())
        },
        "dropDatabase" => DbOp::DropDatabase,
        other => {
            return Err(Error::parse(format!(
                "unknown database method `db.{other}()`; known: {}",
                DB_METHODS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
            )));
        },
    })
}

/// `runCommand("ping")` or `runCommand({ping: 1})`.
fn command_arg(args: &[Bson], usage: &str) -> Result<Document> {
    match args.first() {
        Some(Bson::String(name)) => {
            let mut d = Document::new();
            d.insert(name.clone(), 1);
            Ok(d)
        },
        Some(Bson::Document(d)) => Ok(d.clone()),
        _ => Err(Error::parse(format!("expected a command document; usage: {usage}"))),
    }
}

fn coll_method(target: Target, coll: String, c: &mut Chain) -> Result<Command> {
    match c.next() {
        Some(Seg::Name(method)) => coll_method_named(target, coll, method, c),
        _ => Err(Error::parse(format!("call a method on collection {coll:?} (`.find()`, `.aggregate([…])`…)"))),
    }
}

fn coll_method_named(target: Target, coll: String, method: String, c: &mut Chain) -> Result<Command> {
    if coll.is_empty() {
        return Err(Error::parse(format!("unknown database method `db.{method}()`")));
    }
    let args = c.call(&method)?;
    let usage = match COLLECTION_METHODS.iter().find(|(n, _)| *n == method) {
        Some((_, u)) => *u,
        None => {
            return Err(Error::parse(format!(
                "unknown collection method `{method}`; known: {}",
                COLLECTION_METHODS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
            )));
        },
    };
    let usage = format!("db.{coll}.{usage}");
    let op = match method.as_str() {
        "find" => {
            let mut find = Find {
                filter: opt_doc(&args, 0, &usage)?.unwrap_or_default(),
                projection: opt_doc(&args, 1, &usage)?,
                ..Find::default()
            };
            cursor_methods(c, &usage, |name, args| {
                match name {
                    "sort" => find.sort = Some(doc_arg(args, 0, &usage)?),
                    "projection" => find.projection = Some(doc_arg(args, 0, &usage)?),
                    "skip" => find.skip = Some(int_arg(args, 0, &usage)?.max(0) as u64),
                    "limit" => find.limit = Some(int_arg(args, 0, &usage)?),
                    "hint" => find.hint = args.first().cloned(),
                    "maxTimeMS" => find.max_time_ms = Some(int_arg(args, 0, &usage)?.max(0) as u64),
                    "count" => find.count = true,
                    _ => {},
                }
                Ok(())
            })?;
            CollOp::Find(Box::new(find))
        },
        "findOne" => {
            let op = CollOp::FindOne {
                filter: opt_doc(&args, 0, &usage)?.unwrap_or_default(),
                projection: opt_doc(&args, 1, &usage)?,
            };
            no_more(c, &method)?;
            op
        },
        "aggregate" => {
            let pipeline = match args.first() {
                Some(Bson::Array(stages)) => docs(stages, &usage)?,
                Some(Bson::Document(_)) => docs(&args, &usage)?,
                _ => return Err(Error::parse(format!("expected a pipeline array; usage: {usage}"))),
            };
            let options = if matches!(args.first(), Some(Bson::Array(_))) {
                opt_doc(&args, 1, &usage)?.unwrap_or_default()
            } else {
                Document::new()
            };
            let mut limit = None;
            cursor_methods(c, &usage, |name, args| {
                match name {
                    "limit" => limit = Some(int_arg(args, 0, &usage)?),
                    "toArray" | "pretty" | "batchSize" => {},
                    other => return Err(Error::parse(format!("`.{other}()` isn't supported after aggregate"))),
                }
                Ok(())
            })?;
            CollOp::Aggregate { pipeline, options, limit }
        },
        "countDocuments" | "count" => {
            let op = CollOp::CountDocuments {
                filter: opt_doc(&args, 0, &usage)?.unwrap_or_default(),
                options: opt_doc(&args, 1, &usage)?.unwrap_or_default(),
            };
            no_more(c, &method)?;
            op
        },
        "estimatedDocumentCount" => end(c, &method, CollOp::EstimatedCount)?,
        "distinct" => {
            let op = CollOp::Distinct {
                field: string_arg(&args, 0, &usage)?,
                filter: opt_doc(&args, 1, &usage)?.unwrap_or_default(),
            };
            end(c, &method, op)?
        },
        "insertOne" => end(c, &method, CollOp::InsertOne(doc_arg(&args, 0, &usage)?))?,
        "insertMany" => match args.first() {
            Some(Bson::Array(items)) => end(c, &method, CollOp::InsertMany(docs(items, &usage)?))?,
            _ => return Err(Error::parse(format!("expected an array of documents; usage: {usage}"))),
        },
        "insert" => match args.first() {
            Some(Bson::Array(items)) => end(c, &method, CollOp::InsertMany(docs(items, &usage)?))?,
            _ => end(c, &method, CollOp::InsertOne(doc_arg(&args, 0, &usage)?))?,
        },
        "updateOne" | "updateMany" => {
            let op = CollOp::Update {
                filter: doc_arg(&args, 0, &usage)?,
                update: update_arg(&args, 1, &usage)?,
                many: method == "updateMany",
                options: opt_doc(&args, 2, &usage)?.unwrap_or_default(),
            };
            end(c, &method, op)?
        },
        "replaceOne" => {
            let op = CollOp::Replace {
                filter: doc_arg(&args, 0, &usage)?,
                replacement: doc_arg(&args, 1, &usage)?,
                options: opt_doc(&args, 2, &usage)?.unwrap_or_default(),
            };
            end(c, &method, op)?
        },
        "deleteOne" | "deleteMany" => {
            let op = CollOp::Delete { filter: doc_arg(&args, 0, &usage)?, many: method == "deleteMany" };
            end(c, &method, op)?
        },
        "findOneAndUpdate" => {
            let op = CollOp::FindOneAndUpdate {
                filter: doc_arg(&args, 0, &usage)?,
                update: update_arg(&args, 1, &usage)?,
                options: opt_doc(&args, 2, &usage)?.unwrap_or_default(),
            };
            end(c, &method, op)?
        },
        "findOneAndReplace" => {
            let op = CollOp::FindOneAndReplace {
                filter: doc_arg(&args, 0, &usage)?,
                replacement: doc_arg(&args, 1, &usage)?,
                options: opt_doc(&args, 2, &usage)?.unwrap_or_default(),
            };
            end(c, &method, op)?
        },
        "findOneAndDelete" => {
            let op = CollOp::FindOneAndDelete {
                filter: doc_arg(&args, 0, &usage)?,
                options: opt_doc(&args, 1, &usage)?.unwrap_or_default(),
            };
            end(c, &method, op)?
        },
        "createIndex" => {
            let op = CollOp::CreateIndex {
                keys: doc_arg(&args, 0, &usage)?,
                options: opt_doc(&args, 1, &usage)?.unwrap_or_default(),
            };
            end(c, &method, op)?
        },
        "getIndexes" => end(c, &method, CollOp::GetIndexes)?,
        "dropIndex" => match args.first() {
            Some(index @ (Bson::String(_) | Bson::Document(_))) => end(c, &method, CollOp::DropIndex(index.clone()))?,
            _ => return Err(Error::parse(format!("expected an index name or key document; usage: {usage}"))),
        },
        "drop" => end(c, &method, CollOp::Drop)?,
        "stats" => end(c, &method, CollOp::Stats)?,
        "sampleFields" => {
            let n = match args.first() {
                None => 100,
                Some(_) => int_arg(&args, 0, &usage)?.clamp(1, 10_000),
            };
            end(c, &method, CollOp::SampleFields(n))?
        },
        _ => unreachable!("every listed method is handled"),
    };
    Ok(Command::Coll(target, coll, op))
}

/// `op`, when nothing follows the call.
fn end(c: &mut Chain, method: &str, op: CollOp) -> Result<CollOp> {
    no_more(c, method)?;
    Ok(op)
}

/// Each chained cursor method, in order.
fn cursor_methods(c: &mut Chain, usage: &str, mut each: impl FnMut(&str, &[Bson]) -> Result<()>) -> Result<()> {
    while let Some(seg) = c.next() {
        let Seg::Name(name) = seg else {
            return Err(Error::parse(format!("unexpected text in the chain; usage: {usage}")));
        };
        if !CURSOR_METHODS.contains(&name.as_str()) {
            return Err(Error::parse(format!(
                "unknown cursor method `.{name}()`; known: {}",
                CURSOR_METHODS.join(", ")
            )));
        }
        let args = c.call(&name)?;
        each(&name, &args)?;
    }
    Ok(())
}

fn string_arg(args: &[Bson], i: usize, usage: &str) -> Result<String> {
    match args.get(i) {
        Some(Bson::String(s)) => Ok(s.clone()),
        _ => Err(Error::parse(format!("argument {} must be a string; usage: {usage}", i + 1))),
    }
}

fn doc_arg(args: &[Bson], i: usize, usage: &str) -> Result<Document> {
    opt_doc(args, i, usage)?
        .ok_or_else(|| Error::parse(format!("argument {} (a document) is missing; usage: {usage}", i + 1)))
}

/// Argument `i` as a document, `None` when missing (or `null`/`undefined`).
fn opt_doc(args: &[Bson], i: usize, usage: &str) -> Result<Option<Document>> {
    match args.get(i) {
        None | Some(Bson::Null | Bson::Undefined) => Ok(None),
        Some(Bson::Document(d)) => Ok(Some(d.clone())),
        Some(_) => Err(Error::parse(format!("argument {} must be a document; usage: {usage}", i + 1))),
    }
}

fn int_arg(args: &[Bson], i: usize, usage: &str) -> Result<i64> {
    match args.get(i).and_then(syntax::number) {
        Some(n) if n.fract() == 0.0 => Ok(n as i64),
        _ => Err(Error::parse(format!("argument {} must be an integer; usage: {usage}", i + 1))),
    }
}

fn update_arg(args: &[Bson], i: usize, usage: &str) -> Result<Update> {
    match args.get(i) {
        Some(Bson::Document(d)) => Ok(Update::Document(d.clone())),
        Some(Bson::Array(stages)) => Ok(Update::Pipeline(docs(stages, usage)?)),
        _ => Err(Error::parse(format!("argument {} must be an update document or pipeline; usage: {usage}", i + 1))),
    }
}

fn docs(items: &[Bson], usage: &str) -> Result<Vec<Document>> {
    items
        .iter()
        .map(|b| match b {
            Bson::Document(d) => Ok(d.clone()),
            _ => Err(Error::parse(format!("expected documents in the array; usage: {usage}"))),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use mongodb::bson::doc;

    use super::*;

    fn one(src: &str) -> Command {
        let mut cmds = commands(src).unwrap();
        assert_eq!(cmds.len(), 1, "{src}");
        cmds.remove(0)
    }

    fn coll(src: &str) -> (Target, String, CollOp) {
        match one(src) {
            Command::Coll(t, c, op) => (t, c, op),
            other => panic!("{src}: {other:?}"),
        }
    }

    fn err(src: &str) -> String {
        commands(src).unwrap_err().to_string()
    }

    #[test]
    fn find_with_modifiers() {
        let (t, c, op) = coll("db.users.find({a: 1}, {b: 1}).sort({c: -1}).skip(10).limit(5)");
        assert_eq!(t, Target::Current);
        assert_eq!(c, "users");
        assert_eq!(
            op,
            CollOp::Find(Box::new(Find {
                filter: doc! {"a": 1},
                projection: Some(doc! {"b": 1}),
                sort: Some(doc! {"c": -1}),
                skip: Some(10),
                limit: Some(5),
                ..Find::default()
            }))
        );
        let (_, _, op) = coll("db.users.find().projection({x: 0}).count()");
        let CollOp::Find(f) = op else { panic!() };
        assert!(f.count);
        assert_eq!(f.projection, Some(doc! {"x": 0}));
    }

    #[test]
    fn collection_forms() {
        assert_eq!(coll("db.getCollection('a b').find()").1, "a b");
        assert_eq!(coll("db['a b'].find()").1, "a b");
        assert_eq!(coll("db.system.profile.find()").1, "system.profile");
        let (t, c, _) = coll("db.getSiblingDB('shop').getCollection('orders').find({})");
        assert_eq!((t, c.as_str()), (Target::Named("shop".into()), "orders"));
        let (t, c, _) = coll("db.getSiblingDB('shop').orders.countDocuments()");
        assert_eq!((t, c.as_str()), (Target::Named("shop".into()), "orders"));
    }

    #[test]
    fn database_methods() {
        assert_eq!(one("db.stats()"), Command::Db(Target::Current, DbOp::Stats));
        assert_eq!(one("db.runCommand({ping: 1})"), Command::Db(Target::Current, DbOp::RunCommand(doc! {"ping": 1})));
        assert_eq!(one("db.runCommand('ping')"), Command::Db(Target::Current, DbOp::RunCommand(doc! {"ping": 1})));
        assert_eq!(one("{buildInfo: 1}"), Command::Db(Target::Current, DbOp::RunCommand(doc! {"buildInfo": 1})));
        assert_eq!(
            one("db.getSiblingDB('x').getCollectionNames()"),
            Command::Db(Target::Named("x".into()), DbOp::CollectionNames)
        );
        assert_eq!(
            one("db.createCollection('logs', {capped: true, size: 1024})"),
            Command::Db(Target::Current, DbOp::CreateCollection("logs".into(), doc! {"capped": true, "size": 1024}))
        );
        assert_eq!(one("show dbs"), Command::ShowDbs);
        assert_eq!(one("show collections"), Command::ShowCollections);
        assert_eq!(one("use shop"), Command::Use("shop".into()));
    }

    #[test]
    fn writes() {
        assert_eq!(coll("db.c.insertOne({a: 1})").2, CollOp::InsertOne(doc! {"a": 1}));
        assert_eq!(coll("db.c.insertMany([{a: 1}, {a: 2}])").2, CollOp::InsertMany(vec![doc! {"a": 1}, doc! {"a": 2}]));
        assert_eq!(coll("db.c.insert([{a: 1}])").2, CollOp::InsertMany(vec![doc! {"a": 1}]));
        assert_eq!(
            coll("db.c.updateMany({a: 1}, {$set: {b: 2}}, {upsert: true})").2,
            CollOp::Update {
                filter: doc! {"a": 1},
                update: Update::Document(doc! {"$set": {"b": 2}}),
                many: true,
                options: doc! {"upsert": true}
            }
        );
        assert!(matches!(
            coll("db.c.updateOne({}, [{$set: {b: 1}}])").2,
            CollOp::Update { update: Update::Pipeline(_), many: false, .. }
        ));
        assert_eq!(coll("db.c.deleteMany({})").2, CollOp::Delete { filter: doc! {}, many: true });
        assert_eq!(coll("db.c.dropIndex('a_1')").2, CollOp::DropIndex(Bson::String("a_1".into())));
        assert_eq!(coll("db.c.sampleFields()").2, CollOp::SampleFields(100));
    }

    #[test]
    fn aggregate_forms() {
        let (_, _, op) = coll("db.c.aggregate([{$match: {a: 1}}, {$limit: 2}], {allowDiskUse: true}).limit(1)");
        assert_eq!(
            op,
            CollOp::Aggregate {
                pipeline: vec![doc! {"$match": {"a": 1}}, doc! {"$limit": 2}],
                options: doc! {"allowDiskUse": true},
                limit: Some(1)
            }
        );
        // The old variadic form.
        let (_, _, op) = coll("db.c.aggregate({$match: {}}, {$count: 'n'})");
        assert!(matches!(op, CollOp::Aggregate { pipeline, .. } if pipeline.len() == 2));
    }

    #[test]
    fn usage_errors() {
        assert!(err("db.c.find(1)").contains("must be a document"));
        assert!(err("db.c.find").contains("call a method"));
        assert!(err("db.c.frob()").contains("unknown collection method"));
        assert!(err("db.frob()").contains("unknown database method"));
        assert!(err("db.c.find().frob()").contains("unknown cursor method"));
        assert!(err("db.c.find().limit('x')").contains("must be an integer"));
        assert!(err("db.c.insertMany({a: 1})").contains("array of documents"));
        assert!(err("db.c.updateOne({})").contains("update document"));
        assert!(err("db.c.distinct()").contains("must be a string"));
        assert!(err("db.c.findOne().limit(1)").contains("can't follow"));
        assert!(err("db.c.find().sort").contains("is a method"));
        assert!(err("db").contains("alone"));
        assert!(err("show users").contains("show dbs"));
        assert!(err("db.c.aggregate(5)").contains("pipeline"));
        assert!(err("db.runCommand(3)").contains("command document"));
    }
}
