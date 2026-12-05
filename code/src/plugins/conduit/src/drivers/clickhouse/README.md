# Conduit: ClickHouse driver

Conduit's ClickHouse driver, over ClickHouse's HTTP interface (`reqwest`,
TLS through rustls with the ring provider; no OpenSSL).

## URLs

```
clickhouse://user:password@host:8123/dbname
clickhouses://user:password@host/dbname        HTTPS on 8443
clickhouse+https://…                           the same
clickhouse://host?secure=true&max_execution_time=30
```

| Parameter | Meaning | Default |
| --------- | ------- | ------- |
| `secure` (`ssl`) | HTTPS | `true` for `clickhouses`/`clickhouse+https` |
| `database` | the database, when not in the path | the user's default |
| `ca` (`sslrootcert`) | extra CA certificates (PEM) | the Mozilla roots |
| `user`, `password` | when not in the URL itself | |
| anything else | a ClickHouse setting sent with every query (`max_execution_time`, `max_memory_usage`…) | |

User and password go in the `X-ClickHouse-User` / `X-ClickHouse-Key`
headers.

## Running statements

Each statement is one HTTP request. Statements share a server session
(`session_id`), so `SET`, `USE` and temporary tables carry from one statement
to the next. A session starts in the URL's database and is kept for 10 idle
minutes (the server's default when its `max_session_timeout` is lower);
after that a new one starts. A run that was stopped can hold the session for
a moment: the next statement waits for it (or, after a few seconds, starts a
new session and says so).

Rows are asked as `JSONCompactEachRowWithNamesAndTypes` and read as they
stream in; at the row limit the response is dropped, which stops the query,
and the table is marked truncated. 64-bit integers and decimals come as
strings, so nothing is rounded:

| Type | Value |
| ---- | ----- |
| `Int8` … `Int64`, `UInt8` … `UInt64` | integer |
| `Int128`, `Int256`, `UInt128`, `UInt256`, `Decimal*` | exact decimal (text) |
| `Float32`, `Float64`, `BFloat16` | float |
| `Bool` | boolean |
| `Array(T)`, `Tuple(…)` | arrays of their elements' values |
| `Map(K, V)` | key-value pairs |
| `JSON`, `Dynamic`, `Variant` | JSON |
| anything else (strings, dates, `UUID`, `Enum`, IPs) | text, as the server writes it |

`Nullable(…)` and `LowCardinality(…)` read as their inner type; columns show
the server's full type name. A statement with its own `FORMAT` clause gets
its output as text (highlighted as JSON for the JSON formats). Statements
without rows show `3 rows written` (from `X-ClickHouse-Summary`) or `OK`.
Server errors are shown as ClickHouse writes them (`Code: 60. DB::Exception:
…`), including one raised after rows had started to stream.

## Sidebar

```
analytics                 database (system ones last, marked "system")
└─ events                 MergeTree · 1200 rows
   └─ ts                  DateTime · primary key · DEFAULT now() · comment
```

| Node | `<CR>` | Actions |
| ---- | ------ | ------- |
| table, view | ``SELECT * FROM `db`.`t` LIMIT 100`` | Count rows, Describe, Indexes (sorting, primary, partition keys, skip indexes; tables), Parts (tables), DDL (`SHOW CREATE TABLE`) |
| column | ``SELECT `col` FROM `db`.`t` LIMIT 100`` | |

Sidebar and completion queries run outside the session, with their names
passed as query parameters.

## Completions

Databases, tables and views, columns (`events.ts DateTime`; the connection's
database first), then built-in functions; system databases' objects left
out, 5000 at most.
