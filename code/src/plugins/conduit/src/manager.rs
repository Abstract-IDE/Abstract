//! `:Conduit`: the manager, like `:Abspm` — every connection with its type,
//! driver, state and source, and what can be done with it (test, connect,
//! add, edit, copy, delete, open its query buffer, show it in the
//! sidebar); the drivers this build has; and this session's runs, to look
//! at again or run again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use chrono::{DateTime, Local};
use wp_ui::prelude::*;
use wp_ui::theme::groups;
use wp_ui::view::{ColWidth, TableColumn};

use crate::connections::{self, Connection, Origin};
use crate::form::{self, Mode};
use crate::probe::{self, Outcome};
use crate::run::{Run, RunState};
use crate::state::{message, report};
use crate::{buffer, drivers, grid, hl, pool, prompt, results, runtime, sidebar, viewer};

const CONNECTIONS: usize = 0;
const DRIVERS: usize = 1;
const HISTORY: usize = 2;

/// Rows of the bottom panel (the selection's details), fixed so the table
/// keeps its size while the selection moves.
const PANEL_ROWS: u16 = 9;

/// The last test of a connection.
#[derive(Clone)]
enum Test {
    Running,
    Ok { elapsed: std::time::Duration, roots: usize, at: DateTime<Local> },
    Failed { error: String, at: DateTime<Local> },
}

struct Ui {
    surface: Surface,
    /// Bumped by [`refresh`]: the window rebuilds.
    tick: Signal<u64>,
}

thread_local! {
    static UI: ManuallyDrop<RefCell<Option<Ui>>> = const { ManuallyDrop::new(RefCell::new(None)) };
    /// Connection name → its last test (this session).
    static TESTS: ManuallyDrop<RefCell<HashMap<String, Test>>> = ManuallyDrop::new(RefCell::new(HashMap::new()));
}

/// Redraw the manager (if it is open).
pub fn refresh() {
    let tick = UI.with(|u| u.borrow().as_ref().filter(|u| u.surface.is_visible()).map(|u| u.tick.clone()));
    if let Some(t) = tick {
        t.update(|n| *n += 1);
    }
}

/// Open the manager (or bring it back).
pub fn open() -> Result<()> {
    let shown = UI.with(|u| u.borrow().as_ref().is_some_and(|u| u.surface.is_visible()));
    if shown {
        refresh();
        return Ok(());
    }
    build()
}

/// Open or close the manager.
pub fn toggle() -> Result<()> {
    let ui = UI.with(|u| u.borrow_mut().take());
    match ui {
        Some(ui) if ui.surface.is_visible() => {
            ui.surface.close();
            Ok(())
        },
        _ => build(),
    }
}

fn close() {
    if let Some(ui) = UI.with(|u| u.borrow_mut().take()) {
        ui.surface.close();
    }
}

fn test_of(name: &str) -> Option<Test> {
    TESTS.with(|t| t.borrow().get(name).cloned())
}

/// Test `conn` (a fresh connection), showing the outcome in the manager.
pub fn test(conn: &Connection) {
    let name = conn.name.clone();
    TESTS.with(|t| t.borrow_mut().insert(name.clone(), Test::Running));
    refresh();
    probe::test(conn.resolved_url(), move |outcome| {
        let at = Local::now();
        let test = match outcome {
            Outcome::Ok { elapsed, roots } => Test::Ok { elapsed, roots, at },
            Outcome::Failed(error) => Test::Failed { error, at },
        };
        TESTS.with(|t| t.borrow_mut().insert(name, test));
        refresh();
    });
}

/// Connect `conn` (into the shared pool) or, when connected, disconnect it.
fn toggle_connection(conn: &Connection) {
    let url = conn.url_now();
    if pool::is_open(&url) {
        runtime::task(async move { pool::close(&url).await }, |()| {
            refresh();
            sidebar::changed();
        });
        return;
    }
    let url = conn.resolved_url();
    let name = conn.name.clone();
    TESTS.with(|t| t.borrow_mut().insert(name.clone(), Test::Running));
    refresh();
    let started = std::time::Instant::now();
    runtime::task(async move { pool::get(&url).await.map(|_| ()) }, move |res| {
        let at = Local::now();
        let test = match res {
            Ok(()) => Test::Ok { elapsed: started.elapsed(), roots: 0, at },
            Err(e) => Test::Failed { error: e.to_string(), at },
        };
        TESTS.with(|t| t.borrow_mut().insert(name, test));
        refresh();
        sidebar::changed();
    });
}

