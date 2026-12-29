//! The workspace: a connection's own window, like a database GUI's — the
//! server's objects on the left (what the driver lists: schemas, tables,
//! keys, topics, queues…, loaded as they open), the selected one on the
//! right with its actions as buttons and four tabs: Data (a filterable grid
//! of its rows, the selected row in full), Structure (what it holds:
//! columns, indexes…), Query (statements to run, results in Data) and Info
//! (the connection and the server). Everything takes the mouse.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::time::Duration;

use tokio::task::AbortHandle;
use wp_ui::nvim::Timer;
use wp_ui::prelude::*;
use wp_ui::theme::groups;
use wp_ui::view::{ColWidth, TableColumn};

use crate::connections::{self, ConnType, Connection};
use crate::core::{Node, NodeKind, Output, Table as Rows};
use crate::export::{self, Format};
use crate::run::{self, BlockState, Event, Limits, Run, RunState};
use crate::state::{config, message, report, with_config};
use crate::{buffer, drivers, grid, hl, pool, runtime, sidebar};

const DATA: usize = 0;
const STRUCTURE: usize = 1;
const QUERY: usize = 2;
const INFO: usize = 3;

/// The widest a grid column gets (cells); the record panel shows all.
const MAX_COL: usize = 36;
/// Rows of the record panel under the grid.
const RECORD_ROWS: u16 = 8;
/// How long the selection rests on an object before its data loads (ms).
const SETTLE_MS: u64 = 250;

/// A level of the object tree.
#[derive(Clone)]
enum Load {
    Loading,
    Ready(Vec<Node>),
    Failed(String),
}

/// A row of the object tree: an object, or a note in place of children
/// (loading, empty, an error).
#[derive(Clone)]
struct Item {
    path: Vec<String>,
    node: Option<Node>,
    note: Option<(String, &'static str)>,
}

impl std::fmt::Display for Item {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.node, &self.note) {
            (Some(n), _) => f.write_str(&n.label),
            (None, Some((t, _))) => f.write_str(t),
            _ => Ok(()),
        }
    }
}

impl Item {
    fn id(&self) -> String {
        let mut id = self.path.join("\u{1f}");
        if self.node.is_none() {
            id.push_str("\u{1f}#note");
        }
        id
    }
}

/// A workspace's state, kept across rebuilds.
#[derive(Clone)]
struct Ws {
    conn: Connection,
    url: String,
    /// Bumped when anything loaded or ran: the window rebuilds.
    tick: Signal<u64>,
    loads: Rc<RefCell<HashMap<Vec<String>, Load>>>,
    tree: TreeState,
    tab: Signal<usize>,
    run: Rc<RefCell<Option<Run>>>,
    seq: Rc<Cell<u64>>,
    abort: Rc<RefCell<Option<AbortHandle>>>,
    /// What the Data tab shows (an object's name, "query").
    data_title: Rc<RefCell<String>>,
    grid: ListState,
    filter: FieldState,
    query: AreaState,
    record_scroll: Signal<u16>,
    /// The object whose data was loaded (or is about to be).
    shown: Rc<RefCell<Option<Vec<String>>>>,
    pending: Rc<RefCell<Option<Timer>>>,
    /// When the window last rebuilt for a selection (to reset the grid).
    last_selection: Rc<RefCell<Option<Vec<String>>>>,
}

thread_local! {
    static OPEN: ManuallyDrop<RefCell<Option<(String, Surface)>>> = const { ManuallyDrop::new(RefCell::new(None)) };
    /// Each connection's query text, kept between openings.
    static QUERIES: ManuallyDrop<RefCell<HashMap<String, AreaState>>> = ManuallyDrop::new(RefCell::new(HashMap::new()));
}

