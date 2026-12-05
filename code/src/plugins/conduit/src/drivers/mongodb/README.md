# Conduit: MongoDB driver

Conduit's MongoDB driver, on the official `mongodb` crate (tokio, TLS
through rustls with the ring provider; no OpenSSL). There is no JavaScript
engine: a mongosh-like subset is parsed here.

## URLs

```
mongodb://user:password@host:27017/dbname?authSource=admin
mongodb+srv://user:password@cluster0.example.net/dbname
mongodb://h1:27017,h2:27017/?replicaSet=rs0&tls=true
```

The URL goes to the driver's own parser as is, so every MongoDB connection
option works (`authSource`, `replicaSet`, `tls`, `tlsCAFile`,
`readPreference`, `serverSelectionTimeoutMS`…). The path's database is the
current one at start (`test` without one). Connecting pings the deployment;
server selection and connect timeouts default to 10 s unless the URL sets
them.

## Input

Statements are separated by blank lines; one paragraph may hold several,
one per line or separated by `;` (a line starting with `.` continues the
chain above it).

```javascript
show dbs
show collections
use shop                                      // later statements run in shop

db.orders.find({status: 'paid', total: {$gt: 100}}, {items: 0})
  .sort({createdAt: -1}).skip(20).limit(10)
db.orders.find({}).count()
db.getCollection('order items').findOne({_id: ObjectId('65a1b2c3d4e5f60718293a4b')})
db.getSiblingDB('crm').contacts.countDocuments({})
db.orders.aggregate([{$group: {_id: '$status', n: {$sum: 1}}}])
db.orders.insertMany([{a: 1}, {a: 2}])
db.orders.updateMany({a: 1}, {$set: {b: 2}}, {upsert: true})
db.orders.createIndex({createdAt: -1}, {expireAfterSeconds: 3600})
db.runCommand({collStats: 'orders'})
{buildInfo: 1}                                // a document alone = runCommand
```

| Method | Shows |
| ------ | ----- |
| `find(filter?, projection?)` + `.sort` `.skip` `.limit` `.projection` `.hint` `.maxTimeMS` | a table |
| `find(…).count()`, `countDocuments`, `count`, `estimatedDocumentCount` | a one-cell `count` table |
| `findOne`, `findOneAndUpdate` / `Replace` / `Delete` | the document as JSON |
| `aggregate([…], options?)` + `.limit` | a table |
| `distinct(field, filter?)` | a one-column table |
| `insertOne`, `insertMany`, `insert` | `inserted 2` (`, _id: …` for one) |
| `updateOne`, `updateMany`, `replaceOne` | `matched 2, modified 2` (`, upserted _id: …`) |
| `deleteOne`, `deleteMany` | `deleted 3` |
| `createIndex(keys, options?)`, `dropIndex`, `getIndexes()` | a status, or the indexes as a table |
| `stats()` (`$collStats`), `drop()`, `sampleFields(n?)` | JSON, a status, a field / types / present table |
| `db.runCommand`, `db.adminCommand`, `db.stats()` | the reply as JSON; a cursor reply (`find`, `listCollections`) as a table |
| `db.getCollectionNames()`, `db.getName()`, `db.version()`, `db.createCollection`, `db.dropDatabase()` | a table, text or a status |

Method options are the driver's own (`upsert`, `arrayFilters`, `hint`,
`collation`, `allowDiskUse`, `maxTimeMS`, `returnDocument`…; mongosh's
`returnNewDocument: true` works too). `sampleFields` is Conduit's: field
paths and types seen in `$sample` documents.

Arguments are relaxed JSON with mongosh literals: unquoted and dotted keys,
single quotes, trailing commas, `//` and `/* */` comments, `ObjectId("…")`,
`ISODate("…")` / `new Date(…)` (time zone optional, UTC), `NumberLong`,
`NumberInt`, `NumberDecimal`, `UUID`, `Timestamp(t, i)`, `BinData(t, "…")`,
`RegExp` and `/regex/flags`, `MinKey`, `MaxKey`. Integers are int32 when
they fit (as mongosh stores them). Variables and expressions are rejected
with the position of the problem.

## Results

Documents become rows: one column per top-level field, in first-seen order
with `_id` first. Nested documents and arrays are JSON cells, ObjectIds hex,
dates ISO-8601, UUIDs text, `Decimal128` exact. Single documents and
command replies are relaxed Extended JSON (`{"$oid": …}`, `{"$date": …}`).
At the row limit the cursor is dropped (killed on the server) and the table
marked truncated; `find` asks the server for one more than the limit.
Server errors keep their name and code (`CommandNotFound (59): …`).

## Sidebar

```
shop                      database · size on disk
└─ orders                 collection · ~1200 docs (views: "view")
   ├─ Indexes
   │  └─ createdAt_-1     {"createdAt":-1} ttl 3600s
   └─ Fields              from 100 sampled documents
      └─ items.sku        string | null
```

| Node | `<CR>` | Actions |
| ---- | ------ | ------- |
| database | | Collections, Stats |
| collection | `db.getSiblingDB("shop").getCollection("orders").find({}).limit(50)` | Count, Indexes, Stats, Sample fields |

Node queries name their database, so they run the same whatever `use`
made current. Collection counts are estimates, skipped above 200
collections.

## Completions

Methods (with their syntax), cursor methods, literal constructors, query and
update operators and stages, database names, collection names (50
databases at most), and field paths sampled from the current database's
collections; 5000 at most.
