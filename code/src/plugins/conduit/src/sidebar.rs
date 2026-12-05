//! The sidebar: every connection, and below each what its driver lists
//! (databases, schemas, tables, columns; keys; topics, queues…), loaded one
//! level at a time as nodes are opened. A node's query runs in the results
//! window; its actions are offered in a menu.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::mem::ManuallyDrop;

use crate::core::{Node, NodeKind};
use wl_nvim::{Window, vimscript};
use wp_ui::Result;
use wp_ui::nvim::{SplitConfig, SplitDir, WindowOptions};
use wp_ui::text::{Line, Span};
use wp_ui::view::Level;
use wp_ui::widget::popup::Host;
use wp_ui::widget::{Popup, PopupOptions};

use crate::config::Side;
use crate::connections::{self, Connection, Origin};
use crate::state::{config, invalid, message, report, with_config};
use crate::{buffer, complete, drivers, hl, pool, prompt, query, results, runtime, viewer};

pub const FILETYPE: &str = "conduit_sidebar";

/// A menu entry's effect.
type Action = Box<dyn FnOnce() -> Result<()>>;

/// A connection's name and a path of node ids below it.
type Key = (String, Vec<String>);

enum Load {
    Loading,
    Ready(Vec<Node>),
    Failed(String),
}

#[derive(Clone)]
enum RowKind {
    Connection,
    Node(Node),
    Loading,
    Error(String),
    Empty,
}

#[derive(Clone)]
struct Row {
    conn: Connection,
    /// The node's path (the connection's: empty).
    path: Vec<String>,
    kind: RowKind,
    depth: usize,
}

#[derive(Default)]
struct State {
    popup: Option<Popup>,
    expanded: HashSet<Key>,
    loaded: HashMap<Key, Load>,
    rows: Vec<Row>,
}