/// Open `conn`'s workspace (bringing it back when it is open already).
pub fn open(conn: &Connection) -> Result<()> {
    let same = OPEN.with(|o| o.borrow().as_ref().is_some_and(|(n, s)| *n == conn.name && s.is_visible()));
    if same {
        return Ok(());
    }
    close();
    let url = conn.resolved_url();
    if drivers::for_url(&url).is_none() {
        return Err(crate::state::invalid(format!("no driver for {}", conn.display_url())));
    }
    let query = QUERIES.with(|q| q.borrow_mut().entry(conn.name.clone()).or_insert_with(|| AreaState::new("")).clone());
    let ws = Ws {
        conn: conn.clone(),
        url,
        tick: Signal::new(0),
        loads: Rc::new(RefCell::new(HashMap::new())),
        tree: TreeState::new(),
        tab: Signal::new(DATA),
        run: Rc::new(RefCell::new(None)),
        seq: Rc::new(Cell::new(0)),
        abort: Rc::new(RefCell::new(None)),
        data_title: Rc::new(RefCell::new(String::new())),
        grid: ListState::new(),
        filter: FieldState::new(""),
        query,
        record_scroll: Signal::new(0),
        shown: Rc::new(RefCell::new(None)),
        pending: Rc::new(RefCell::new(None)),
        last_selection: Rc::new(RefCell::new(None)),
    };
    load(&ws, Vec::new());
    let driver = conn.driver_name().unwrap_or("?");
    let surface = Surface::float(PopupOptions {
        title: Some(format!(" {} · {driver} ", conn.name).into()),
        size: Size::ratio(0.94, 0.9),
        backdrop: with_config(|c| c.backdrop),
        ..Default::default()
    })?
    // The object tree takes the keys first.
    .initial_focus(0);
    let close_it: Rc<dyn Fn()> = Rc::new(surface.closer());
    let surface = surface.show({
        let (ws, close_it) = (ws.clone(), close_it.clone());
        move || build(&ws, &close_it)
    })?;
    surface.on_key("<F5>", {
        let ws = ws.clone();
        move || {
            if ws.tab.get_untracked() == QUERY {
                run_query_tab(&ws);
            } else {
                refresh(&ws);
            }
        }
    })?;
    OPEN.with(|o| *o.borrow_mut() = Some((conn.name.clone(), surface)));
    Ok(())
}

/// Close the workspace (if one is open).
pub fn close() {
    if let Some((_, s)) = OPEN.with(|o| o.borrow_mut().take()) {
        s.close();
    }
}

/// Load the children of `path` (the roots for `[]`), then rebuild.
fn load(ws: &Ws, path: Vec<String>) {
    ws.loads.borrow_mut().insert(path.clone(), Load::Loading);
    let (url, loads, tick) = (ws.url.clone(), ws.loads.clone(), ws.tick.clone());
    let key = path.clone();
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
            loads.borrow_mut().insert(key, load);
            tick.update(|n| *n += 1);
        },
    );
}

/// The tree's nodes at `path` (placeholders while loading).
fn nodes_at(ws: &Ws, path: &[String]) -> Vec<TreeNode<Item>> {
    let note = |text: &str, group: &'static str| {
        TreeNode::leaf(Item { path: path.to_vec(), node: None, note: Some((text.to_owned(), group)) })
    };
    let level = ws.loads.borrow().get(path).cloned();
    match level {
        None | Some(Load::Loading) => vec![note("loading…", hl::RUNNING)],
        Some(Load::Failed(e)) => vec![note(&format!("✗ {}", e.lines().next().unwrap_or_default()), hl::ERROR)],
        Some(Load::Ready(nodes)) if nodes.is_empty() => vec![note("(empty)", hl::TREE_DETAIL)],
        Some(Load::Ready(nodes)) => nodes
            .into_iter()
            .map(|node| {
                let mut p = path.to_vec();
                p.push(node.id.clone());
                let expandable = node.expandable;
                let item = Item { path: p.clone(), node: Some(node), note: None };
                if expandable { TreeNode::new(item, nodes_at(ws, &p)) } else { TreeNode::leaf(item) }
            })
            .collect(),
    }
}

/// The rows the tree shows, in order (what its selection indexes).
fn flatten(nodes: &[TreeNode<Item>], expanded: &HashSet<String>, out: &mut Vec<Item>) {
    for n in nodes {
        out.push(n.data.clone());
        if !n.children.is_empty() && expanded.contains(&n.data.id()) {
            flatten(&n.children, expanded, out);
        }
    }
}

