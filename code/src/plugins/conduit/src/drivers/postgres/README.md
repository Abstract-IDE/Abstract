# PostgreSQL driver

Conduit's PostgreSQL driver, on `tokio-postgres` with TLS through rustls
(ring provider; no OpenSSL).

## URLs

```
postgres://user:password@host:5432/dbname?sslmode=prefer
postgresql://…                       the same
postgres://user@h1,h2:5433/db        several hosts, tried in order
postgres://user@/db?host=/run/postgresql   a Unix socket directory
cockroach://root@host:26257/defaultdb      (cockroachdb:// too)
redshift://user@cluster:5439/dev
```

| Parameter          | Meaning                                   | Default |
| ------------------ | ----------------------------------------- | ------- |
| `sslmode`          | `disable`, `allow`/`prefer`, `require`, `verify-ca`, `verify-full` | `prefer` |
| `sslrootcert`      | CA certificates (PEM) for `verify-*`      | the Mozilla roots |
| `application_name` | shown in `pg_stat_activity`               | `conduit` |
| `connect_timeout`  | seconds                                   | `10` |
| `options`          | server options (`-c search_path=app`)     | |
| `host`, `port`, `user`, `password`, `dbname` | when not in the URL itself | |

What the URL leaves out comes from libpq's variables: `PGHOST`, `PGPORT`,
`PGUSER`, `PGPASSWORD`, `PGDATABASE`, `PGSSLMODE`, `PGSSLROOTCERT`,
`PGAPPNAME`, `PGCONNECT_TIMEOUT`, `PGOPTIONS`; then `localhost`, port 5432
(26257 for CockroachDB, 5439 for Redshift) and `$USER` (`root` for
CockroachDB).

TLS like libpq: `prefer` and `require` encrypt without checking the
certificate (`require` with `sslrootcert` checks the chain, as libpq does);
`verify-ca` checks the chain, `verify-full` the chain and the host name.
Client certificates (`sslcert`/`sslkey`) are not supported.

## Running statements

One statement per call, through the simple query protocol, so values arrive
in the server's own format (`DateStyle`, `IntervalStyle`, the session time
zone). The statement is described first (Parse/Describe) for its column
types, which name the columns (`int4`, `text[]`, an enum's own name; the
server describes a domain as its base type)
and type the values:

| Type | Value |
| ---- | ----- |
| `int2`, `int4`, `int8`, `oid` | integer |
| `float4`, `float8` (`NaN`, `Infinity` too) | float |
| `numeric` | exact decimal (text) |
| `bool` | boolean |
| `bytea` | bytes |
| `json`, `jsonb` | JSON |
| arrays (any dimension) | arrays of their element's values |
| anything else (dates, times, intervals, `uuid`, `inet`, `money`, enums…) | text, as the server prints it |

Statements without rows show the server's command tag: `INSERT 0 3`,
`UPDATE 2`, `CREATE TABLE`, `BEGIN`. Notices (`RAISE NOTICE`, "does not
exist, skipping") and `NOTIFY`s on `LISTEN`ed channels arrive with the
statement that was running. `EXPLAIN` output is shown as text.
`COPY … TO STDOUT` returns its data as text (up to the row limit, in lines);
`COPY … FROM STDIN` is refused (there's no data to send). A string with
several statements still runs (its results untyped).

Errors carry the SQLSTATE, the line the error points at with a caret, and the
server's detail, hint and context:

```
ERROR 42P01: relation "nope" does not exist
LINE 2: FROM nope
             ^
```

### Stopping

A result past the row limit is cut there (marked truncated). If the server
is still sending after a quarter second, a cancel request stops it, so
`SELECT * FROM huge` doesn't stream the whole table; inside a transaction
block (tracked from `BEGIN`/`COMMIT`/`ROLLBACK`) the rest is read and
dropped instead, since a cancel would abort the transaction. Stopping a run
sends a cancel request too. Calls take turns on the connection, so a cancel
can only hit the statement it was meant for.

## Sidebar

```
public                         schemas (the current one marked "default")
  Tables / Views / Materialized views / Functions / Sequences
    users                      ~1.2k rows (planner estimate), partitioned, foreign
      Columns                  id  integer PK default nextval(…), email  text not null
      Indexes                  users_email  unique btree (email)
      Constraints              users_team_fkey  FOREIGN KEY (team) REFERENCES teams(id)
      Triggers                 audit  AFTER INSERT OR UPDATE
System                         pg_catalog, information_schema, browsed the same way
Databases                      the server's databases, the current one marked, with sizes
PostgreSQL 18.1                the server's version
```

`pg_toast` and temporary schemas are hidden; empty folders too (Tables and
Columns always show).

`<CR>` on a table or view runs `SELECT * FROM schema.name LIMIT 100`. Actions:
Count rows, Columns, Indexes (tables and materialized views), Constraints and
Size (tables), DDL. DDL rebuilds a table's `CREATE TABLE` (columns with
identity, generated and default expressions, constraints, partition key) with
its other indexes, triggers and comment; views and materialized views use
`pg_get_viewdef`. Functions open `pg_get_functiondef`; indexes, constraints
and triggers open their definitions. Nothing in the tree changes data.

Completions (at most 5000): schemas, tables and views (qualified when their
schema isn't on the search path), functions, then columns
(`table.column type` beside each). System schemas are left out.

## Tested

Against PostgreSQL 18.7 (`tests/postgres.rs` with `CONDUIT_TEST_POSTGRES_URL`;
TLS modes with `CONDUIT_TEST_POSTGRES_CA` and a CA-signed server certificate:
`disable`, `prefer`, `require`, `verify-ca`, `verify-full`). CockroachDB and Redshift speak
the same protocol and are accepted, but untested: the sidebar's catalog
queries use PostgreSQL 12+ catalogs and may not all work there.