thread_local! {
    static STATE: ManuallyDrop<RefCell<State>> = ManuallyDrop::new(RefCell::new(State::default()));
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn popup() -> Result<Popup> {
    if let Some(p) = with(|s| s.popup.clone()) {
        return Ok(p);
    }
    let cfg = config();
    let split = SplitConfig {
        dir: if cfg.sidebar.side == Side::Right { SplitDir::Right } else { SplitDir::Left },
        // At the editor's edge, not beside the current window.
        win: Some(Window::from_id(-1)),
        size: Some(cfg.sidebar.width),
        enter: true,
        minimal: false,
    };
    let window = WindowOptions {
        number: Some(false),
        relativenumber: Some(false),
        cursorline: Some(true),
        cursorcolumn: Some(false),
        wrap: Some(false),
        list: Some(false),
        spell: Some(false),
        foldenable: Some(false),
        signcolumn: Some("no"),
        foldcolumn: Some("0"),
        statuscolumn: Some(""),
        colorcolumn: Some(""),
        winfixwidth: Some(true),
        ..Default::default()
    };
    let popup = Popup::new(PopupOptions { host: Host::Split(split), window, ..Default::default() })?;
    let buf = popup.buffer();
    buf.set_option("filetype", FILETYPE)?;
    buf.set_option("modifiable", false)?;
    let k = cfg.sidebar.keys;
    let bind = |keys: &[String], f: fn() -> Result<()>| -> Result<()> {
        for lhs in keys {
            popup.on_key("n", lhs, move || report(f()))?;
        }
        Ok(())
    };
    bind(&k.toggle, toggle_node)?;
    bind(&k.run, run_node)?;
    bind(&k.actions, actions)?;
    bind(&k.query, open_query)?;
    bind(&k.add, || add_connection(None))?;
    bind(&k.delete, delete_connection)?;
    bind(&k.refresh, refresh_node)?;
    bind(&k.disconnect, disconnect)?;
    bind(&k.yank, yank)?;
    bind(&k.collapse, collapse)?;
    bind(&k.close, || {
        close();
        Ok(())
    })?;
    bind(&k.help, help)?;
    with(|s| s.popup = Some(popup.clone()));
    Ok(popup)
}

/// Open the sidebar (the cursor in it).
pub fn open() -> Result<()> {
    let popup = popup()?;
    if !popup.is_open() {
        popup.open()?;
    }
    render()?;
    if let Some(w) = popup.window() {
        w.focus()?;
    }
    Ok(())
}

pub fn close() {
    if let Some(p) = with(|s| s.popup.clone()) {
        p.hide();
    }
}

pub fn toggle() -> Result<()> {
    match with(|s| s.popup.clone()).filter(Popup::is_open) {
        Some(p) => {
            p.hide();
            Ok(())
        },
        None => open(),
    }
}

fn is_open() -> bool {
    with(|s| s.popup.as_ref().is_some_and(Popup::is_open))
}

/// Draw the tree again (when open), loading what opened nodes still need.
pub fn render() -> Result<()> {
    let Some(popup) = with(|s| s.popup.clone()).filter(Popup::is_open) else { return Ok(()) };
    let conns = connections::all();
    let icons = with_config(|c| c.icons);
    let (rows, wanted) = with(|s| {
        let mut rows = Vec::new();
        let mut wanted = Vec::new();
        for conn in &conns {
            rows.push(Row { conn: conn.clone(), path: Vec::new(), kind: RowKind::Connection, depth: 0 });
            if s.expanded.contains(&(conn.name.clone(), Vec::new())) {
                walk(s, conn, Vec::new(), 1, &mut rows, &mut wanted);
            }
        }
        (rows, wanted)
    });
    let mut lines: Vec<Line> = rows.iter().map(|r| line(r, icons)).collect();
    if lines.is_empty() {
        let add = with_config(|c| c.sidebar.keys.add.first().cloned()).unwrap_or_else(|| ":Conduit add".into());
        lines.push(Line::from_spans([Span::hl(format!(" No connections: {add} adds one"), hl::TREE_DETAIL)]));
    }
    let buf = popup.buffer();
    buf.set_option("modifiable", true)?;
    let res = popup.set_content(&lines);
    buf.set_option("modifiable", false)?;
    res?;
    with(|s| s.rows = rows);
    for (conn, path) in wanted {
        load(conn, path);
    }
    Ok(())
}

/// Rows for the children of `path` under `conn` (and theirs, when open).
fn walk(
    s: &mut State,
    conn: &Connection,
    path: Vec<String>,
    depth: usize,
    rows: &mut Vec<Row>,
    wanted: &mut Vec<(Connection, Vec<String>)>,
) {
    let key = (conn.name.clone(), path.clone());
    let row = |kind| Row { conn: conn.clone(), path: path.clone(), kind, depth };
    match s.loaded.get(&key) {
        None => {
            s.loaded.insert(key, Load::Loading);
            wanted.push((conn.clone(), path.clone()));
            rows.push(row(RowKind::Loading));
        },
        Some(Load::Loading) => rows.push(row(RowKind::Loading)),
        Some(Load::Failed(e)) => rows.push(row(RowKind::Error(e.clone()))),
        Some(Load::Ready(nodes)) if nodes.is_empty() => rows.push(row(RowKind::Empty)),
        Some(Load::Ready(nodes)) => {
            let nodes = nodes.clone();
            for node in nodes {
                let mut child = path.clone();
                child.push(node.id.clone());
                let open = node.expandable && s.expanded.contains(&(conn.name.clone(), child.clone()));
                rows.push(Row { conn: conn.clone(), path: child.clone(), kind: RowKind::Node(node), depth });
                if open {
                    walk(s, conn, child, depth + 1, rows, wanted);
                }
            }
        },
    }
}

/// Fetch the children of `path` under `conn`, then draw.
fn load(conn: Connection, path: Vec<String>) {
    let url = conn.resolved_url();
    let key = (conn.name.clone(), path.clone());
    runtime::task(
        async move {
            let driver = pool::get(&url).await?;
            let res = driver.children(&path).await;
            if let Err(e) = &res
                && e.is_connection()
            {
                pool::evict(&url);
            }
            res
        },
        move |res| {
            let load = match res {
                Ok(nodes) => Load::Ready(nodes),
                Err(e) => Load::Failed(e.to_string()),
            };
            with(|s| s.loaded.insert(key, load));
            report(render());
        },
    );
}

fn line(row: &Row, icons: bool) -> Line {
    let indent = Span::hl("  ".repeat(row.depth + 1), hl::TREE_INDENT);
    let key = (row.conn.name.clone(), row.path.clone());
    let open = with(|s| s.expanded.contains(&key));
    let arrow = |expandable: bool| {
        Span::hl(
            match (expandable, open) {
                (false, _) => "  ",
                (true, false) => "\u{25b8} ",
                (true, true) => "\u{25be} ",
            },
            hl::TREE_INDENT,
        )
    };
    match &row.kind {
        RowKind::Connection => {
            let mut spans = vec![
                Span::raw(" "),
                arrow(true),
                Span::hl(format!("{} ", if icons { "\u{f1c0}" } else { "@" }), hl::TREE_ICON),
                Span::hl(row.conn.name.clone(), hl::of_type(row.conn.kind).unwrap_or(hl::TREE_CONNECTION)),
            ];
            if pool::is_open(&row.conn.url_now()) {
                spans.push(Span::hl(" \u{25cf}", hl::TREE_OPEN));
            }
            let driver = row.conn.driver_name().unwrap_or("no driver");
            spans.push(Span::hl(format!("  {driver}"), hl::TREE_DETAIL));
            Line::from_spans(spans)
        },
        RowKind::Node(node) => {
            let mut spans = vec![
                indent,
                arrow(node.expandable),
                Span::hl(format!("{} ", icon(node.kind, open, icons)), hl::TREE_ICON),
                Span::hl(node.label.clone(), if node.kind == NodeKind::Folder { hl::TREE_FOLDER } else { "Normal" }),
            ];
            if let Some(d) = &node.detail {
                spans.push(Span::hl(format!("  {d}"), hl::TREE_DETAIL));
            }
            Line::from_spans(spans)
        },
        RowKind::Loading => Line::from_spans([indent, Span::hl("loading…", hl::RUNNING)]),
        RowKind::Empty => Line::from_spans([indent, Span::hl("(empty)", hl::TREE_DETAIL)]),
        RowKind::Error(e) => {
            let first = e.lines().next().unwrap_or_default();
            Line::from_spans([indent, Span::hl(format!("\u{2717} {first}"), hl::ERROR)])
        },
    }
}

/// A node's icon (Nerd Font, or a plain mark without icons).
pub(crate) fn icon(kind: NodeKind, open: bool, nerd: bool) -> &'static str {
    if !nerd {
        return match kind {
            NodeKind::Folder => "+",
            NodeKind::Column | NodeKind::Key | NodeKind::Info => "-",
            _ => "*",
        };
    }
    match kind {
        NodeKind::Folder if open => "\u{f07c}",
        NodeKind::Folder => "\u{f07b}",
        NodeKind::Database => "\u{f1c0}",
        NodeKind::Schema => "\u{f0e8}",
        NodeKind::Table => "\u{f0ce}",
        NodeKind::View => "\u{f06e}",
        NodeKind::Column => "\u{f0db}",
        NodeKind::Index => "\u{f0cb}",
        NodeKind::Constraint => "\u{f023}",
        NodeKind::Function | NodeKind::Procedure => "\u{f013}",
        NodeKind::Sequence => "\u{f162}",
        NodeKind::Trigger => "\u{f0e7}",
        NodeKind::Key => "\u{f084}",
        NodeKind::Collection => "\u{f1b3}",
        NodeKind::Keyspace => "\u{f1b2}",
        NodeKind::Topic => "\u{f086}",
        NodeKind::Partition => "\u{f0c9}",
        NodeKind::ConsumerGroup => "\u{f0c0}",
        NodeKind::Queue => "\u{f0ae}",
        NodeKind::Exchange => "\u{f0ec}",
        NodeKind::Stream => "\u{f0e8}",
        NodeKind::Subject => "\u{f1d8}",
        NodeKind::Bucket => "\u{f187}",
        NodeKind::Server => "\u{f233}",
        NodeKind::Info => "\u{f05a}",
    }
}

