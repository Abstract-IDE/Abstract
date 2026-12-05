//! Conduit's configuration: connections, limits, the sidebar, the results
//! window and keys. `require("conduit").setup({ .. })` applies a Lua table
//! over it ([`Config::apply`]).

use mlua::Table;
use wl_utils::opts::{Opts, set};

/// A connection declared in the config: a name and its URL (`$VAR`s in it
/// are expanded when it is used).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub name: String,
    pub url: String,
    /// What it is for (a production one asks before changing data).
    pub kind: ConnType,
    /// Ask for the password when it is first used in a session (the URL
    /// holds none).
    pub ask_password: bool,
}

impl Connection {
    pub fn new(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self { name: name.into(), url: url.into(), kind: ConnType::None, ask_password: false }
    }

    /// Of type `kind`.
    pub fn kind(mut self, kind: ConnType) -> Self {
        self.kind = kind;
        self
    }
}

/// What a connection is for, as DBeaver's connection types: shown in its
/// colour wherever the connection is; statements that change data on a
/// production one are confirmed first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConnType {
    #[default]
    None,
    Development,
    Test,
    Production,
}

impl ConnType {
    pub const ALL: [ConnType; 4] = [Self::None, Self::Development, Self::Test, Self::Production];

    /// `"dev"`/`"development"`, `"test"`, `"prod"`/`"production"`; anything
    /// else is none.
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "dev" | "development" => Self::Development,
            "test" | "testing" | "staging" => Self::Test,
            "prod" | "production" => Self::Production,
            _ => Self::None,
        }
    }

    /// What is stored (`""` for none).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Development => "development",
            Self::Test => "test",
            Self::Production => "production",
        }
    }

    /// Its name for people.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Development => "Development",
            Self::Test => "Test",
            Self::Production => "Production",
        }
    }
}

/// Which side of the editor the sidebar opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub struct Config {
    /// Connections always listed (before `g:dbs`, saved ones and
    /// `$DATABASE_URL`).
    pub connections: Vec<Connection>,
    /// The most rows a result keeps (more are not fetched).
    pub max_rows: usize,
    /// The most messages a live subscription keeps on screen (the oldest go).
    pub max_messages: usize,
    /// Give up on a statement after this many seconds (`None`: never; a live
    /// subscription runs until stopped).
    pub timeout_secs: Option<u64>,
    /// Stop running a selection's statements at the first that fails.
    pub stop_on_error: bool,
    /// The widest a column of a result table gets (cells); longer values
    /// are cut with `…` (`<CR>` on a cell shows all of it).
    pub max_column_width: usize,
    /// Show `$DATABASE_URL` as a connection when it is set.
    pub database_url_env: bool,
    pub sidebar: Sidebar,
    pub results: Results,
    /// Keys in query buffers (buffers with a connection).
    pub query_keys: QueryKeys,
    /// Nerd Font icons in the sidebar (else plain marks).
    pub icons: bool,
    /// Fade what is behind the manager and its forms (`None`: no fading).
    pub backdrop: Option<wp_ui::widget::Backdrop>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            connections: Vec::new(),
            max_rows: 1000,
            max_messages: 1000,
            timeout_secs: None,
            stop_on_error: true,
            max_column_width: 48,
            database_url_env: true,
            sidebar: Sidebar::default(),
            results: Results::default(),
            query_keys: QueryKeys::default(),
            icons: true,
            backdrop: None,
        }
    }
}

/// The connections tree.
#[derive(Clone, Debug)]
pub struct Sidebar {
    pub side: Side,
    pub width: u32,
    pub keys: SidebarKeys,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self { side: Side::Left, width: 36, keys: SidebarKeys::default() }
    }
}

