# Conduit

Databases, key-value stores and message brokers from Neovim, in the spirit of
[vim-dadbod](https://github.com/tpope/vim-dadbod) — but with **native
drivers** built into the plugin, so no `psql`, `mysql`, `redis-cli` or `kcat`
is needed, and results come back as real rows: boxed tables with column
types, a sidebar of what each server holds, and completion from the server.

Built on ab-nui (`wp_ui`). `:Conduit` (`;c` in Abstract) opens the
[manager](#the-manager), like `:Abspm` for plugins. Drivers run on a tokio runtime of Conduit's own
(started on first use); their results reach Neovim through a channel polled
on the main loop, so a slow query or a live subscription never blocks the
editor.

## Drivers

Each driver is a module of this crate behind a cargo feature of the same
name. All are on by default except `duckdb` (it compiles DuckDB's C++
sources: minutes, and tens of MB).

| Feature         | Servers                                   | URL schemes                                         | Query buffers        |
| --------------- | ----------------------------------------- | --------------------------------------------------- | -------------------- |
| `sqlite`        | SQLite                                    | `sqlite:`                                           | SQL                  |
| `postgres`      | PostgreSQL (CockroachDB, Redshift…)       | `postgres:` `postgresql:`                           | SQL                  |
| `mysql`         | MySQL, MariaDB                            | `mysql:` `mariadb:`                                 | SQL                  |
| `mssql`         | Microsoft SQL Server                      | `sqlserver:` `mssql:`                               | SQL                  |
| `clickhouse`    | ClickHouse (HTTP interface)               | `clickhouse:`                                       | SQL                  |
| `duckdb`        | DuckDB                                    | `duckdb:`                                           | SQL                  |
| `cassandra`     | Apache Cassandra, ScyllaDB                | `cassandra:` `scylla:`                              | CQL                  |
| `mongodb`       | MongoDB                                   | `mongodb:` `mongodb+srv:`                           | mongosh-like calls   |
| `elasticsearch` | Elasticsearch, OpenSearch                 | `elasticsearch:` `opensearch:` …                    | Dev Tools console    |
| `redis`         | Redis, Redis Cluster, Sentinel (Valkey)   | `redis:` `rediss:` `redis+cluster:` `redis+sentinel:` | Redis commands     |
| `kafka`         | Apache Kafka, Redpanda                    | `kafka:` …                                          | Conduit commands     |
| `nats`          | NATS, JetStream (streams, KV)             | `nats:` …                                           | Conduit commands     |
| `amqp`          | RabbitMQ (AMQP 0-9-1 + management API)    | `amqp:` `amqps:`                                    | Conduit commands     |
| `mqtt`          | MQTT brokers (Mosquitto, EMQX…)           | `mqtt:` `mqtts:`                                    | Conduit commands     |

Each driver's URL parameters, command language, sidebar tree and limits are
in its own README under [`src/drivers/`](src/drivers/), and in Neovim with
`:Conduit help [scheme]` (the current buffer's driver without one).
`:Conduit drivers` lists the drivers this build has.

The brokers share one command vocabulary: `publish`/`pub`, `subscribe`/`sub`
(also `consume`), `request`/`req`, with `--limit N`, `--follow`, `--from …`,
`--key K`, `--header k=v` and `--timeout 5s`. A live read (`--follow`) shows
messages as they arrive until it is stopped (`<C-c>`).

Abstract picks the drivers it ships in `editor/Cargo.toml`
(`wp_conduit = { workspace = true, features = [...] }`).

## The manager

`:Conduit` (`;c`) opens it over a faded editor (`backdrop`): three tabs
(`1` `2` `3`), the tab's keys in aligned columns, the selection's details
under the table (`J`/`K` scroll them).

```text
 Conduit  4 connections · 1 connected · 13 drivers
  1 Connections  │  2 Drivers  │  3 History
 connection  <CR> workspace · b query buffer · t test · c connect/disconnect · e edit · D duplicate · d delete · s sidebar · y copy URL · ? driver help
 all         a add · T test all · X disconnect all · 1/2/3 tabs · J/K scroll details · q close
 ─────────────────────────────────────────────────────────────────────────────
 connection   type         driver       state           source     URL
 prod         Production   PostgreSQL   ● connected     saved      postgres://app:***@db/app
 cache                     Redis        ✓ 2 ms          the config redis+cluster://h1:7000,h2:7001
 ─────────────────────────────────────────────────────────────────────────────
 prod  Production
 URL        postgres://app:***@db/app
 driver     PostgreSQL (postgres, postgresql, …)
 source     saved (e edits it, d deletes it)
 test       ✓ connected in 14 ms at 10:42:03 · 3 at the top of its tree
```

- **Connections**: every connection with its type, driver, state (connected,
  the last test, or its error) and source. `t` tests one on a fresh
  connection (connect and one round trip, timed), `T` all; `c` connects it
  into the shared pool or disconnects it; `<CR>` opens its query buffer;
  `<CR>` (or a double click) opens its [workspace](#the-workspace), `b`
  its query buffer; `s` shows it in the sidebar; `y` copies its URL as configured; `?` its
  driver's commands.
- **Drivers**: what this build has, their URL schemes and examples, and each
  one's command reference in the details; `<CR>`/`a` starts a connection
  with that driver.
- **History**: this session's runs (the last 50): when, where, what, the
  result and how long; the details show the run's output. `<CR>` shows it
  in the results window again, `r` runs it again, `e` puts its statements
  in the connection's query buffer.

### Connection settings

`a` (or `:Conduit add`, or `A` in the sidebar) opens the settings form,
like DBeaver's; `e` edits a saved connection (a connection from the config,
`g:dbs` or `$DATABASE_URL` gets an editable saved copy), `D` duplicates one.

```text
╭ Name ────────────────────────────────╮╭ Type ──────────────────────────────────╮
│ prod                                 ││ ▾ Production                           │
╰──────────────────────────────────────╯╰────────────────────────────────────────╯
╭ Driver (type to search) ─────────────╮╭ Connect by ────────────────────────────╮
│ ▾ PostgreSQL                         ││ ▾ Host and port                        │
╰──────────────────────────────────────╯╰────────────────────────────────────────╯
╭ Host ──────────────────────────────────────────────────────────╮╭ Port ───────╮
│ db.local                                                       ││ 5432        │
╰────────────────────────────────────────────────────────────────╯╰─────────────╯
╭ Database ────────────────────────────────────────────────────────────────────╮
│ app                                                                          │
╰──────────────────────────────────────────────────────────────────────────────╯
╭ User ─────────────────────────╮╭ Password ─────────────────────╮
│ app                           ││ ••••••                        │ [x] Save password
╰───────────────────────────────╯╰───────────────────────────────╯
╭ Driver properties ───────────────────────────────────────────────────────────╮
│ sslmode=require&application_name=nvim                                        │
╰──────────────────────────────────────────────────────────────────────────────╯
 URL  postgres://app:***@db.local:5432/app?sslmode=require  → PostgreSQL
 [ Test connection ]  [ Save ]  [ Cancel ]
```

Every field is a box with its label on the border; the focused one's
border lights up (`<Tab>` moves on, or click any field, dropdown, row or
button). Type, Driver and Connect by are dropdowns. Pasting (`<C-v>`, or the
terminal's paste) puts the text into the focused field. The form opens above the manager and
fades it; `<Esc>` or Cancel with unsaved changes asks before discarding
them ("Keep editing" is the default answer).

Questions (discard changes, delete a connection, run a write on a
production connection) come in a small dialog above everything: `y` / `n`,
or its buttons; "no" is focused, so a stray `<CR>` never does the risky
thing.


- **Driver** is a dropdown you can search: `<CR>` opens it, typing filters
  it, `<Down>`/`<Up>` or `<Tab>`/`<S-Tab>` move, `<CR>` picks. It sets the URL's scheme and the
  default port; file databases
  (SQLite, DuckDB) ask for a path instead of a server. Several hosts go in
  Host (`h1:7000,h2:7001`, for a cluster).
- **Connect by URL** shows the URL itself, to type or paste (`<C-v>` pastes
  in every field); switching back fills the fields from it. A URL with
  `$VAR`s stays a URL.
- **Save password** off: the password isn't stored; it is asked for once
  per session, the first time the connection is used.
- **Type** (DBeaver's connection types): the connection's name shows in its
  colour in the manager, the sidebar and the results; on a **Production**
  connection, statements that change data (SQL writes and DDL, Redis write
  commands, MongoDB writes, Elasticsearch `PUT`/`DELETE`/write `POST`s,
  broker publishes and admin commands) are confirmed before they run.
- **Test connection** connects with what is typed and reports the time, or
  the error. The URL line shows what will be saved (password hidden) and
  which driver takes it, as you type.

## The workspace

`<CR>` (or a double click) on a connection in the manager, or
`:Conduit workspace [name]`, opens its workspace: a window of its own, like
a database GUI's, for whichever driver it is.

```text
 prod  PRODUCTION  postgres://app:***@db/app  ● connected
╭ Objects ─────────────────╮  users  Table
│▾ Tables  2               │  [ ▶ Data ] [ ⟳ Refresh ] [ ✎ To Query ] │ [ Count rows ] [ Columns ] [ Indexes ] [ DDL ]
│  ▸ orders                │   Data  │  Structure  │  Query  │  Info
│  ▸ users                 │  users  ✓ 3 rows · 418 µs        Filter [ bob        ]  [ Export CSV ] [ JSON ]
│▸ Views                   │ id   name   email              score  bio
│                          │ 2    bob    bob@example.com    NULL   NULL
│                          │  ── row 1 of 1 ──
│                          │  id      2
│                          │  email   bob@example.com …
╰──────────────────────────╯
 Click or <Tab> through anything · double-click an object for its data · F5 refresh / run · <Esc> close
```

- **Objects**: what the server holds, as its driver lists it (schemas →
  tables → columns; databases → key groups → keys; topics → partitions;
  queues…), loaded as nodes open. Click a node to select it, click its
  arrow (or double-click) to open it.
- **The selected object**: its actions as buttons (▶ Data, Refresh, To
  Query — which puts its query in the editor —, then the driver's own:
  count, columns, indexes, DDL, `TTL`, describe…).
- **Data**: selecting an object with data loads it (after a moment's rest)
  into a grid: types styled (NULL, numbers, booleans), a filter keeping the
  rows that hold its text, the selected row in full below (every column,
  long values wrapped), Export CSV / JSON. Statements without rows show
  their statuses, notices or errors.
- **Structure**: what the object holds — its children and its folders'
  children (columns with their types and keys, indexes, foreign keys…).
- **Query**: an editor for statements (several, split the driver's way);
  ▶ Run or `F5` runs them, the result in Data; "Open in a query buffer"
  takes them to a real buffer.
- **Info**: the connection (name, type, driver, URL, source, state) and
  what the server says about itself.

Everything takes the mouse (nodes, buttons, tabs, rows, fields) and
`<Tab>` / `<S-Tab>` go through it all; `F5` refreshes (runs, in Query),
`<Esc>` closes.

## Connections

A connection is a name and a URL. Conduit lists, in this order (a name met
again later is skipped):

1. the config's `connections`;
2. `g:dbs` (vim-dadbod-ui's variable): `{ name = "url" }` or
   `{ { name = "..", url = ".." } }`;
3. connections saved from the manager or `:Conduit add` (in Abstract's
   shared SQLite file), with their type and whether their password is saved;
4. `$DATABASE_URL`, as `DATABASE_URL` (unless `database_url_env = false`).

Config and `g:dbs` entries take the same settings as a table:
`{ name = "prod", url = "postgres://…", type = "production", ask_password = true }`.

`$VAR` and `${VAR}` in a URL are expanded when it is used, so secrets can stay
in the environment: `postgres://app:${PGPASS}@db.local/app`. Saved
connections are stored as typed (unexpanded), in plain text, like
vim-dadbod-ui's.

Anywhere a connection is asked for, a URL works too
(`:DB redis://localhost/0 PING`).

## `:DB`

As in vim-dadbod:

| Command                              | Does                                                            |
| ------------------------------------ | --------------------------------------------------------------- |
| `:DB [conn] {statements}`            | run them on `conn`, else on the buffer's connection, else ask   |
| `:[range]DB [conn]`                  | run the lines in the range (`:%DB`, `:'<,'>DB`)                 |
| `:DB [conn] < file`                  | run a file                                                      |
| `:DB [conn]`                         | open the connection's query buffer                              |
| `:DB b:db = {conn}`                  | the buffer's connection (also `g:db`, `t:db`, `w:db`)           |
| `:DB! …`                             | send the input as one statement, unsplit                        |

`conn` is a connection's name or a URL. A buffer's connection is `b:db`, else
`t:db`, else `g:db` (each a name or a URL). With none, Conduit asks
(`vim.ui.select`, Seek's picker in Abstract) and remembers the answer in
`b:db`.

Input is split into statements the driver's way: SQL at `;` (outside
strings, comments and `$$` bodies), Redis/Kafka/NATS/AMQP/MQTT one command per
line (a trailing `\` continues it; `#` and `//` lines are comments),
MongoDB/Elasticsearch by blank lines. Statements run in order; the first
that fails stops the rest (`stop_on_error`).

## Query buffers

`:DB conn`, `e` in the sidebar or `:Conduit connect [name]` open the
connection's query buffer: a file per connection,
`stdpath("data")/conduit/queries/<name>.<ext>`, kept between sessions. Any
buffer with `b:db` (set by `:DB b:db = …`, by hand, or by a modeline) gets
the same keys:

| Key            | Mode   | Does                                   |
| -------------- | ------ | -------------------------------------- |
| `<CR>`         | normal | run the statement under the cursor     |
| `<CR>`         | visual | run the selection                      |
| `<leader><CR>` | normal | run every statement in the buffer      |
| `<C-c>`        | normal | stop the run                           |

The statement that runs flashes (`ConduitFlash`).

Completion comes from the server: tables, views, columns (with their types),
functions, keywords for SQL; commands and keys for Redis; topics and groups
for Kafka; and so on. It is fetched once per connection (again after
`:Conduit refresh`) and offered as `omnifunc` (`<C-x><C-o>`) and as a
blink.cmp source:

```lua
sources = {
    default = { "conduit", "lsp", "path", "snippets", "buffer" },
    providers = {
        conduit = { name = "Conduit", module = "conduit.blink" },
    },
},
```

(it is enabled only in buffers with a connection).

## The results window

A split at the bottom of the editor, showing the latest run (a new run stops
the one before it):

```text
 prod  postgres://app:***@db.local/app  done

 ❯ SELECT id, email, created_at FROM users
 ┌──────┬───────────────────┬─────────────────────┐
 │ id   │ email             │ created_at          │
 │ int4 │ text              │ timestamptz         │
 ├──────┼───────────────────┼─────────────────────┤
 │    1 │ alice@example.com │ 2026-01-04 10:12:00 │
 │    2 │ NULL              │ 2026-02-11 08:00:31 │
 └──────┴───────────────────┴─────────────────────┘
 2 rows · 3 ms

 ❯ UPDATE users SET active = true WHERE id = 2
 ✓ UPDATE 1
 1 ms
```

Long values are cut at `max_column_width` cells with `…`; newlines and tabs
show as `\n` and `\t`. Broker messages are a table too (time, source,
partition, offset, key, headers, payload — the columns some message fills),
growing at the bottom as they arrive (the newest `max_messages` are kept).

| Key           | Does                                                      |
| ------------- | --------------------------------------------------------- |
| `<CR>` / `K`  | the value under the cursor in full (JSON pretty-printed)  |
| `r`           | run the same statements again                             |
| `<C-c>`       | stop the run (a live subscription, a slow query)          |
| `q`           | close the window                                          |

`:Conduit export csv|json` opens the last run's tables in a new buffer.

## The sidebar

`:Conduit sidebar` (`;d` in Abstract) toggles it: every connection, and below each
what its driver lists, loaded one level at a time as you open nodes —
schemas → tables / views / functions → columns / indexes for SQL; databases →
key groups (split at `:`) → keys for Redis; topics → partitions, consumer
groups, brokers for Kafka; streams, KV buckets for NATS; queues and exchanges
for RabbitMQ; and so on. A `●` marks an open connection.

| Key                         | Does                                                  |
| --------------------------- | ----------------------------------------------------- |
| `<CR>` / `o` / double-click | open or close the node; on a leaf, run its query      |
| `s`                         | run the node's query (`SELECT * … LIMIT 100`, `show key`, `consume topic …`); on a connection, open its query buffer |
| `a`                         | the node's actions (count, describe, indexes, DDL…; edit in the query buffer; copy) |
| `e`                         | open the connection's query buffer                    |
| `A`                         | add a connection (the settings form)                  |
| `d`                         | delete a saved connection                             |
| `R`                         | load the node again                                   |
| `x`                         | disconnect                                            |
| `y`                         | copy the node's name (a connection's URL)             |
| `h`                         | close the parent node                                 |
| `q`                         | close the sidebar                                     |
| `?`                         | the keys                                              |

Node actions never change data (no DROP or DELETE); writes are yours to type.

## `:Conduit`

```text
:Conduit [manager]         the manager (;c in Abstract)
:Conduit workspace [name]  a connection's workspace (the buffer's, or one picked)
:Conduit sidebar           toggle the sidebar (;d); also open | close
:Conduit add [name url]    save a connection; the settings form without arguments
:Conduit delete name       delete a saved connection
:Conduit connect [name]    open a connection's query buffer
:Conduit results           toggle the results window (;D in Abstract)
:Conduit cancel | rerun
:Conduit export csv|json
:Conduit refresh           fetch completions and the tree again
:Conduit drivers           the drivers in this build
:Conduit help [scheme]     a driver's URL forms and commands
```

## Lua

```lua
local conduit = require("conduit")
conduit.manager()                      -- the manager
conduit.workspace("prod")              -- a connection's workspace
conduit.toggle()                       -- the sidebar (also open, close)
conduit.results()                      -- toggle the results window
conduit.run("SELECT 1", "prod")        -- statements on a connection (name or URL), else the buffer's
conduit.run_cursor()                   -- the statement under the cursor (also run_selection, run_all)
conduit.cancel()  conduit.rerun()
conduit.connect("prod")                -- open a query buffer
conduit.add("prod", "postgres://…")    -- save a connection
conduit.delete("prod")
conduit.connections()                  -- { { name, url (redacted), driver, origin } }
conduit.export("csv")
```

## Configuration

Every option, with its default:

```lua
require("conduit").setup({
    connections = {},          -- { name = "url" } or { { name = .., url = .., type = "production", ask_password = true } }
    max_rows = 1000,           -- rows a result keeps (more are not fetched)
    max_messages = 1000,       -- messages a live subscription keeps on screen
    timeout = false,           -- seconds before a statement is given up on
    stop_on_error = true,      -- stop a selection's statements at the first failure
    max_column_width = 48,     -- cells; longer values are cut with …
    database_url_env = true,   -- list $DATABASE_URL as a connection
    icons = true,              -- Nerd Font icons in the sidebar
    backdrop = false,          -- fade behind the manager and its forms: a blend percentage (Abstract: 25)
    sidebar = {
        side = "left",         -- or "right"
        width = 36,
        keys = {
            toggle = { "<CR>", "o", "<2-LeftMouse>" },
            run = "s", actions = "a", query = "e", add = "A", delete = "d",
            refresh = "R", disconnect = "x", yank = "y", collapse = "h",
            close = "q", help = "?",
        },
    },
    results = {
        height = 15,
        keys = { expand = { "<CR>", "K" }, rerun = "r", cancel = "<C-c>", close = "q" },
    },
    query_keys = { run = "<CR>", run_all = "<leader><CR>", cancel = "<C-c>" },
})
```

A key set to `false` is unmapped.

From Rust:

```rust
wp_conduit::setup(wp_conduit::Config {
    connections: vec![
        wp_conduit::Connection::new("local", "postgres://localhost/app"),
        wp_conduit::Connection::new("prod", "postgres://app@db/app").kind(wp_conduit::ConnType::Production),
    ],
    max_rows: 5000,
    ..Default::default()
});
```

## Highlights

Each links to a standard group by default (`:hi default link`), so a
colorscheme can restyle it:

| Group                   | Default link      | Used for                          |
| ----------------------- | ----------------- | --------------------------------- |
| `ConduitBorder`         | `FloatBorder`     | table borders                     |
| `ConduitHeader`         | `Title`           | column names, titles              |
| `ConduitType`           | `Comment`         | column types                      |
| `ConduitNull`           | `Comment`         | `NULL`                            |
| `ConduitNumber`         | `Number`          | numbers                           |
| `ConduitBoolean`        | `Boolean`         | booleans                          |
| `ConduitStatement`      | `Statement`       | the statement above its result    |
| `ConduitMeta`           | `Comment`         | row counts, times, the URL        |
| `ConduitOk`             | `DiagnosticOk`    | statuses, "done"                  |
| `ConduitError`          | `DiagnosticError` | errors                            |
| `ConduitNotice`         | `DiagnosticWarn`  | server notices, "stopped"         |
| `ConduitRunning`        | `DiagnosticInfo`  | "running…", "loading…"            |
| `ConduitConnection`     | `Directory`       | the connection's name             |
| `ConduitFlash`          | `IncSearch`       | the statement just run            |
| `ConduitTypeDevelopment`| `DiagnosticOk`    | development connections' names    |
| `ConduitTypeTest`       | `DiagnosticWarn`  | test connections' names           |
| `ConduitTypeProduction` | `DiagnosticError` | production connections' names     |
| `ConduitTreeConnection` | `Directory`       | sidebar: connections              |
| `ConduitTreeFolder`     | `Directory`       | sidebar: folders                  |
| `ConduitTreeIcon`       | `Special`         | sidebar: icons                    |
| `ConduitTreeDetail`     | `Comment`         | sidebar: types, counts            |
| `ConduitTreeOpen`       | `DiagnosticOk`    | sidebar: the open-connection mark |
| `ConduitTreeIndent`     | `NonText`         | sidebar: indent and arrows        |

## Layout of the code

```text
src/
  core/        the driver interface (no Neovim): Driver, DriverInfo, ConnUrl,
               Value, Output/Table/Message, Node, Completion, statement splitting
  drivers/     one module per driver (behind its feature), the registry, and
               broker/: the options and read loop NATS, RabbitMQ and MQTT share
  runtime.rs   the tokio runtime and the main-loop pump
  pool.rs      open connections, one per URL
  run.rs       a run: statements executed in order, and their events
  grid.rs      drawing a run (pure)
  results.rs   the results window
  sidebar.rs   the tree
  workspace.rs a connection's workspace (objects, data grid, structure, query, info)
  manager.rs   :Conduit, the manager; form.rs its settings form, settings.rs
               fields <-> URL, probe.rs testing a connection, guard.rs what
               a production connection confirms
  query.rs     :DB
  buffer.rs    query buffers and their keys
  complete.rs  omnifunc and the blink.cmp source
  connections.rs, config.rs, setup.rs, export.rs, prompt.rs, viewer.rs, hl.rs, state.rs
tests/         each driver's tests against a real server (gated on its
               feature and a CONDUIT_TEST_*_URL variable)
```