/// Run `statements`, the Data tab showing what they produce as `title`.
fn run_statements(ws: &Ws, statements: Vec<String>, title: &str) {
    if statements.is_empty() {
        return;
    }
    if let Some(a) = ws.abort.borrow_mut().take() {
        a.abort();
    }
    let seq = ws.seq.get() + 1;
    ws.seq.set(seq);
    // Another object: its own rows, unfiltered.
    if *ws.data_title.borrow() != title {
        ws.filter.clear();
    }
    *ws.data_title.borrow_mut() = title.to_owned();
    *ws.run.borrow_mut() = Some(Run::new(ws.conn.clone(), statements.clone(), true));
    ws.grid.selected.set_silent(0);
    ws.grid.offset.set_silent(0);
    ws.record_scroll.set_silent(0);
    let cfg = config();
    let limits =
        Limits { max_rows: cfg.max_rows, timeout: cfg.timeout_secs.map(Duration::from_secs), stop_on_error: true };
    let url = ws.url.clone();
    let (run_e, tick_e, seq_e) = (ws.run.clone(), ws.tick.clone(), ws.seq.clone());
    let (run_d, tick_d, seq_d) = (ws.run.clone(), ws.tick.clone(), ws.seq.clone());
    let abort = runtime::stream(
        move |tx| run::execute(url, statements, limits, tx),
        move |event: Event| {
            if seq_e.get() == seq {
                if let Some(r) = run_e.borrow_mut().as_mut() {
                    r.apply(event, with_config(|c| c.max_messages));
                }
                tick_e.update(|n| *n += 1);
            }
        },
        move || {
            if seq_d.get() == seq {
                if let Some(r) = run_d.borrow_mut().as_mut() {
                    r.end(false);
                }
                tick_d.update(|n| *n += 1);
            }
        },
    );
    *ws.abort.borrow_mut() = Some(abort);
    ws.tick.update(|n| *n += 1);
}

/// Run `node`'s query (or one of its actions), shown in the Data tab.
fn show_node_query(ws: &Ws, node: &Node, query: &str) {
    ws.tab.set(DATA);
    run_statements(ws, vec![query.to_owned()], &node.label);
}

/// Run what the Query tab holds.
fn run_query_tab(ws: &Ws) {
    let text = ws.query.text();
    let Some((_, info)) = drivers::for_url(&ws.url) else { return };
    let statements: Vec<String> =
        crate::core::split::statements(info.statements, &text).into_iter().map(|s| s.text).collect();
    if statements.is_empty() {
        message("nothing to run: write a statement in the Query tab", Level::Warn);
        return;
    }
    ws.tab.set(DATA);
    run_statements(ws, statements, "query");
}

/// Load the selected object's children again, and its data.
fn refresh(ws: &Ws) {
    let selected = selected_item(ws);
    let path = selected.as_ref().map(|i| i.path.clone()).unwrap_or_default();
    ws.loads.borrow_mut().retain(|p, _| !p.starts_with(&path) || p.len() < path.len());
    load(ws, path.clone());
    if path.is_empty() {
        ws.loads.borrow_mut().clear();
        load(ws, Vec::new());
    }
    if let Some(Item { node: Some(node), .. }) = selected
        && let Some(q) = &node.query
    {
        show_node_query(ws, &node, q);
    }
    crate::complete::clear();
}

fn selected_item(ws: &Ws) -> Option<Item> {
    let roots = nodes_at(ws, &[]);
    let mut items = Vec::new();
    ws.tree.expanded.with(|e| flatten(&roots, e, &mut items));
    items.get(ws.tree.selected.get_untracked()).cloned()
}