/// After connections changed: the manager, the sidebar.
fn changed() {
    refresh();
    sidebar::changed();
}

/// Add a connection (the form), the driver at `driver` chosen.
pub fn add(driver: Option<usize>) -> Result<()> {
    form::open(Mode::New, None, driver, |name| {
        message(&format!("saved \"{name}\""), Level::Success);
        changed();
    })
}

/// Edit `conn` (a saved one), or save an editable copy of one from the
/// config, `g:dbs` or `$DATABASE_URL`.
pub fn edit(conn: &Connection) -> Result<()> {
    let mode = if conn.origin == Origin::Saved { Mode::Edit(conn.name.clone()) } else { Mode::New };
    form::open(mode, Some(conn), None, |name| {
        message(&format!("saved \"{name}\""), Level::Success);
        changed();
    })
}

fn duplicate(conn: &Connection) -> Result<()> {
    form::open(Mode::New, Some(conn), None, |name| {
        message(&format!("saved \"{name}\""), Level::Success);
        changed();
    })
}

fn delete(conn: &Connection) -> Result<()> {
    if conn.origin != Origin::Saved {
        message(
            &format!("\"{}\" comes from {}: change it there", conn.name, form::origin_name(conn.origin)),
            Level::Warn,
        );
        return Ok(());
    }
    let conn = conn.clone();
    prompt::confirm(&format!("Delete the connection \"{}\"?", conn.name), move || {
        report(connections::delete(&conn.name));
        connections::forget_password(&conn.name);
        let url = conn.url_now();
        runtime::task(async move { pool::close(&url).await }, |()| changed());
    })
}

/// One connection's row.
fn connection_row(c: &Connection) -> Vec<Line> {
    let open = pool::is_open(&c.url_now());
    let (state, state_hl) = match (test_of(&c.name), open) {
        (Some(Test::Running), _) => ("testing…".to_owned(), groups::ACCENT),
        (_, true) => ("● connected".to_owned(), groups::SUCCESS),
        (Some(Test::Ok { elapsed, .. }), _) => (format!("✓ {}", grid::format_duration(elapsed)), groups::SUCCESS),
        (Some(Test::Failed { error, .. }), _) => {
            (format!("✗ {}", error.lines().next().unwrap_or_default()), groups::ERROR)
        },
        (None, false) => (String::new(), groups::MUTED),
    };
    let kind_hl = hl::of_type(c.kind);
    let name_hl = if c.driver_name().is_none() { groups::ERROR } else { kind_hl.unwrap_or(groups::NORMAL) };
    vec![
        Line::from_spans([Span::hl(c.name.clone(), name_hl)]),
        Line::from_spans([Span::hl(
            if c.kind == connections::ConnType::None { "" } else { c.kind.label() },
            kind_hl.unwrap_or(groups::MUTED),
        )]),
        Line::from_spans([Span::hl(c.driver_name().unwrap_or("no driver"), groups::NORMAL)]),
        Line::from_spans([Span::hl(state, state_hl)]),
        Line::from_spans([Span::hl(form::origin_name(c.origin), groups::MUTED)]),
        Line::from_spans([Span::hl(c.display_url(), groups::MUTED)]),
    ]
}

/// A labelled line of the details panel.
fn field(k: &str, v: impl Into<String>, group: &str) -> Line {
    Line::from_spans([Span::hl(format!(" {k:<11}"), groups::MUTED), Span::hl(v.into(), group)])
}

