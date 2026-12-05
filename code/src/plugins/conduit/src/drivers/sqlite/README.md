# SQLite driver

Conduit's SQLite driver, on `rusqlite` with SQLite compiled in (no system
library needed).

## URLs

| URL                        | Opens                                        |
| -------------------------- | -------------------------------------------- |
| `sqlite:app.db`            | `app.db`, relative to Neovim's working directory |
| `sqlite:/abs/app.db`       | an absolute path                             |
| `sqlite:///abs/app.db`     | the same                                     |
| `sqlite://data/app.db`     | `data/app.db` (relative)                     |
| `sqlite:~/app.db`          | under `$HOME`                                |
| `sqlite::memory:`          | a new in-memory database                     |

`sqlite3:` works too. Parameters:

| Parameter       | Values                 | Default |
| --------------- | ---------------------- | ------- |
| `mode`          | `ro`, `rw`, `rwc`, `memory` | `rw` |
| `busy_timeout`  | milliseconds to wait for another process's lock | `5000` |
| `foreign_keys`  | `on` / `off`           | SQLite's (off) |

A missing file is an error unless `mode=rwc`: a mistyped path never creates
an empty database silently. Unknown parameters are errors.

## Running statements

One statement per call (the plugin splits on `;`). Rows come back as a table
headed by each column's declared type; expression columns have none. Values
follow SQLite's storage classes, read with the declared type: `0`/`1` in a
`BOOLEAN` column are booleans, an object or array in a `JSON` column is JSON,
blobs are bytes. `INSERT`/`UPDATE`/`DELETE`/`REPLACE` report `N rows
affected`; other statements their command (`CREATE TABLE`, `BEGIN`).

Results stop at the row limit (the table is marked truncated). Stopping a run
interrupts the statement (`sqlite3_interrupt`), so the connection is free for
the next one at once.

## Sidebar

```
Tables / Views / Indexes / Triggers      (main; empty folders hidden, Tables always shown)
  users
    Columns        id  INTEGER PK, name  TEXT not null default 'x'
    Indexes        users_email  (email) unique
    Foreign keys   (team_id)  → teams (id)
    Triggers
aux                                      (each attached database, temp when used)
  Tables / Views / …
```

`<CR>` on a table or view runs `SELECT * FROM <name> LIMIT 100`. Its actions:
Count rows, Columns (`pragma_table_xinfo`), Indexes, Foreign keys (tables)
and DDL (its `CREATE` statement with its indexes' and triggers', shown as
SQL). An index opens its columns (`pragma_index_xinfo`) and has a DDL action;
a trigger opens its `CREATE TRIGGER`. Nothing in the tree changes data.

Completions: attached databases, tables, views, their columns (`table.column
TYPE` beside each) and SQL functions (`pragma_function_list`), at most 5000.

## Limits

- The SQL splitter keeps a `CREATE TRIGGER … BEGIN …; END` body whole; other
  statements with `;` inside them outside quotes, comments and `$$` bodies
  can be sent unsplit with `:DB!`.
- The row limit applies to one statement's result; `PRAGMA`s returning rows
  are tables like any query.