fn build(ws: &Ws, close_it: &Rc<dyn Fn()>) -> Column {
    ws.tick.get();
    // The tree, loading what opened nodes still need.
    let expanded = ws.tree.expanded.get();
    let wanted: Vec<Vec<String>> = expanded
        .iter()
        .filter(|id| !id.ends_with("#note"))
        .map(|id| id.split('\u{1f}').map(str::to_owned).collect::<Vec<_>>())
        .filter(|p| !ws.loads.borrow().contains_key(p))
        .collect();
    for p in wanted {
        load(ws, p);
    }
    let roots = nodes_at(ws, &[]);
    let mut items = Vec::new();
    flatten(&roots, &expanded, &mut items);
    let selected = items.get(ws.tree.selected.get().min(items.len().saturating_sub(1))).cloned();
    let node = selected.as_ref().and_then(|i| i.node.clone().map(|n| (i.path.clone(), n)));
    let tab = ws.tab.get();
    settle_data(ws, node.as_ref(), tab);

    let icons = with_config(|c| c.icons);
    let tree = Tree::new(roots, &ws.tree)
        .id(Item::id)
        .render(move |item: &Item, _cx: &ItemCx| match (&item.node, &item.note) {
            (Some(n), _) => {
                let mut line = Line::from_spans([
                    Span::hl(format!("{} ", sidebar::icon(n.kind, false, icons)), hl::TREE_ICON),
                    Span::hl(
                        n.label.clone(),
                        if n.kind == NodeKind::Folder { hl::TREE_FOLDER } else { groups::NORMAL },
                    ),
                ]);
                if let Some(d) = &n.detail {
                    line = line.push(Span::hl(format!("  {d}"), hl::TREE_DETAIL));
                }
                line
            },
            (None, Some((text, group))) => Line::from_spans([Span::hl(text.clone(), *group)]),
            _ => Line::empty(),
        })
        .on_activate({
            let ws = ws.clone();
            move |item: &Item| {
                if let Some(n) = &item.node
                    && let Some(q) = &n.query
                {
                    show_node_query(&ws, n, q);
                }
            }
        })
        .scrollbar(true);

    let objects = Container::new(tree)
        .title(" Objects ")
        .title_pos(EdgeAlign::Left)
        .title_hl(groups::MUTED)
        .focus_hl(groups::ACCENT);

    let right = col![
        Text::from_line(object_header(node.as_ref().map(|(_, n)| n))),
        toolbar(ws, node.as_ref().map(|(_, n)| n)),
        TabBar::new(vec![" Data ".into(), " Structure ".into(), " Query ".into(), " Info ".into()], ws.tab.clone()),
        Divider::new(),
        Expanded::new(tab_content(ws, tab, node.as_ref(), close_it)),
    ];

    col![
        Text::from_line(connection_header(ws)),
        Expanded::new(row![SizedBox::new(38, u16::MAX).child(objects), Text::new(" "), Expanded::new(right)]),
        Text::from_line(status_line(ws)),
    ]
}

/// When the selection rests on an object with data (and the Data tab is
/// up), load its data.
fn settle_data(ws: &Ws, node: Option<&(Vec<String>, Node)>, tab: usize) {
    let path = node.map(|(p, _)| p.clone());
    let changed = *ws.last_selection.borrow() != path;
    if changed {
        *ws.last_selection.borrow_mut() = path.clone();
        ws.pending.borrow_mut().take();
    }
    let Some((path, node)) = node else { return };
    let Some(query) = node.query.clone() else { return };
    if tab != DATA || ws.shown.borrow().as_ref() == Some(path) || !changed {
        return;
    }
    let (ws2, path2, node2) = (ws.clone(), path.clone(), node.clone());
    let timer = Timer::once(SETTLE_MS, move || {
        if ws2.last_selection.borrow().as_ref() == Some(&path2) {
            *ws2.shown.borrow_mut() = Some(path2.clone());
            run_statements(&ws2, vec![query.clone()], &node2.label);
        }
    });
    *ws.pending.borrow_mut() = timer.ok();
}