fn connection_details(c: &Connection) -> Vec<Line> {
    let mut out = vec![Line::from_spans([
        Span::hl(format!(" {}", c.name), groups::TITLE),
        Span::hl(
            if c.kind == connections::ConnType::None { String::new() } else { format!("  {}", c.kind.label()) },
            hl::of_type(c.kind).unwrap_or(groups::MUTED),
        ),
    ])];
    out.push(field("URL", c.display_url(), groups::NORMAL));
    match drivers::for_url(&c.url_now()) {
        Some((_, d)) => out.push(field("driver", format!("{} ({})", d.name, d.schemes.join(", ")), groups::NORMAL)),
        None => out.push(field("driver", "none takes this URL (:Conduit drivers lists them)", groups::ERROR)),
    }
    let source = match c.origin {
        Origin::Saved => "saved (e edits it, d deletes it)".to_owned(),
        o => format!("{} (e saves an editable copy)", form::origin_name(o)),
    };
    out.push(field("source", source, groups::NORMAL));
    if c.ask_password {
        out.push(field("password", "asked once per session, not saved", groups::NORMAL));
    }
    if let Ok(dir) = buffer::data_dir() {
        out.push(field("queries", dir.join("queries").display().to_string(), groups::MUTED));
    }
    match test_of(&c.name) {
        Some(Test::Running) => out.push(field("test", "running…", groups::ACCENT)),
        Some(Test::Ok { elapsed, roots, at }) => out.push(field(
            "test",
            format!(
                "✓ connected in {} at {}{}",
                grid::format_duration(elapsed),
                at.format("%H:%M:%S"),
                if roots > 0 { format!(" · {roots} at the top of its tree") } else { String::new() }
            ),
            groups::SUCCESS,
        )),
        Some(Test::Failed { error, at }) => {
            out.push(field("test", format!("✗ failed at {}", at.format("%H:%M:%S")), groups::ERROR));
            out.extend(error.lines().map(|l| Line::from_spans([Span::hl(format!("   {l}"), groups::ERROR)])));
        },
        None => out.push(field("test", "not tested (t tests it)", groups::MUTED)),
    }
    out
}

fn driver_details(d: &crate::core::DriverInfo) -> Vec<Line> {
    let mut out = vec![
        Line::from_spans([Span::hl(format!(" {}", d.name), groups::TITLE)]),
        field("schemes", d.schemes.join(", "), groups::NORMAL),
        field("example", d.example, groups::NORMAL),
    ];
    out.extend(d.help.lines().map(|l| Line::raw(format!(" {l}"))));
    out
}

/// A run's one-line summary and its highlight.
fn run_summary(r: &Run) -> (String, &'static str) {
    let rows: usize = r
        .blocks
        .iter()
        .flat_map(|b| &b.outputs)
        .map(|o| match o {
            crate::core::Output::Table(t) => t.rows.len(),
            crate::core::Output::Messages(m) => m.len(),
            _ => 0,
        })
        .sum();
    match r.state {
        RunState::Failed => {
            let e = r.connect_error.clone().or_else(|| r.blocks.iter().find_map(|b| b.error.clone()));
            (format!("✗ {}", e.unwrap_or_default().lines().next().unwrap_or_default()), groups::ERROR)
        },
        RunState::Stopped => (format!("■ stopped · {rows} rows"), groups::WARN),
        _ => (format!("✓ {} statements · {rows} rows", r.blocks.len()), groups::SUCCESS),
    }
}

fn history_row(r: &Run) -> Vec<Line> {
    let first = r
        .blocks
        .first()
        .map(|b| b.statement.lines().next().unwrap_or_default().to_owned())
        .unwrap_or_default();
    let more = if r.blocks.len() > 1 { format!(" (+{})", r.blocks.len() - 1) } else { String::new() };
    let (summary, hl_) = run_summary(r);
    let took: std::time::Duration = r.blocks.iter().filter_map(|b| b.elapsed).sum();
    vec![
        Line::from_spans([Span::hl(r.at.format("%H:%M:%S").to_string(), groups::MUTED)]),
        Line::from_spans([Span::hl(r.conn.name.clone(), hl::of_type(r.conn.kind).unwrap_or(groups::NORMAL))]),
        Line::from_spans([Span::raw(format!("{first}{more}"))]),
        Line::from_spans([Span::hl(summary, hl_)]),
        Line::from_spans([Span::hl(grid::format_duration(took), groups::MUTED)]),
    ]
}

fn header() -> Line {
    let conns = connections::all();
    let open = conns.iter().filter(|c| pool::is_open(&c.url_now())).count();
    let mut line = Line::from_spans([
        Span::hl(" Conduit ", groups::TITLE),
        Span::hl(
            format!(" {} connections · {open} connected · {} drivers", conns.len(), drivers::all().len()),
            groups::MUTED,
        ),
    ]);
    if results::is_running() {
        line = line.push(Span::hl(" · running…", groups::ACCENT));
    }
    line
}

/// The tab's keys, in aligned columns.
fn hints(pairs: Vec<(&str, &str)>) -> Row {
    row![Text::new(" "), Expanded::new(KeyHints::new(pairs).grid(true))]
}

