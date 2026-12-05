# Conduit: Cassandra / ScyllaDB driver

Conduit's Apache Cassandra and ScyllaDB driver, on the pure-Rust `scylla`
crate (TLS through rustls with the ring provider; no OpenSSL).

## URLs

```
cassandra://user:password@h1:9042,h2:9042/keyspace
scylla://localhost/keyspace?consistency=local_quorum&local_dc=dc1
cassandra://host?tls=true&ca=/etc/cassandra/ca.pem
```

Schemes: `cassandra`, `scylla`, `scylladb`, `cql`. Every host is a contact
point (port 9042 by default); the path's keyspace is used at start.

| Parameter | Meaning | Default |
| --------- | ------- | ------- |
| `consistency` | `any`, `one`, `two`, `three`, `quorum`, `all`, `local_quorum`, `each_quorum`, `local_one`, `serial`, `local_serial` | the driver's (`LOCAL_QUORUM`) |
| `local_dc` (`datacenter`, `dc`) | prefer this datacenter's nodes | |
| `tls` (`ssl`) | TLS with the Mozilla roots | `false` |
| `ca` (`sslrootcert`) | trust this PEM file's CAs instead (implies TLS) | |
| `tls_insecure` | TLS without certificate checks (implies TLS) | `false` |
| `timeout` | seconds per request (connecting: 10 at most) | 30 |

The driver connects to nodes by IP, so a certificate without IP SANs needs
`tls_insecure`.

## Running statements

CQL statements end at `;`. A `SELECT` is fetched page by page (pages of up
to 1000 rows) until the row limit, then the table is marked truncated.
`USE ks` changes the keyspace for later statements on the connection.
Statements without rows show `INSERT OK`, `CREATE TABLE OK`,
`now using keyspace shop`; server warnings show as notices. Server errors
keep their CQL error name and code (`… (SyntaxError, 0x2000)`); a lost
connection is a connection error.

| Type | Value |
| ---- | ----- |
| `tinyint`, `smallint`, `int`, `bigint`, `counter` | integer |
| `varint` | integer, or exact decimal text past 64 bits |
| `decimal` | exact decimal text |
| `float`, `double` | float |
| `boolean` | boolean |
| `timestamp`, `date`, `time` | ISO-8601 text (`2024-01-31T12:00:00.123Z`) |
| `duration` | CQL text (`1h30m`) |
| `uuid`, `timeuuid`, `inet`, `text`, `ascii` | text |
| `blob` | bytes |
| `list`, `set`, `vector`, `tuple` | arrays |
| `map` | key-value pairs; a UDT: field name → value |

Columns carry their CQL type (`map<text, frozen<list<int>>>`).

`DESCRIBE` is answered here from `system_schema` (as cqlsh does), so it
works on every server version:

```sql
DESCRIBE KEYSPACES;
DESCRIBE TABLES;                  -- the current keyspace's (all user keyspaces without one)
DESCRIBE KEYSPACE shop;           -- CREATE KEYSPACE, types, tables, indexes, views
DESCRIBE TABLE shop.orders;       -- or DESCRIBE orders: key, clustering order, main options, indexes
DESCRIBE TYPE shop.address;
```

## Sidebar

```
shop                      keyspace · SimpleStrategy rf=1
├─ Tables
│  └─ orders
│     ├─ Columns
│     │  └─ id            uuid · partition key 1
│     └─ Indexes
│        └─ by_status     status (composites)
├─ Materialized views
│  └─ orders_by_day       on orders → its columns
└─ Types
   └─ address             2 fields → name: type
System                    system_* keyspaces, same levels
```

| Node | `<CR>` | Actions |
| ---- | ------ | ------- |
| keyspace | | Describe, Tables |
| table | `SELECT * FROM "ks"."t" LIMIT 100` | Count (a full scan: slow on big tables), Describe, Indexes |
| view | `SELECT * FROM "ks"."v" LIMIT 100` | Count |
| type | | Describe |

## Completions

CQL keywords and types, keyspaces, tables (`system_schema`'s included, other
system tables left out) and the columns of user tables; 5000 at most.