fn connection_header(ws: &Ws) -> Line {
    let open = pool::is_open(&ws.conn.url_now());
    let mut line = Line::from_spans([Span::hl(format!(" {}", ws.conn.name), groups::TITLE)]);
    if let Some(group) = hl::of_type(ws.conn.kind)
        && ws.conn.kind != ConnType::None
    {
        line = line.push(Span::hl(format!("  {}", ws.conn.kind.label().to_uppercase()), group));
    }
    line = line.push(Span::hl(format!("  {}", ws.conn.display_url()), groups::MUTED));
    line.push(if open {
        Span::hl("  ● connected", groups::SUCCESS)
    } else {
        Span::hl("  ○ not connected", groups::MUTED)
    })
}

fn object_header(node: Option<&Node>) -> Line {
    match node {
        Some(n) => {
            let mut line = Line::from_spans([
                Span::hl(format!(" {}", n.label), groups::TITLE),
                Span::hl(format!("  {:?}", n.kind), groups::MUTED),
            ]);
            if let Some(d) = &n.detail {
                line = line.push(Span::hl(format!(" · {d}"), groups::MUTED));
            }
            line
        },
        None => Line::from_spans([Span::hl(" Select an object on the left", groups::MUTED)]),
    }
}

/// The selected object's actions, as buttons.
fn toolbar(ws: &Ws, node: Option<&Node>) -> Row {
    let mut items: Vec<Element> = vec![Box::new(Text::new(" "))];
    let gap = || Box::new(Text::new(" ")) as Element;
    if let Some(q) = node.and_then(|n| n.query.clone()) {
        let (ws, n) = (ws.clone(), node.cloned().unwrap_or_else(|| Node::leaf("", NodeKind::Info)));
        items.push(Box::new(Button::new("▶ Data").fg(groups::SUCCESS).on_press(move || show_node_query(&ws, &n, &q))));
        items.push(gap());
    }
    let refresh_ws = ws.clone();
    items.push(Box::new(Button::new("⟳ Refresh").on_press(move || refresh(&refresh_ws))));
    items.push(gap());
    if let Some(n) = node {
        if let Some(q) = n.query.clone().or_else(|| n.actions.first().map(|a| a.query.clone())) {
            let ws = ws.clone();
            items.push(Box::new(Button::new("✎ To Query").on_press(move || {
                ws.query.lines.set(q.lines().map(str::to_owned).collect());
                ws.tab.set(QUERY);
            })));
            items.push(gap());
        }
        if !n.actions.is_empty() {
            items.push(Box::new(Text::new("│ ").fg(groups::BORDER)));
        }
        for a in &n.actions {
            let (ws, n2, q) = (ws.clone(), n.clone(), a.query.clone());
            items.push(Box::new(Button::new(a.label.clone()).on_press(move || show_node_query(&ws, &n2, &q))));
            items.push(gap());
        }
    }
    Row::new(items)
}

fn tab_content(ws: &Ws, tab: usize, node: Option<&(Vec<String>, Node)>, close_it: &Rc<dyn Fn()>) -> Column {
    match tab {
        DATA => data_tab(ws),
        STRUCTURE => structure_tab(ws, node),
        QUERY => query_tab(ws, close_it),
        INFO => info_tab(ws),
        _ => Column::new(Vec::new()),
    }
}

/// The run's rows to show: its last table (or message listing).
fn shown_rows(run: &Run) -> Option<Rows> {
    run.blocks.iter().rev().flat_map(|b| b.outputs.iter().rev()).find_map(|o| match o {
        Output::Table(t) => Some(t.clone()),
        Output::Messages(m) => Some(grid::messages_table(m)),
        _ => None,
    })
}

