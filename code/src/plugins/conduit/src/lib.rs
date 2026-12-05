//! Conduit: databases, key-value stores and message brokers from Neovim,
//! like vim-dadbod, with native drivers (no client CLIs needed).
//!
//! - `:DB` as in vim-dadbod: run statements, a range, a file or the query
//!   buffer on a connection (a name or a URL); `b:db` / `g:db` pick the
//!   connection a buffer uses
//! - Query buffers per connection: `<CR>` runs the statement under the
//!   cursor (or the selection), with completion from the server (omnifunc
//!   and a blink.cmp source)
//! - The results window: boxed tables, statuses, notices, live broker
//!   messages; the full value of a cell, rerun, stop, export to CSV/JSON
//! - The manager (`:Conduit`, like `:Abspm`): connections with their state,
//!   type and source — test, connect, add / edit (DBeaver-style settings:
//!   host, port, database, user, password, properties, or a URL),
//!   duplicate, delete —, the drivers, and this session's runs
//! - The workspace (a connection's own window, like a database GUI's): its
//!   objects on the left, the selected one's actions as buttons, its data
//!   in a filterable grid with the selected row in full, its structure, a
//!   query editor and the server's info — all clickable
//! - The sidebar (`:Conduit sidebar`): connections and what their servers hold
//!   (schemas, tables, columns; keys; topics, consumer groups; queues;
//!   streams…), each node with queries to run
//! - Connections from the config, `g:dbs`, saved ones (`:Conduit add`) and
//!   `$DATABASE_URL`
//! - Drivers (cargo features): SQLite, PostgreSQL, MySQL/MariaDB, SQL
//!   Server, ClickHouse, DuckDB (opt-in), Cassandra/ScyllaDB, MongoDB,
//!   Elasticsearch/OpenSearch, Redis (cluster, sentinel), Kafka, NATS
//!   (JetStream), RabbitMQ (AMQP), MQTT
//! - [`setup`] with a [`Config`]; from Lua, `require("conduit").setup({ .. })`
//!
//! The driver interface is [`core`] (no Neovim in it); each driver is a
//! module of [`drivers`], built when its cargo feature is on.

mod buffer;
mod complete;
mod config;
mod connections;
pub mod core;
pub mod drivers;
mod export;
mod form;
mod grid;
mod guard;
mod hl;
mod manager;
mod pool;
mod probe;
mod prompt;
mod query;
mod results;
mod run;
mod runtime;
mod settings;
mod setup;
mod sidebar;
mod state;
mod viewer;
mod workspace;

pub use config::{Config, ConnType, Connection, QueryKeys, ResultKeys, Results, Side, Sidebar, SidebarKeys};
pub use manager::{open as open_manager, toggle as toggle_manager};
pub use results::{FILETYPE as RESULTS_FILETYPE, rerun, stop as cancel, toggle as toggle_results};
pub use setup::{config, setup};
pub use sidebar::{FILETYPE as SIDEBAR_FILETYPE, close, connect, open, toggle};
pub use workspace::{close as close_workspace, open_named as open_workspace};
