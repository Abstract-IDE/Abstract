//! How Conduit knows this driver: [`DRIVER`].

use crate::core::{DriverInfo, Kind, StatementStyle};

use crate::drivers::mongodb::client;

/// MongoDB: `mongodb://` and `mongodb+srv://` URLs, as the official driver
/// takes them.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "MongoDB",
    schemes: &["mongodb", "mongodb+srv"],
    kind: Kind::Document,
    filetype: "javascript",
    statements: StatementStyle::Paragraph,
    example: "mongodb://user:pass@localhost:27017/app?authSource=admin",
    help: HELP,
    connect: client::connect,
};

const HELP: &str = "\
MongoDB: a mongosh-like subset. Statements are separated by blank lines; one paragraph may hold several, one per line or separated by `;`.
show dbs                                   databases and their size
show collections                           collections of the current database
use <db>                                   make <db> current (for later statements on this connection)
db.<coll>.find(filter?, projection?)       documents as a table; chain .sort({f: 1}) .skip(n) .limit(n) .projection({…}) .hint(…) .maxTimeMS(n) .count()
db.<coll>.findOne(filter?, projection?)    one document as JSON
db.<coll>.aggregate([stage, …], options?)  pipeline results as a table; chain .limit(n)
db.<coll>.countDocuments(filter?, {limit?, skip?}?)
db.<coll>.estimatedDocumentCount()
db.<coll>.distinct(\"field\", filter?)
db.<coll>.insertOne({…})                   also insertMany([{…}, …]), insert(…)
db.<coll>.updateOne(filter, update | [pipeline], {upsert?, arrayFilters?, hint?}?)   also updateMany
db.<coll>.replaceOne(filter, replacement, {upsert?}?)
db.<coll>.deleteOne(filter)                also deleteMany(filter)
db.<coll>.findOneAndUpdate(filter, update, {returnDocument?: \"after\", upsert?, projection?, sort?}?)   also findOneAndReplace, findOneAndDelete
db.<coll>.createIndex({f: 1}, {name?, unique?, sparse?, expireAfterSeconds?, partialFilterExpression?}?)
db.<coll>.getIndexes()                     also dropIndex(\"name\" | {f: 1})
db.<coll>.stats()                          storage stats ($collStats)
db.<coll>.sampleFields(n?)                 Conduit: field names and types seen in n sampled documents (default 100)
db.<coll>.drop()
db.getCollection(\"name\").…               a collection whose name isn't an identifier (also db[\"name\"].…)
db.getSiblingDB(\"db\").…                  another database, without `use`
db.runCommand({…})                         any database command (cursor replies show as a table)
{ping: 1}                                  a document on its own runs as db.runCommand
db.adminCommand({…})                       a command on admin
db.stats()   db.getCollectionNames()   db.getName()   db.version()
db.createCollection(\"name\", options?)    db.dropDatabase()
Literals: relaxed JSON (unquoted or dotted keys, 'single quotes', trailing commas, // and /* */ comments),
  ObjectId(\"…\"), ISODate(\"…\"), new Date(…), NumberLong(…), NumberInt(…), NumberDecimal(\"…\"), UUID(\"…\"),
  Timestamp(t, i), BinData(subtype, \"base64\"), RegExp(\"…\", \"i\"), /regex/i, MinKey, MaxKey, true, false, null
No JavaScript: variables, functions and expressions are not evaluated.";