/// What ran, in a line: rows, time, or the error.
fn run_summary(run: &Run) -> (String, &'static str) {
    let took: Duration = run.blocks.iter().filter_map(|b| b.duration()).sum();
    match run.state {
        RunState::Connecting => ("connecting…".into(), groups::ACCENT),
        RunState::Running => (format!("running… {}", grid::format_duration(took)), groups::ACCENT),
        RunState::Failed => {
            let e = run.connect_error.clone().or_else(|| run.blocks.iter().find_map(|b| b.error.clone()));
            (format!("✗ {}", e.unwrap_or_default().lines().next().unwrap_or_default()), groups::ERROR)
        },
        RunState::Stopped => ("■ stopped".into(), groups::WARN),
        RunState::Done => {
            let rows = shown_rows(run);
            let what = match &rows {
                Some(t) => {
                    let n = t.rows.len();
                    format!(
                        "{n} row{}{}",
                        if n == 1 { "" } else { "s" },
                        if t.truncated { " (more not fetched)" } else { "" }
                    )
                },
                None => run
                    .blocks
                    .iter()
                    .flat_map(|b| &b.outputs)
                    .find_map(|o| match o {
                        Output::Status(s) => Some(s.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| "done".into()),
            };
            (format!("✓ {what} · {}", grid::format_duration(took)), groups::SUCCESS)
        },
    }
}

fn data_tab(ws: &Ws) -> Column {
    let run = ws.run.borrow().clone();
    let Some(run) = run else {
        return col![Text::new(" Select a table, a key, a topic… — its data shows here.").fg(groups::MUTED)];
    };
    let (summary, summary_hl) = run_summary(&run);
    let title = ws.data_title.borrow().clone();
    let rows = shown_rows(&run);
    let filter = ws.filter.value.get().to_lowercase();
    let csv_rows = rows.clone();
    let json_rows = rows.clone();
    let mut items: Vec<Element> = vec![Box::new(row![
        Text::new(format!(" {title} ")).fg(groups::TITLE),
        Text::new(format!(" {summary} ")).fg(summary_hl),
        Expanded::new(Text::new("")),
        Text::new("Filter ").fg(groups::MUTED),
        SizedBox::new(28, 1).child(TextField::new(&ws.filter).placeholder("type to filter rows").paste(true)),
        Text::new("  "),
        Button::new("Export CSV").on_press(move || {
            if let Some(t) = &csv_rows {
                report(export::open_tables(Format::Csv, std::slice::from_ref(t)));
            }
        }),
        Text::new(" "),
        Button::new("JSON").on_press(move || {
            if let Some(t) = &json_rows {
                report(export::open_tables(Format::Json, std::slice::from_ref(t)));
            }
        }),
    ])];
    let Some(table) = rows else {
        // No rows: what the statements said (statuses, text, errors).
        let mut lines: Vec<Element> = Vec::new();
        for b in &run.blocks {
            for o in &b.outputs {
                let text = match o {
                    Output::Status(s) => format!("✓ {s}"),
                    Output::Notice(s) => format!("! {s}"),
                    Output::Text { text, .. } => text.clone(),
                    _ => continue,
                };
                for l in text.lines() {
                    lines.push(Box::new(Text::new(format!(" {l}"))));
                }
            }
            if let (BlockState::Failed, Some(e)) = (b.state, &b.error) {
                for l in e.lines() {
                    lines.push(Box::new(Text::new(format!(" {l}")).fg(groups::ERROR)));
                }
            }
        }
        if let Some(e) = &run.connect_error {
            lines.push(Box::new(Text::new(format!(" ✗ {e}")).fg(groups::ERROR)));
        }
        items.push(Box::new(Expanded::new(ScrollView::new(ws.record_scroll.clone(), Column::new(lines)))));
        return Column::new(items);
    };
    // The rows the filter keeps (any cell holding its text).
    let kept: Vec<usize> = (0..table.rows.len())
        .filter(|&i| filter.is_empty() || table.rows[i].iter().any(|v| v.cell().to_lowercase().contains(&filter)))
        .collect();
    let widths: Vec<u16> = (0..table.columns.len())
        .map(|c| {
            let header = table.columns[c].name.chars().count();
            let widest = kept.iter().take(200).map(|&r| table.rows[r][c].cell().chars().count()).max().unwrap_or(0);
            header.max(widest).clamp(3, MAX_COL) as u16
        })
        .collect();
    let columns: Vec<TableColumn> = table
        .columns
        .iter()
        .zip(&widths)
        .map(|(c, w)| TableColumn::new(c.name.clone()).width(ColWidth::Fixed(*w)))
        .collect();
    let grid_rows: Vec<Vec<Line>> = kept
        .iter()
        .map(|&r| {
            table.rows[r]
                .iter()
                .map(|v| {
                    let group = match v {
                        crate::core::Value::Null => hl::NULL,
                        v if v.is_numeric() => hl::NUMBER,
                        crate::core::Value::Bool(_) => hl::BOOLEAN,
                        _ => groups::NORMAL,
                    };
                    Line::from_spans([Span::hl(v.cell(), group)])
                })
                .collect()
        })
        .collect();
    let empty = grid_rows.is_empty();
    let grid = Table::new(columns, grid_rows, &ws.grid).scrollbar(true).gap(2);
    items.push(Box::new(Expanded::new(grid)));
    if empty {
        let note = if filter.is_empty() { " (no rows)" } else { " no row matches the filter" };
        items.push(Box::new(Text::new(note).fg(groups::MUTED)));
    }
    // The selected row, every column in full.
    let sel = ws.grid.selected.get();
    let record: Vec<Element> = match kept.get(sel) {
        Some(&r) => table
            .columns
            .iter()
            .zip(&table.rows[r])
            .map(|(c, v)| {
                Box::new(
                    Text::from_line(Line::from_spans([
                        Span::hl(format!(" {:<18} ", truncate(&c.name, 18)), groups::MUTED),
                        Span::raw(v.full().replace('\n', " ⏎ ")),
                    ]))
                    .wrap(Wrap::Word),
                ) as Element
            })
            .collect(),
        None => Vec::new(),
    };
    if !record.is_empty() {
        items.push(Box::new(Text::new(format!(" ── row {} of {} ──", sel + 1, kept.len())).fg(groups::MUTED)));
        items.push(Box::new(
            SizedBox::new(u16::MAX, RECORD_ROWS).child(ScrollView::new(ws.record_scroll.clone(), Column::new(record))),
        ));
    }
    Column::new(items)
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_owned() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}

/// What the selected object holds: its children, and the children of its
/// folders (columns, indexes…), in one table.
fn structure_tab(ws: &Ws, node: Option<&(Vec<String>, Node)>) -> Column {
    let Some((path, node)) = node else {
        return col![Text::new(" Select an object on the left.").fg(groups::MUTED)];
    };
    if !node.expandable {
        return col![Text::new(format!(" {} holds nothing more.", node.label)).fg(groups::MUTED)];
    }
    let mut rows: Vec<Vec<Line>> = Vec::new();
    let mut loading = false;
    let level = ws.loads.borrow().get(path).cloned();
    match level {
        None => {
            load(ws, path.clone());
            loading = true;
        },
        Some(Load::Loading) => loading = true,
        Some(Load::Failed(e)) => return col![Text::new(format!(" ✗ {e}")).fg(groups::ERROR)],
        Some(Load::Ready(children)) => {
            for child in children {
                if child.kind == NodeKind::Folder && child.expandable {
                    let mut p = path.clone();
                    p.push(child.id.clone());
                    let inner = ws.loads.borrow().get(&p).cloned();
                    match inner {
                        None => {
                            load(ws, p);
                            loading = true;
                        },
                        Some(Load::Ready(grand)) => {
                            for g in grand {
                                rows.push(structure_row(&child.label, &g));
                            }
                        },
                        Some(Load::Loading) => loading = true,
                        Some(Load::Failed(e)) => rows.push(vec![
                            Line::raw(child.label.clone()),
                            Line::from_spans([Span::hl(format!("✗ {e}"), groups::ERROR)]),
                            Line::empty(),
                            Line::empty(),
                        ]),
                    }
                } else {
                    rows.push(structure_row("", &child));
                }
            }
        },
    }
    let columns = vec![
        TableColumn::new("group").width(ColWidth::Flex(1)),
        TableColumn::new("name").width(ColWidth::Flex(2)),
        TableColumn::new("kind").width(ColWidth::Fixed(14)),
        TableColumn::new("detail").width(ColWidth::Flex(3)),
    ];
    let note = if loading { " loading…" } else { "" };
    col![
        Text::new(format!(" {} · {} entries{note}", node.label, rows.len())).fg(groups::MUTED),
        Expanded::new(Table::new(columns, rows, &ListState::new()).scrollbar(true)),
    ]
}

fn structure_row(group: &str, n: &Node) -> Vec<Line> {
    vec![
        Line::from_spans([Span::hl(group.to_owned(), groups::MUTED)]),
        Line::raw(n.label.clone()),
        Line::from_spans([Span::hl(format!("{:?}", n.kind), groups::MUTED)]),
        Line::from_spans([Span::hl(n.detail.clone().unwrap_or_default(), groups::MUTED)]),
    ]
}

fn query_tab(ws: &Ws, close_it: &Rc<dyn Fn()>) -> Column {
    let (run_ws, buf_ws, close_it) = (ws.clone(), ws.clone(), close_it.clone());
    col![
        row![
            Text::new(" "),
            Button::new("▶ Run (F5)").fg(groups::SUCCESS).on_press(move || run_query_tab(&run_ws)),
            Text::new("  "),
            Button::new("Open in a query buffer").on_press(move || {
                let text = buf_ws.query.text();
                let conn = buf_ws.conn.clone();
                close_it();
                report(
                    buffer::open_query(&conn)
                        .and_then(|()| if text.trim().is_empty() { Ok(()) } else { buffer::append(&text) }),
                );
            }),
            Text::new("   results show in the Data tab").fg(groups::MUTED),
        ],
        Expanded::new(
            Container::new(
                TextArea::new(&ws.query)
                    .placeholder("SELECT … / GET key / consume topic … (several, one per statement)")
            )
            .title(" Statements ")
            .title_pos(EdgeAlign::Left)
            .title_hl(groups::MUTED)
            .focus_hl(groups::ACCENT)
        ),
    ]
}

fn info_tab(ws: &Ws) -> Column {
    let field = |k: &str, v: String| {
        Box::new(Text::from_line(Line::from_spans([Span::hl(format!(" {k:<14}"), groups::MUTED), Span::raw(v)])))
            as Element
    };
    let mut items: Vec<Element> = vec![field("connection", ws.conn.name.clone())];
    if ws.conn.kind != ConnType::None {
        items.push(field("type", ws.conn.kind.label().to_owned()));
    }
    if let Some((_, d)) = drivers::for_url(&ws.url) {
        items.push(field("driver", format!("{} ({})", d.name, d.schemes.join(", "))));
    }
    items.push(field("URL", ws.conn.display_url()));
    items.push(field("source", crate::form::origin_name(ws.conn.origin).to_owned()));
    items.push(field(
        "state",
        if pool::is_open(&ws.conn.url_now()) { "connected".into() } else { "not connected".into() },
    ));
    // What the server says about itself (the tree's top-level facts).
    if let Some(Load::Ready(roots)) = ws.loads.borrow().get(&Vec::<String>::new()).cloned() {
        items.push(field("top level", format!("{} entries", roots.len())));
        for r in roots.iter().filter(|r| r.kind == NodeKind::Info) {
            items.push(field(&r.label, r.detail.clone().unwrap_or_default()));
        }
    }
    Column::new(items)
}

fn status_line(ws: &Ws) -> Line {
    let mut line = Line::from_spans([Span::hl(
        " Click or <Tab> through anything · double-click an object for its data · F5 refresh / run · <Esc> close",
        groups::MUTED,
    )]);
    if let Some(run) = ws.run.borrow().as_ref() {
        let (s, g) = run_summary(run);
        line = line.push(Span::hl(format!("   {s}"), g));
    }
    line
}

/// Open the workspace of the connection named `name` (or the current
/// buffer's, or one picked).
pub fn open_named(name: Option<&str>) -> Result<()> {
    match name {
        Some(n) => {
            let conn =
                connections::resolve(n).ok_or_else(|| crate::state::invalid(format!("no connection \"{n}\"")))?;
            open(&conn)
        },
        None => match connections::of_buffer(wl_nvim::Buffer::current()) {
            Some(c) => open(&c),
            None => crate::query::pick(|c| report(open(&c))),
        },
    }
}