/// The selection's details, scrolled (J/K, <C-d>/<C-u>).
fn panel(lines: Vec<Line>, scroll: &Signal<u16>) -> Element {
    let column =
        Column::new(lines.into_iter().map(|l| Box::new(Text::from_line(l).wrap(Wrap::Word)) as Element).collect());
    Box::new(SizedBox::new(u16::MAX, PANEL_ROWS).child(ScrollView::new(scroll.clone(), column)))
}

/// What the window lists, in display order (for the keys).
#[derive(Default)]
struct Shown {
    connections: Vec<Connection>,
    drivers: Vec<crate::core::DriverInfo>,
    runs: Vec<Run>,
}

fn build() -> Result<()> {
    let tick = Signal::new(0u64);
    let tab = Signal::new(CONNECTIONS);
    let lists = [ListState::new(), ListState::new(), ListState::new()];
    let scroll = Signal::new(0u16);
    let shown: Rc<RefCell<Shown>> = Rc::new(RefCell::new(Shown::default()));
    // The selection the panel shows, to scroll back up for another one.
    let last: Rc<RefCell<(usize, usize)>> = Rc::new(RefCell::new((usize::MAX, usize::MAX)));

    let surface = Surface::float(PopupOptions {
        title: Some(" Databases & brokers ".into()),
        size: Size::ratio(0.85, 0.85),
        backdrop: crate::state::with_config(|c| c.backdrop),
        ..Default::default()
    })?
    // The table (after the tabs) takes j/k from the start.
    .initial_focus(1);
    let surface = surface.show({
        let (tick, tab, lists, scroll, shown, last) =
            (tick.clone(), tab.clone(), lists.clone(), scroll.clone(), shown.clone(), last.clone());
        move || {
            tick.get();
            let t = tab.get();
            let list = &lists[t];
            let (columns, table_rows, details, hint_rows): (Vec<TableColumn>, Vec<Vec<Line>>, Vec<Line>, Vec<Row>) =
                match t {
                    CONNECTIONS => {
                        let conns = connections::all();
                        let sel = list.selected.get().min(conns.len().saturating_sub(1));
                        let details = conns.get(sel).map(connection_details).unwrap_or_else(|| {
                            vec![Line::from_spans([Span::hl(" No connections yet: a adds one", groups::MUTED)])]
                        });
                        let rows = conns.iter().map(connection_row).collect();
                        shown.borrow_mut().connections = conns;
                        (
                            vec![
                                TableColumn::new("connection").width(ColWidth::Flex(2)),
                                TableColumn::new("type").width(ColWidth::Fixed(12)),
                                TableColumn::new("driver").width(ColWidth::Flex(2)),
                                TableColumn::new("state").width(ColWidth::Flex(3)),
                                TableColumn::new("source").width(ColWidth::Fixed(14)),
                                TableColumn::new("URL").width(ColWidth::Flex(4)),
                            ],
                            rows,
                            details,
                            vec![hints(vec![
                                ("<CR>", "open workspace"),
                                ("b", "query buffer"),
                                ("a", "add"),
                                ("e", "edit"),
                                ("D", "duplicate"),
                                ("d", "delete"),
                                ("t", "test"),
                                ("T", "test all"),
                                ("c", "connect / disconnect"),
                                ("X", "disconnect all"),
                                ("s", "show in sidebar"),
                                ("y", "copy URL"),
                                ("?", "driver help"),
                                ("1 2 3", "tabs"),
                                ("J K", "scroll details"),
                                ("q", "close"),
                            ])],
                        )
                    },
                    DRIVERS => {
                        let ds = drivers::all();
                        let sel = list.selected.get().min(ds.len().saturating_sub(1));
                        let details = ds.get(sel).map(driver_details).unwrap_or_default();
                        let rows = ds
                            .iter()
                            .map(|d| {
                                vec![
                                    Line::from_spans([Span::hl(d.name, groups::NORMAL)]),
                                    Line::from_spans([Span::hl(format!("{:?}", d.kind), groups::MUTED)]),
                                    Line::from_spans([Span::hl(d.schemes.join(" "), groups::NORMAL)]),
                                    Line::from_spans([Span::hl(d.example, groups::MUTED)]),
                                ]
                            })
                            .collect();
                        shown.borrow_mut().drivers = ds;
                        (
                            vec![
                                TableColumn::new("driver").width(ColWidth::Flex(2)),
                                TableColumn::new("kind").width(ColWidth::Fixed(11)),
                                TableColumn::new("URL schemes").width(ColWidth::Flex(3)),
                                TableColumn::new("example").width(ColWidth::Flex(4)),
                            ],
                            rows,
                            details,
                            vec![hints(vec![
                                ("<CR> a", "new connection with it"),
                                ("?", "its commands"),
                                ("1 2 3", "tabs"),
                                ("J K", "scroll details"),
                                ("q", "close"),
                            ])],
                        )
                    },
                    _ => {
                        let runs = results::history();
                        let sel = list.selected.get().min(runs.len().saturating_sub(1));
                        let details = runs
                            .get(sel)
                            .map(|r| grid::draw(r, crate::state::with_config(|c| c.max_column_width)).lines)
                            .unwrap_or_else(|| {
                                vec![Line::from_spans([Span::hl(" Nothing has run yet", groups::MUTED)])]
                            });
                        let rows = runs.iter().map(history_row).collect();
                        shown.borrow_mut().runs = runs;
                        (
                            vec![
                                TableColumn::new("at").width(ColWidth::Fixed(9)),
                                TableColumn::new("connection").width(ColWidth::Flex(2)),
                                TableColumn::new("statement").width(ColWidth::Flex(5)),
                                TableColumn::new("result").width(ColWidth::Flex(3)),
                                TableColumn::new("took").width(ColWidth::Fixed(9)),
                            ],
                            rows,
                            details,
                            vec![hints(vec![
                                ("<CR>", "show its results"),
                                ("r", "run again"),
                                ("e", "edit in its query buffer"),
                                ("1 2 3", "tabs"),
                                ("J K", "scroll output"),
                                ("q", "close"),
                            ])],
                        )
                    },
                };
            // Another selection: the panel back at its top.
            let now = (t, list.selected.get_untracked());
            if last.replace(now) != now {
                scroll.set_silent(0);
            }
            let labels = vec![" 1 Connections ".to_owned(), " 2 Drivers ".to_owned(), " 3 History ".to_owned()];
            let mut items: Vec<Element> =
                vec![Box::new(Text::from_line(header())), Box::new(TabBar::new(labels, tab.clone()))];
            items.extend(hint_rows.into_iter().map(|r| Box::new(r) as Element));
            items.push(Box::new(Divider::new()));
            let activate = {
                let (shown, t) = (shown.clone(), t);
                move |i: usize| match t {
                    CONNECTIONS => {
                        let c = shown.borrow().connections.get(i).cloned();
                        if let Some(c) = c {
                            close();
                            report(crate::workspace::open(&c));
                        }
                    },
                    DRIVERS => report(add(Some(i))),
                    _ => {
                        close();
                        report(results::show_past(i));
                    },
                }
            };
            items.push(Box::new(Expanded::new(
                Table::new(columns, table_rows, list).scrollbar(true).on_select(activate),
            )));
            items.push(Box::new(Divider::new()));
            items.push(panel(details, &scroll));
            Column::new(items)
        }
    })?;

    keys(&surface, &tab, &lists, &scroll, &shown)?;
    UI.with(|u| *u.borrow_mut() = Some(Ui { surface, tick }));
    Ok(())
}