/// The sidebar's keys (each action takes several; an empty list unmaps it).
#[derive(Clone, Debug)]
pub struct SidebarKeys {
    /// Open or close the node; on a node without children, run its query.
    pub toggle: Vec<String>,
    /// Run the node's query (even on a node with children).
    pub run: Vec<String>,
    /// The node's actions in a menu (count, describe, indexes…).
    pub actions: Vec<String>,
    /// Open the connection's query buffer.
    pub query: Vec<String>,
    /// Add (and save) a connection.
    pub add: Vec<String>,
    /// Delete a saved connection.
    pub delete: Vec<String>,
    /// Load the node's children again.
    pub refresh: Vec<String>,
    /// Close the node's connection.
    pub disconnect: Vec<String>,
    /// Copy the node's name (the URL, on a connection).
    pub yank: Vec<String>,
    /// Close the parent node.
    pub collapse: Vec<String>,
    pub close: Vec<String>,
    pub help: Vec<String>,
}

impl Default for SidebarKeys {
    fn default() -> Self {
        let k = |keys: &[&str]| keys.iter().map(|s| s.to_string()).collect();
        Self {
            toggle: k(&["<CR>", "o", "<2-LeftMouse>"]),
            run: k(&["s"]),
            actions: k(&["a"]),
            query: k(&["e"]),
            add: k(&["A"]),
            delete: k(&["d"]),
            refresh: k(&["R"]),
            disconnect: k(&["x"]),
            yank: k(&["y"]),
            collapse: k(&["h"]),
            close: k(&["q"]),
            help: k(&["?"]),
        }
    }
}

impl SidebarKeys {
    /// Each action, its keys and what it does (for the help window).
    pub fn describe(&self) -> Vec<(&[String], &'static str)> {
        vec![
            (&self.toggle, "open / close, or run a leaf's query"),
            (&self.run, "run the node's query"),
            (&self.actions, "the node's actions"),
            (&self.query, "open the connection's query buffer"),
            (&self.add, "add a connection"),
            (&self.delete, "delete a saved connection"),
            (&self.refresh, "load again"),
            (&self.disconnect, "disconnect"),
            (&self.yank, "copy the name (URL on a connection)"),
            (&self.collapse, "close the parent"),
            (&self.close, "close the sidebar"),
            (&self.help, "this help"),
        ]
    }
}

/// The results window (a split at the bottom).
#[derive(Clone, Debug)]
pub struct Results {
    /// Height in rows.
    pub height: u32,
    pub keys: ResultKeys,
}

impl Default for Results {
    fn default() -> Self {
        Self { height: 15, keys: ResultKeys::default() }
    }
}

/// The results window's keys.
#[derive(Clone, Debug)]
pub struct ResultKeys {
    /// Show the value under the cursor in full.
    pub expand: Vec<String>,
    /// Run the same statements again.
    pub rerun: Vec<String>,
    /// Stop the run (a live subscription, a slow query).
    pub cancel: Vec<String>,
    pub close: Vec<String>,
}

impl Default for ResultKeys {
    fn default() -> Self {
        let k = |keys: &[&str]| keys.iter().map(|s| s.to_string()).collect();
        Self { expand: k(&["<CR>", "K"]), rerun: k(&["r"]), cancel: k(&["<C-c>"]), close: k(&["q"]) }
    }
}

/// Keys in query buffers.
#[derive(Clone, Debug)]
pub struct QueryKeys {
    /// Normal mode: the statement under the cursor; visual mode: the
    /// selection.
    pub run: Vec<String>,
    /// Every statement in the buffer.
    pub run_all: Vec<String>,
    /// Stop the run.
    pub cancel: Vec<String>,
}

impl Default for QueryKeys {
    fn default() -> Self {
        let k = |keys: &[&str]| keys.iter().map(|s| s.to_string()).collect();
        Self { run: k(&["<CR>"]), run_all: k(&["<leader><CR>"]), cancel: k(&["<C-c>"]) }
    }
}