/// The row under the cursor.
fn current() -> Option<Row> {
    let win = with(|s| s.popup.clone()).and_then(|p| p.window())?;
    let (line, _) = win.cursor().ok()?;
    with(|s| s.rows.get(line.checked_sub(1)?).cloned())
}

fn key_of(row: &Row) -> Key {
    (row.conn.name.clone(), row.path.clone())
}

/// Open or close the node; run a leaf's query.
fn toggle_node() -> Result<()> {
    let Some(row) = current() else { return Ok(()) };
    let expandable = match &row.kind {
        RowKind::Connection => true,
        RowKind::Node(n) => n.expandable,
        _ => return Ok(()),
    };
    if !expandable {
        return run_node();
    }
    let key = key_of(&row);
    with(|s| {
        if !s.expanded.remove(&key) {
            s.expanded.insert(key);
        }
    });
    render()
}

/// Run the node's query (on a connection: open its query buffer).
fn run_node() -> Result<()> {
    let Some(row) = current() else { return Ok(()) };
    match &row.kind {
        RowKind::Connection => buffer::open_query(&row.conn),
        RowKind::Node(node) => match &node.query {
            Some(q) => results::start(row.conn.clone(), vec![q.clone()], true),
            None => Ok(()),
        },
        RowKind::Error(e) => viewer::show("Error", e, None),
        _ => Ok(()),
    }
}