fn keys(
    surface: &Surface,
    tab: &Signal<usize>,
    lists: &[ListState; 3],
    scroll: &Signal<u16>,
    shown: &Rc<RefCell<Shown>>,
) -> Result<()> {
    // The selected item of the current tab.
    let selected = {
        let (tab, lists) = (tab.clone(), lists.clone());
        Rc::new(move || (tab.get_untracked(), lists[tab.get_untracked()].selected.get_untracked()))
    };
    let conn = {
        let (selected, shown) = (selected.clone(), shown.clone());
        Rc::new(move || {
            let (t, i) = selected();
            (t == CONNECTIONS).then(|| shown.borrow().connections.get(i).cloned()).flatten()
        })
    };
    let on = |lhs: &str, f: Rc<dyn Fn()>| surface.on_key(lhs, move || f());

    on("q", Rc::new(close))?;
    for (lhs, t) in [("1", CONNECTIONS), ("2", DRIVERS), ("3", HISTORY)] {
        let tab = tab.clone();
        on(lhs, Rc::new(move || tab.set(t)))?;
    }
    for (lhs, delta) in [("J", 1i32), ("K", -1), ("<C-d>", PANEL_ROWS as i32 / 2), ("<C-u>", -(PANEL_ROWS as i32) / 2)]
    {
        let scroll = scroll.clone();
        on(lhs, Rc::new(move || scroll.update(|o| *o = (*o as i32 + delta).max(0) as u16)))?;
    }
    // <CR>: a connection's query buffer, a driver's new connection, a run's
    // results.
    on("<CR>", {
        let (selected, shown, conn) = (selected.clone(), shown.clone(), conn.clone());
        Rc::new(move || match selected() {
            (CONNECTIONS, _) => {
                if let Some(c) = conn() {
                    close();
                    report(crate::workspace::open(&c));
                }
            },
            (DRIVERS, i) => report(add(Some(i))),
            (_, i) => {
                if !shown.borrow().runs.is_empty() {
                    close();
                    report(results::show_past(i));
                }
            },
        })
    })?;
    on("b", {
        let conn = conn.clone();
        Rc::new(move || {
            if let Some(c) = conn() {
                close();
                report(buffer::open_query(&c));
            }
        })
    })?;
    on("a", {
        let selected = selected.clone();
        Rc::new(move || match selected() {
            (DRIVERS, i) => report(add(Some(i))),
            _ => report(add(None)),
        })
    })?;
    on("t", {
        let conn = conn.clone();
        Rc::new(move || {
            if let Some(c) = conn() {
                test(&c);
            }
        })
    })?;
    on("T", {
        let tab = tab.clone();
        Rc::new(move || {
            if tab.get_untracked() == CONNECTIONS {
                for c in connections::all() {
                    test(&c);
                }
            }
        })
    })?;
    on("c", {
        let conn = conn.clone();
        Rc::new(move || {
            if let Some(c) = conn() {
                toggle_connection(&c);
            }
        })
    })?;
    on(
        "X",
        Rc::new(|| {
            for c in connections::all() {
                let url = c.url_now();
                if pool::is_open(&url) {
                    runtime::task(async move { pool::close(&url).await }, |()| changed());
                }
            }
        }),
    )?;
    on("e", {
        let (selected, shown, conn) = (selected.clone(), shown.clone(), conn.clone());
        Rc::new(move || match selected() {
            (CONNECTIONS, _) => {
                if let Some(c) = conn() {
                    report(edit(&c));
                }
            },
            (HISTORY, i) => {
                let run = shown.borrow().runs.get(i).cloned();
                if let Some(r) = run {
                    close();
                    report(buffer::open_query(&r.conn).and_then(|()| {
                        let text: Vec<String> = r.statements();
                        buffer::append(&text.join(";\n\n"))
                    }));
                }
            },
            _ => {},
        })
    })?;
    on("D", {
        let conn = conn.clone();
        Rc::new(move || {
            if let Some(c) = conn() {
                report(duplicate(&c));
            }
        })
    })?;
    on("d", {
        let conn = conn.clone();
        Rc::new(move || {
            if let Some(c) = conn() {
                report(delete(&c));
            }
        })
    })?;
    on("s", {
        let conn = conn.clone();
        Rc::new(move || {
            if let Some(c) = conn() {
                close();
                report(sidebar::reveal(&c.name));
            }
        })
    })?;
    on("y", {
        let conn = conn.clone();
        Rc::new(move || {
            if let Some(c) = conn() {
                // As configured (`$VAR`s kept): no secret is copied that
                // wasn't written there.
                let _ = wl_nvim::vimscript::call::<i64>("setreg", ("\"", c.url.as_str()));
                let _ = wl_nvim::vimscript::call::<i64>("setreg", ("+", c.url.as_str()));
                message(&format!("copied {}", c.display_url()), Level::Info);
            }
        })
    })?;
    on("r", {
        let selected = selected.clone();
        Rc::new(move || {
            if let (HISTORY, i) = selected() {
                close();
                report(results::rerun_past(i));
            }
        })
    })?;
    on("?", {
        let (selected, shown, conn) = (selected.clone(), shown.clone(), conn.clone());
        Rc::new(move || match selected() {
            (CONNECTIONS, _) => {
                if let Some(c) = conn() {
                    report(sidebar::driver_help(&c));
                }
            },
            (DRIVERS, i) => {
                if let Some(d) = shown.borrow().drivers.get(i).copied() {
                    report(sidebar::show_driver(d));
                }
            },
            _ => report(viewer::show("Conduit", "1/2/3 switch tabs; the keys are listed above the table.", None)),
        })
    })?;
    Ok(())
}