impl Config {
    /// Apply `require("conduit").setup({ .. })`'s table over this.
    pub fn apply(&mut self, opts: &Table) {
        if let Some(conns) = opts.table("connections") {
            self.connections = parse_connections(&conns);
        }
        set(&mut self.max_rows, opts.int("max_rows").map(|n| n.max(1) as usize));
        set(&mut self.max_messages, opts.int("max_messages").map(|n| n.max(1) as usize));
        match opts.get::<mlua::Value>("timeout") {
            Ok(mlua::Value::Boolean(false)) => self.timeout_secs = None,
            _ => set(&mut self.timeout_secs, opts.int("timeout").map(|n| (n > 0).then_some(n as u64))),
        }
        set(&mut self.stop_on_error, opts.bool("stop_on_error"));
        set(&mut self.max_column_width, opts.int("max_column_width").map(|n| n.max(4) as usize));
        set(&mut self.database_url_env, opts.bool("database_url_env"));
        set(&mut self.icons, opts.bool("icons"));
        // A blend percentage, or `false` for none.
        match opts.get::<mlua::Value>("backdrop") {
            Ok(mlua::Value::Boolean(false)) => self.backdrop = None,
            _ => set(
                &mut self.backdrop,
                opts.int("backdrop").map(|n| Some(wp_ui::widget::Backdrop { blend: n.clamp(0, 100) as u8 })),
            ),
        }
        if let Some(sb) = opts.table("sidebar") {
            set(&mut self.sidebar.side, sb.string("side").map(|s| if s == "right" { Side::Right } else { Side::Left }));
            set(&mut self.sidebar.width, sb.int("width").map(|n| n.max(10) as u32));
            if let Some(keys) = sb.table("keys") {
                let k = &mut self.sidebar.keys;
                for (name, slot) in [
                    ("toggle", &mut k.toggle),
                    ("run", &mut k.run),
                    ("actions", &mut k.actions),
                    ("query", &mut k.query),
                    ("add", &mut k.add),
                    ("delete", &mut k.delete),
                    ("refresh", &mut k.refresh),
                    ("disconnect", &mut k.disconnect),
                    ("yank", &mut k.yank),
                    ("collapse", &mut k.collapse),
                    ("close", &mut k.close),
                    ("help", &mut k.help),
                ] {
                    apply_keys(&keys, name, slot);
                }
            }
        }
        if let Some(res) = opts.table("results") {
            set(&mut self.results.height, res.int("height").map(|n| n.max(3) as u32));
            if let Some(keys) = res.table("keys") {
                let k = &mut self.results.keys;
                for (name, slot) in [
                    ("expand", &mut k.expand),
                    ("rerun", &mut k.rerun),
                    ("cancel", &mut k.cancel),
                    ("close", &mut k.close),
                ] {
                    apply_keys(&keys, name, slot);
                }
            }
        }
        if let Some(keys) = opts.table("query_keys") {
            let k = &mut self.query_keys;
            for (name, slot) in [("run", &mut k.run), ("run_all", &mut k.run_all), ("cancel", &mut k.cancel)] {
                apply_keys(&keys, name, slot);
            }
        }
    }
}

/// `name = "<CR>"`, `name = { "<CR>", "o" }`, or `name = false` (none).
fn apply_keys(table: &Table, name: &str, slot: &mut Vec<String>) {
    match table.get::<mlua::Value>(name) {
        Ok(mlua::Value::Boolean(false)) => slot.clear(),
        Ok(mlua::Value::String(s)) => *slot = vec![s.to_string_lossy()],
        Ok(mlua::Value::Table(t)) => *slot = t.sequence_values::<String>().filter_map(|v| v.ok()).collect(),
        _ => {},
    }
}

/// `{ name = "url", .. }` or `{ { name = "..", url = ".." }, .. }` (sorted
/// by name in the first form, in order in the second).
pub fn parse_connections(t: &Table) -> Vec<Connection> {
    let mut out: Vec<Connection> = t
        .sequence_values::<Table>()
        .filter_map(|v| v.ok())
        .filter_map(|e| {
            let mut c = Connection::new(e.string("name")?, e.string("url")?);
            c.kind = e.string("type").map(|t| ConnType::parse(&t)).unwrap_or_default();
            c.ask_password = e.bool("ask_password").unwrap_or(false);
            Some(c)
        })
        .collect();
    let mut named: Vec<Connection> = t
        .pairs::<mlua::Value, mlua::Value>()
        .filter_map(|p| p.ok())
        .filter_map(|(k, v)| match (k, v) {
            (mlua::Value::String(k), mlua::Value::String(v)) => {
                Some(Connection::new(k.to_string_lossy(), v.to_string_lossy()))
            },
            _ => None,
        })
        .collect();
    named.sort_by(|a, b| a.name.cmp(&b.name));
    out.extend(named);
    out
}