/// The node's actions in a menu.
fn actions() -> Result<()> {
    let Some(row) = current() else { return Ok(()) };
    match &row.kind {
        RowKind::Connection => {
            let conn = row.conn.clone();
            let mut items: Vec<(String, Action)> = vec![
                (
                    "Open query buffer".into(),
                    Box::new({
                        let c = conn.clone();
                        move || buffer::open_query(&c)
                    }),
                ),
                (
                    "Commands of this driver".into(),
                    Box::new({
                        let c = conn.clone();
                        move || driver_help(&c)
                    }),
                ),
                (
                    "Copy URL".into(),
                    Box::new({
                        let c = conn.clone();
                        move || set_register(&c.url_now())
                    }),
                ),
                ("Disconnect".into(), Box::new(disconnect)),
            ];
            if conn.origin == Origin::Saved {
                items.push(("Delete".into(), Box::new(delete_connection)));
            }
            menu(&conn.name, items)
        },
        RowKind::Node(node) => {
            let mut items: Vec<(String, Action)> = Vec::new();
            let conn = row.conn.clone();
            for (label, q) in node
                .query
                .iter()
                .map(|q| ("Run".to_owned(), q.clone()))
                .chain(node.actions.iter().map(|a| (a.label.clone(), a.query.clone())))
            {
                let c = conn.clone();
                let shown = format!("{label}: {}", q.lines().next().unwrap_or_default());
                items.push((shown, Box::new(move || results::start(c, vec![q], true))));
            }
            if node.query.is_some() || !node.actions.is_empty() {
                let c = conn.clone();
                let q = node.query.clone().or_else(|| node.actions.first().map(|a| a.query.clone()));
                items.push((
                    "Edit in the query buffer".into(),
                    Box::new(move || {
                        buffer::open_query(&c)?;
                        if let Some(q) = q {
                            buffer::append(&q)?;
                        }
                        Ok(())
                    }),
                ));
            }
            let name = node.label.clone();
            items.push(("Copy name".into(), Box::new(move || set_register(&name))));
            menu(&node.label, items)
        },
        _ => Ok(()),
    }
}

fn menu(title: &str, items: Vec<(String, Action)>) -> Result<()> {
    let labels: Vec<String> = items.iter().map(|(l, _)| l.clone()).collect();
    let mut items: Vec<Option<Action>> = items.into_iter().map(|(_, f)| Some(f)).collect();
    prompt::select(title, &labels, move |i| {
        if let Some(f) = items.get_mut(i).and_then(Option::take) {
            report(f());
        }
    })
}

fn open_query() -> Result<()> {
    match current() {
        Some(row) => buffer::open_query(&row.conn),
        None => Ok(()),
    }
}

/// Add a connection (the settings form), then call `then` with it (else
/// draw the sidebar).
pub fn add_connection(then: Option<Box<dyn FnOnce(Connection)>>) -> Result<()> {
    let then = std::cell::RefCell::new(then);
    crate::form::open(crate::form::Mode::New, None, None, move |name| {
        message(&format!("saved \"{name}\""), Level::Success);
        changed();
        crate::manager::refresh();
        if let (Some(f), Some(c)) = (then.borrow_mut().take(), connections::find(&name)) {
            f(c);
        }
    })
}

/// Open the sidebar on connection `name`: opened, the cursor on it.
pub fn reveal(name: &str) -> Result<()> {
    with(|s| s.expanded.insert((name.to_owned(), Vec::new())));
    open()?;
    let line = with(|s| s.rows.iter().position(|r| r.conn.name == name && r.path.is_empty()));
    if let (Some(i), Some(w)) = (line, with(|s| s.popup.clone()).and_then(|p| p.window())) {
        w.set_cursor(i + 1, 0)?;
    }
    Ok(())
}

fn delete_connection() -> Result<()> {
    let Some(row) = current() else { return Ok(()) };
    if row.conn.origin != Origin::Saved {
        return Err(invalid(format!("\"{}\" is not a saved connection (it comes from the config)", row.conn.name)));
    }
    let conn = row.conn;
    prompt::confirm(&format!("Delete the connection \"{}\"?", conn.name), move || {
        let res = connections::delete(&conn.name).map(|_| ());
        report(res);
        forget(&conn);
        report(render());
    })
}

