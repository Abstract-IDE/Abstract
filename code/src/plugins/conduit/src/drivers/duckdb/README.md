# DuckDB driver

Conduit's DuckDB driver, on the `duckdb` crate with DuckDB compiled in
(`bundled`, C++; the JSON and Parquet extensions linked in). The plugin
builds it only behind its opt-in cargo feature: it is a long compile.

## URLs

| URL                          | Opens                                     |
| ---------------------------- | ----------------------------------------- |
| `duckdb:data.duckdb`         | relative to Neovim's working directory    |
| `duckdb:/abs/data.duckdb`    | an absolute path (`duckdb:///abs/…` too)  |
| `duckdb://rel/data.duckdb`   | `rel/data.duckdb` (relative)              |
| `duckdb:~/data.duckdb`       | under `$HOME`                             |
| `duckdb::memory:`            | a new in-memory database                  |

| Parameter      | Values                                     | Default |
| -------------- | ------------------------------------------ | ------- |
| `mode`         | `ro`, `rw`, `rwc` (like the SQLite driver) | `rw` |
| `threads`      | DuckDB's worker threads                    | one per core |
| `memory_limit` | DuckDB's `max_memory` (`4GB`, `80%`)       | DuckDB's |

A missing file is an error unless `mode=rwc`. `mode=ro` lets other processes
open the same file read-only at the same time (DuckDB locks a file opened
read-write). Unknown parameters are errors.

## Running statements

One statement per call (the plugin splits on `;`). Results stream as Arrow
batches and stop at the row limit, so `SELECT * FROM 'big.parquet'` doesn't
read the whole file; the table is then marked truncated. Columns are headed
by DuckDB's type names (`INTEGER`, `DECIMAL(10,2)`, `VARCHAR[]`,
`STRUCT(a INTEGER)`, `JSON`).

| Type | Value |
| ---- | ----- |
| integers (signed, unsigned) | integer |
| `FLOAT`, `DOUBLE` | float |
| `DECIMAL`, `HUGEINT` | exact decimal (text) |
| `BOOLEAN` | boolean |
| `VARCHAR` | text; `JSON` columns parsed as JSON |
| `BLOB` | bytes |
| lists and arrays | arrays |
| structs, maps | key-value pairs |
| `INTERVAL` | text: `1 year 2 months 3 days 04:05:06` |
| dates, times, timestamps, `UUID`, enums, unions… | text (`2024-01-02 03:04:05`) |

`INSERT`/`UPDATE`/`DELETE` report `N rows affected`; other statements without
rows their command (`CREATE TABLE`, `ATTACH`). `EXPLAIN` shows its plan as
text. Stopping a run interrupts the query (`duckdb_interrupt`).

## Sidebar

```
main                         the current database's schemas
  Tables / Views             (Views when there are any)
    events                   ~12000 rows (DuckDB's estimate)
      Columns                id  INTEGER PK, name  VARCHAR not null default 'x'
      Indexes                events_name  unique (name)
      Constraints
lake                         other attached databases, each with its schemas
```

`<CR>` on a table or view runs `SELECT * FROM <name> LIMIT 100` (qualified
only as far as needed). Actions: Count rows, Columns (`DESCRIBE`), Summarize
(`SUMMARIZE`, which scans the table), Indexes and Constraints (tables), DDL
(the `CREATE` statement DuckDB keeps, shown as SQL). Indexes open their
`CREATE INDEX`. Nothing in the tree changes data.

Completions (at most 5000): schemas, tables and views of every attached
database, their columns (`table.column TYPE` beside each), then function and
macro names.