/// Drop what was loaded for `conn`, and close its connection.
fn forget(conn: &Connection) {
    with(|s| {
        s.loaded.retain(|(name, _), _| name != &conn.name);
        s.expanded.retain(|(name, _)| name != &conn.name);
    });
    let url = conn.url_now();
    runtime::task(async move { pool::close(&url).await }, |()| report(render()));
}

/// Load the node's children again (a connection's whole tree).
fn refresh_node() -> Result<()> {
    let Some(row) = current() else {
        return render();
    };
    let key = key_of(&row);
    with(|s| s.loaded.retain(|(name, path), _| !(name == &key.0 && path.starts_with(&key.1))));
    complete::clear();
    render()
}

fn disconnect() -> Result<()> {
    if let Some(row) = current() {
        forget(&row.conn);
    }
    Ok(())
}

fn yank() -> Result<()> {
    let Some(row) = current() else { return Ok(()) };
    let text = match &row.kind {
        RowKind::Connection => row.conn.url_now(),
        RowKind::Node(n) => n.label.clone(),
        RowKind::Error(e) => e.clone(),
        _ => return Ok(()),
    };
    set_register(&text)
}

fn set_register(text: &str) -> Result<()> {
    vimscript::call::<i64>("setreg", ("\"", text))?;
    // The system clipboard too, when there is one.
    let _ = vimscript::call::<i64>("setreg", ("+", text));
    message(&format!("copied {text}"), Level::Info);
    Ok(())
}

/// Close the node, or its parent.
fn collapse() -> Result<()> {
    let Some(row) = current() else { return Ok(()) };
    let key = key_of(&row);
    let target = if with(|s| s.expanded.contains(&key)) {
        key
    } else {
        let mut parent = key;
        if parent.1.pop().is_none() {
            return Ok(());
        }
        parent
    };
    with(|s| s.expanded.remove(&target));
    render()?;
    // The cursor on the closed node.
    let line = with(|s| s.rows.iter().position(|r| key_of(r) == target && !matches!(r.kind, RowKind::Loading)));
    if let (Some(i), Some(w)) = (line, with(|s| s.popup.clone()).and_then(|p| p.window())) {
        w.set_cursor(i + 1, 0)?;
    }
    Ok(())
}

fn help() -> Result<()> {
    let keys = config().sidebar.keys;
    let lines: Vec<Line> = keys
        .describe()
        .into_iter()
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, what)| {
            Line::from_spans([Span::hl(format!(" {:<16}", k.join(" ")), hl::HEADER), Span::raw(what.to_owned())])
        })
        .collect();
    viewer::show_lines("Conduit keys", lines, None)
}

/// The commands `conn`'s driver takes, in a float.
pub fn driver_help(conn: &Connection) -> Result<()> {
    let (_, info) =
        drivers::for_url(&conn.url_now()).ok_or_else(|| invalid(format!("no driver for {}", conn.display_url())))?;
    show_driver(info)
}

/// A driver's name, schemes, example URL and commands, in a float.
pub fn show_driver(info: crate::core::DriverInfo) -> Result<()> {
    let mut text =
        format!("{}\n\nURL schemes: {}\nExample:     {}\n", info.name, info.schemes.join(", "), info.example);
    if !info.help.trim().is_empty() {
        text.push('\n');
        text.push_str(info.help.trim_end());
        text.push('\n');
    }
    viewer::show(info.name, &text, None)
}

/// Every driver this build has, in a float.
pub fn list_drivers() -> Result<()> {
    let mut lines = Vec::new();
    for d in drivers::all() {
        lines.push(Line::from_spans([
            Span::hl(format!(" {:<28}", d.name), hl::HEADER),
            Span::raw(d.schemes.join(", ")),
            Span::hl(format!("   {}", d.example), hl::META),
        ]));
    }
    viewer::show_lines("Conduit drivers", lines, None)
}

/// After connections changed elsewhere (`:Conduit add`, `setup`).
pub fn changed() {
    if is_open() {
        report(render());
    }
}

/// The connection's query buffer for a connection named on the command
/// line, or picked.
pub fn connect(name: Option<&str>) -> Result<()> {
    match name {
        Some(n) => {
            let conn = connections::resolve(n).ok_or_else(|| invalid(format!("no connection \"{n}\"")))?;
            buffer::open_query(&conn)
        },
        None => query::pick(|c| report(buffer::open_query(&c))),
    }
}
