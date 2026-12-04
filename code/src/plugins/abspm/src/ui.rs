//! `:Abspm`: every plugin with its state, what loaded it and when; and the
//! operations (install, check for updates and review them, apply, restore,
//! build, clean) with their progress, live.

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::rc::Rc;

use wl_nvim::{Command, CommandArgs, Complete, Nargs, vimscript};
use wp_ui::prelude::*;
use wp_ui::theme::groups;
use wp_ui::view::{ColWidth, TableColumn, TextAlign};

use crate::manager::{self, Reason, Status};
use crate::ops::{self, Kind, Progress};
use crate::spec::{Source, short};

type Result<T, E = String> = std::result::Result<T, E>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    State,
    Time,
}

struct Ui {
    surface: Surface,
    /// Bumped by [`refresh`]: the window rebuilds from the state.
    tick: Signal<u64>,
}

thread_local! {
    static UI: ManuallyDrop<RefCell<Option<Ui>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

/// Redraw the window (if it is open) from the current state.
pub fn refresh() {
    let tick = UI.with(|u| u.borrow().as_ref().filter(|u| u.surface.is_visible()).map(|u| u.tick.clone()));
    if let Some(t) = tick {
        t.update(|n| *n += 1);
    }
}

const SUBCOMMANDS: &[&str] =
    &["sync", "install", "update", "restore", "build", "clean", "load", "uninstall", "profile"];

pub fn register_command() -> wl_nvim::Result<()> {
    Command::new("Abspm")
        .nargs(Nargs::Any)
        .bang()
        .desc("abspm: plugins (install, update, restore, build, clean, load, profile)")
        .complete(Complete::Fn(Box::new(|lead, line, _| complete(lead, line))))
        .create(|args: CommandArgs| {
            if let Err(e) = run(&args.fargs, args.bang) {
                manager::notify_error(&format!("[abspm] {e}"));
            }
        })
}

fn complete(lead: &str, line: &str) -> Vec<String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let typing_first = words.len() == 1 || (words.len() == 2 && !line.ends_with(' '));
    if typing_first {
        return SUBCOMMANDS.iter().filter(|s| s.starts_with(lead)).map(|s| s.to_string()).collect();
    }
    crate::plugins().into_iter().map(|p| p.name).filter(|n| n.starts_with(lead)).collect()
}

/// `force` (`:Abspm!`): no confirmation for uninstall and clean.
fn run(args: &[String], force: bool) -> Result<(), String> {
    let (sub, names) = match args.split_first() {
        Some((s, rest)) => (s.as_str(), rest),
        None => ("", &[][..]),
    };
    match sub {
        "" | "status" => open(Sort::State),
        "profile" => open(Sort::Time),
        "install" => start(Kind::Install, names),
        "update" => start(Kind::Check, names),
        "restore" => start(Kind::Restore, names),
        "build" => start(Kind::Build, names),
        "clean" => clean(force),
        "sync" => {
            open(Sort::State)?;
            ops::sync()
        },
        "uninstall" => {
            if names.is_empty() {
                return Err("uninstall what? :Abspm uninstall {plugin}".into());
            }
            for n in names {
                let id =
                    manager::with(|s| s.index.get(n).copied()).flatten().ok_or_else(|| format!("no plugin `{n}`"))?;
                uninstall(id, force)?;
            }
            Ok(())
        },
        "load" => {
            if names.is_empty() {
                return Err("load what? :Abspm load {plugin}".into());
            }
            for n in names {
                manager::load_named(n, Reason::Manual)?;
            }
            refresh();
            Ok(())
        },
        other => Err(format!("unknown subcommand `{other}`; one of: {}", SUBCOMMANDS.join(", "))),
    }
}

fn start(kind: Kind, names: &[String]) -> Result<(), String> {
    let ids = ops::targets(kind, names)?;
    open(Sort::State)?;
    ops::start(kind, ids)
}

fn clean(force: bool) -> Result<(), String> {
    if let Some(k) = ops::running() {
        return Err(format!("not while {}", verb(k)));
    }
    let strays = ops::strays();
    if strays.is_empty() {
        manager::notify_info("[abspm] nothing to clean");
        return Ok(());
    }
    let list: Vec<String> = strays.iter().map(|d| format!("  {}", d.display())).collect();
    let msg = format!("Delete these directories (no declared plugin uses them)?\n{}", list.join("\n"));
    if !force && !ask(&msg, "&Delete\n&Keep")? {
        return Ok(());
    }
    let errors = ops::clean(&strays);
    if errors.is_empty() {
        manager::notify_info(&format!("[abspm] deleted {} directories", strays.len()));
    } else {
        manager::notify_error(&format!("[abspm] clean:\n{}", errors.join("\n")));
    }
    refresh();
    Ok(())
}

/// Open the window (or bring it back), sorted by state or by load time.
fn open(sort: Sort) -> Result<(), String> {
    ops::rescan();
    let shown = UI.with(|u| u.borrow().as_ref().is_some_and(|u| u.surface.is_visible()));
    if shown {
        refresh();
        return Ok(());
    }
    build(sort).map_err(|e| e.to_string())
}

/// One row: the plugin and what to show.
struct PluginRow {
    id: usize,
    /// The name's highlight: the plugin's state at a glance.
    name_hl: &'static str,
    name: String,
    state: (String, &'static str),
    version: String,
    time: String,
}

fn rows(sort: Sort) -> Vec<PluginRow> {
    let mut rows = manager::with(|s| {
        s.plugins
            .iter()
            .enumerate()
            .map(|(id, p)| {
                let progress = ops::progress(id);
                let name_hl = match (&progress, p.status) {
                    (Some(Progress::Running | Progress::Queued), _) => groups::ACCENT,
                    (Some(Progress::Failed(_)), _) => groups::ERROR,
                    (Some(Progress::Update { .. }), _) => groups::WARN,
                    (_, Status::Missing) => groups::ERROR,
                    (_, Status::Loaded) if !p.dir.is_dir() => groups::ERROR,
                    (_, Status::Loaded) => groups::NORMAL,
                    _ => groups::MUTED,
                };
                let state = match progress {
                    Some(Progress::Queued) => ("queued".into(), groups::MUTED),
                    Some(Progress::Running) => (format!("{}…", ops::running().map_or("working", verb)), groups::ACCENT),
                    Some(Progress::Failed(e)) => (e.lines().next().unwrap_or("failed").to_string(), groups::ERROR),
                    Some(Progress::Update { log, .. }) => {
                        let breaking = log.iter().any(|c| c.breaking());
                        let n = log.len();
                        let what = if n == 0 {
                            "moved".to_string()
                        } else {
                            format!("{n} new commit{}", if n == 1 { "" } else { "s" })
                        };
                        (
                            format!("{what}{}", if breaking { " · breaking" } else { "" }),
                            if breaking { groups::ERROR } else { groups::WARN },
                        )
                    },
                    Some(Progress::Done(msg)) if p.status != Status::Loaded => (msg, groups::SUCCESS),
                    _ => match (&p.status, &p.reason) {
                        (Status::Missing, _) => ("not installed".into(), groups::ERROR),
                        (Status::Loaded, _) if !p.dir.is_dir() => {
                            ("files deleted (I reinstalls)".into(), groups::ERROR)
                        },
                        (Status::Loaded, Some(r)) => (r.to_string(), groups::NORMAL),
                        _ if !p.lazy => ("startup".into(), groups::MUTED),
                        _ => (p.triggers(), groups::MUTED),
                    },
                };
                let version = match (s.lock.get(p.name()), &p.spec.source) {
                    (_, Source::Dir(_)) => "local".to_string(),
                    (Some(e), _) => {
                        let at = e.tag.as_deref().or(e.branch.as_deref()).unwrap_or("");
                        format!("{at} {}", short(&e.commit, 7)).trim().to_string()
                    },
                    (None, _) => p.spec.version.to_string(),
                };
                let time = if p.status == Status::Loaded {
                    format!("{:.2}", p.time.as_secs_f64() * 1000.0)
                } else {
                    String::new()
                };
                let rank = match (&p.status, ops::progress(id)) {
                    (_, Some(Progress::Update { .. } | Progress::Failed(_))) => 0,
                    (Status::Missing, _) => 1,
                    (Status::Loaded | Status::Loading, _) => 2,
                    _ => 3,
                };
                (rank, p.time, PluginRow { id, name_hl, name: p.spec.name.clone(), state, version, time })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    match sort {
        Sort::State => {
            rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.name.to_lowercase().cmp(&b.2.name.to_lowercase())))
        },
        Sort::Time => rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.name.cmp(&b.2.name))),
    }
    rows.into_iter().map(|(_, _, r)| r).collect()
}

fn verb(k: Kind) -> &'static str {
    match k {
        Kind::Install => "installing",
        Kind::Check => "fetching",
        Kind::Apply => "updating",
        Kind::Restore => "restoring",
        Kind::Build => "building",
    }
}

fn header() -> Line {
    let st = crate::stats();
    let mut line = Line::from_spans([
        Span::hl(" abspm ", groups::TITLE),
        Span::hl(
            format!(
                " {} plugins · {} loaded · startup {:.1} ms",
                st.count,
                st.loaded,
                st.startup.as_secs_f64() * 1000.0
            ),
            groups::MUTED,
        ),
    ]);
    if let Some(k) = ops::running() {
        line = line.push(Span::hl(format!(" · {}…", verb(k)), groups::ACCENT));
    } else if ops::pending_updates() > 0 {
        line = line.push(Span::hl(format!(" · {} updates to review (a: apply)", ops::pending_updates()), groups::WARN));
    }
    let errors = manager::with(|s| s.spec_errors.len()).unwrap_or(0);
    if errors > 0 {
        line = line.push(Span::hl(format!(" · {errors} spec errors"), groups::ERROR));
    }
    line
}

/// What the selected plugin is: source, revision, dependencies, the update
/// waiting for it.
fn details(id: usize) -> Vec<Line> {
    let Some(mut lines) = manager::with(|s| {
        let p = &s.plugins[id];
        let mut out = Vec::new();
        let field = |k: &str, v: String| Line::from_spans([Span::hl(format!(" {k:<9}"), groups::MUTED), Span::raw(v)]);
        let source = match &p.spec.source {
            Source::Git(url) => url.clone(),
            Source::Dir(d) => d.clone(),
        };
        out.push(Line::from_spans([
            Span::hl(format!(" {}", p.spec.name), groups::TITLE),
            Span::hl(format!("  {source}"), groups::MUTED),
        ]));
        // Where it stands in this session.
        let state = match (p.status, &p.reason) {
            (Status::Missing, _) => Span::hl("not installed (i installs it)", groups::ERROR),
            (Status::Loaded | Status::Loading, Some(r)) => {
                Span::hl(format!("loaded by {r} in {:.2} ms", p.time.as_secs_f64() * 1000.0), groups::SUCCESS)
            },
            _ if p.lazy => Span::hl("not loaded yet (l loads it)", groups::MUTED),
            _ => Span::hl("not loaded", groups::MUTED),
        };
        out.push(Line::from_spans([Span::hl(format!(" {:<9}", "state"), groups::MUTED), state]));
        let locked = s.lock.get(p.name()).map(|e| e.commit.clone());
        let lock = locked.as_ref().map(|c| format!(" · locked at {}", short(c, 12))).unwrap_or_default();
        out.push(field("follows", format!("{}{lock}", p.spec.version)));
        // The spec changed since the plugin was locked.
        if let Some(e) = s.lock.get(p.name()) {
            let changed = match &p.spec.source {
                Source::Git(url) if !e.source.is_empty() && e.source != *url => {
                    Some(format!("source was {}", e.source))
                },
                _ if !e.follows.is_empty() && e.follows != p.spec.version.follows() => {
                    Some(format!("locked while following {}", e.follows))
                },
                _ => None,
            };
            if let Some(what) = changed {
                out.push(Line::from_spans([
                    Span::hl(format!(" {:<9}", "spec"), groups::MUTED),
                    Span::hl(format!("changed: {what} (u checks, a applies)"), groups::WARN),
                ]));
            }
        }
        // What is checked out, flagged when it isn't the locked commit.
        if let Some(head) = crate::git::head(&p.dir) {
            let head_short = short(&head, 12);
            let line = match &locked {
                Some(l) if *l != head => {
                    Span::hl(format!("{head_short} (not the locked commit; r restores it)"), groups::WARN)
                },
                _ => Span::raw(head_short.to_string()),
            };
            out.push(Line::from_spans([Span::hl(format!(" {:<9}", "on disk"), groups::MUTED), line]));
        }
        if p.implicit {
            out.push(field("added", "as a dependency (not declared on its own)".into()));
        }
        if !p.deps.is_empty() {
            out.push(field(
                "deps",
                p.deps.iter().map(|&d| s.plugins[d].spec.name.as_str()).collect::<Vec<_>>().join(", "),
            ));
        }
        if p.lazy {
            out.push(field("loads on", p.triggers()));
        }
        if let Some(e) = &p.error {
            out.push(Line::from_spans([Span::hl(format!(" {e}"), groups::ERROR)]));
        }
        out
    }) else {
        return Vec::new();
    };
    let dir = manager::with(|s| s.plugins[id].dir.display().to_string()).unwrap_or_default();
    match ops::progress(id) {
        Some(Progress::Update { target, log }) => {
            let at = target.tag.clone().or(target.branch.clone()).unwrap_or_default();
            lines.push(Line::from_spans([Span::hl(
                format!(" update → {at} {}", short(&target.commit, 12)),
                groups::WARN,
            )]));
            for c in log.iter().take(40) {
                let hl = if c.breaking() { groups::ERROR } else { groups::NORMAL };
                lines.push(Line::from_spans([
                    Span::hl(format!("   {} ", c.short), groups::ACCENT),
                    Span::hl(c.subject.clone(), hl),
                    Span::hl(format!("  {}", c.when), groups::MUTED),
                ]));
            }
        },
        Some(Progress::Done(msg)) => lines.push(Line::from_spans([
            Span::hl(format!(" {:<9}", "last"), groups::MUTED),
            Span::hl(msg, groups::SUCCESS),
        ])),
        Some(Progress::Running) => lines.push(Line::from_spans([Span::hl(" working…", groups::ACCENT)])),
        Some(Progress::Failed(e)) => {
            lines.extend(e.lines().map(|l| Line::from_spans([Span::hl(format!(" {l}"), groups::ERROR)])))
        },
        _ => {},
    }
    lines.push(Line::from_spans([Span::hl(format!(" {:<9}", "dir"), groups::MUTED), Span::hl(dir, groups::MUTED)]));
    lines
}

/// Rows of the bottom panel (progress, then the selected plugin). Fixed, so
/// the table keeps its size while the selection moves.
const PANEL_ROWS: usize = 8;

/// The bottom panel: while an operation runs, its progress and latest
/// results; otherwise the selected plugin's details. Cut to [`PANEL_ROWS`].
fn panel(selected: Option<usize>, scroll: &Signal<u16>) -> Element {
    let lines = match ops::batch() {
        Some(b) => return operation(b),
        None => selected.map(details).unwrap_or_default(),
    };
    // Everything, scrolled (J/K, <C-d>/<C-u>, the mouse wheel).
    let column =
        Column::new(lines.into_iter().map(|l| Box::new(Text::from_line(l).wrap(Wrap::Word)) as Element).collect());
    Box::new(SizedBox::new(u16::MAX, PANEL_ROWS as u16).child(ScrollView::new(scroll.clone(), column)))
}

/// `lines` as a column of `rows`, the overflow summed up on the last row.
fn lines_column(mut lines: Vec<Line>, rows: usize) -> Column {
    if lines.len() > rows {
        let more = lines.len() - rows + 1;
        lines.truncate(rows - 1);
        lines.push(Line::from_spans([Span::hl(format!("   … {more} more lines"), groups::MUTED)]));
    }
    Column::new(lines.into_iter().map(|l| Box::new(Text::from_line(l)) as Element).collect())
}

fn operation(b: ops::BatchInfo) -> Element {
    let frac = if b.total == 0 { 0.0 } else { b.done as f32 / b.total as f32 };
    let failed = if b.failed > 0 { format!(" · {} failed", b.failed) } else { String::new() };
    let bar = ProgressBar::new(frac).label(format!(" {} {}/{}{failed} ", verb(b.kind), b.done, b.total));
    let now: Vec<String> = b.running.iter().map(|&id| name(id)).collect();
    let mut lines = vec![Line::from_spans([
        Span::hl(" now   ", groups::MUTED),
        Span::hl(if now.is_empty() { "…".to_string() } else { now.join(", ") }, groups::ACCENT),
    ])];
    for (id, p) in b.recent {
        let (mark, hl, what) = match p {
            Progress::Failed(e) => ("✗", groups::ERROR, e.lines().next().unwrap_or("failed").to_string()),
            Progress::Update { log, .. } => ("↑", groups::WARN, format!("{} new commits", log.len())),
            Progress::Done(msg) => ("✓", groups::SUCCESS, msg),
            _ => continue,
        };
        lines.push(Line::from_spans([
            Span::hl(format!(" {mark} "), hl),
            Span::raw(format!("{:<28}", name(id))),
            Span::hl(what, hl),
        ]));
    }
    Box::new(SizedBox::new(u16::MAX, PANEL_ROWS as u16).child(col![bar, lines_column(lines, PANEL_ROWS - 1)]))
}

fn hints(scope: &str, pairs: Vec<(&str, &str)>) -> Row {
    row![Text::new(format!(" {scope:<7}")).fg(groups::MUTED), Expanded::new(KeyHints::new(pairs))]
}

/// `https://github.com/owner/repo` for a plugin's git source.
fn homepage(id: usize) -> Option<String> {
    manager::with(|s| match &s.plugins[id].spec.source {
        Source::Git(url) if url.starts_with("http") => Some(url.trim_end_matches(".git").to_string()),
        _ => None,
    })
    .flatten()
}

fn build(sort: Sort) -> wp_ui::Result<()> {
    let tick = Signal::new(0u64);
    let sort = Signal::new(sort);
    let list = ListState::new();
    // The details' scroll position, back to the top for another plugin.
    let scroll = Signal::new(0u16);
    let shown: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    // The row the selection was on at the last build: when the rows re-sort
    // (a check moves plugins up), the selection follows its plugin.
    let last_row: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    // The ids in display order, for the keys that act on the selection.
    let order: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));

    let surface = Surface::float(PopupOptions {
        title: Some(" Plugins ".into()),
        size: Size::ratio(0.85, 0.9),
        ..Default::default()
    })?;
    let close = surface.closer();
    let surface = surface.show({
        let (tick, sort, list, order) = (tick.clone(), sort.clone(), list.clone(), order.clone());
        let (scroll, shown, last_row) = (scroll.clone(), shown.clone(), last_row.clone());
        move || {
            tick.get();
            let rows = rows(sort.get());
            *order.borrow_mut() = rows.iter().map(|r| r.id).collect();
            let mut row = list.selected.get().min(rows.len().saturating_sub(1));
            // The cursor did not move but another plugin is under it now: the
            // rows re-sorted. Follow the plugin that was selected.
            if row == last_row.get()
                && let Some(prev) = shown.get()
                && rows.get(row).map(|r| r.id) != Some(prev)
                && let Some(moved) = rows.iter().position(|r| r.id == prev)
            {
                row = moved;
                list.selected.set_silent(moved);
            }
            last_row.set(row);
            let selected = rows.get(row).map(|r| r.id);
            if shown.replace(selected) != selected {
                // Inside the build: silent, or it would re-run this build.
                scroll.set_silent(0);
            }
            let table_rows: Vec<Vec<Line>> = rows
                .into_iter()
                .map(|r| {
                    vec![
                        Line::from_spans([Span::hl(r.name, r.name_hl)]),
                        Line::from_spans([Span::hl(r.state.0, r.state.1)]),
                        Line::from_spans([Span::hl(r.version, groups::MUTED)]),
                        Line::raw(r.time),
                    ]
                })
                .collect();
            let columns = vec![
                TableColumn::new("plugin").width(ColWidth::Flex(2)),
                TableColumn::new("state").width(ColWidth::Flex(3)),
                TableColumn::new("version").width(ColWidth::Flex(2)),
                TableColumn::new(if sort.get() == Sort::Time { "ms ▾" } else { "ms" })
                    .width(ColWidth::Fixed(7))
                    .align(TextAlign::Right),
            ];
            col![
                Text::from_line(header()),
                hints(
                    "plugin",
                    vec![
                        ("u", "check"),
                        ("a", "apply"),
                        ("i", "install"),
                        ("x", "uninstall"),
                        ("r", "restore"),
                        ("b", "build"),
                        ("l", "load"),
                        ("gx", "repo"),
                        ("J/K", "scroll details"),
                    ]
                ),
                hints(
                    "all",
                    vec![
                        ("U", "check"),
                        ("A", "apply"),
                        ("I", "install"),
                        ("R", "restore"),
                        ("B", "build"),
                        ("S", "sync"),
                        ("X", "clean"),
                        ("s", "sort"),
                        ("q", "close"),
                    ]
                ),
                Divider::new(),
                Expanded::new(Table::new(columns, table_rows, &list).scrollbar(true)),
                Divider::new(),
                panel(selected, &scroll),
            ]
        }
    })?;

    let selected = {
        let (list, order) = (list.clone(), order.clone());
        Rc::new(move || order.borrow().get(list.selected.get_untracked()).copied())
    };
    let act = |res: Result<(), String>| {
        if let Err(e) = res {
            manager::notify_error(&format!("[abspm] {e}"));
        }
    };
    // An operation on the selected plugin (lowercase) or on all (uppercase).
    let on_one = |kind: Kind| {
        let selected = selected.clone();
        move || {
            if let Some(id) = selected() {
                act(ops::targets(kind, &[name(id)]).and_then(|ids| {
                    if ids.is_empty() {
                        Err(format!("nothing to do for {} ({})", name(id), verb(kind)))
                    } else {
                        ops::start(kind, ids)
                    }
                }));
            }
        }
    };
    let on_all = |kind: Kind| move || act(ops::targets(kind, &[]).and_then(|ids| ops::start(kind, ids)));
    surface.on_key("q", close)?;
    for (lower, upper, kind) in
        [("u", "U", Kind::Check), ("i", "I", Kind::Install), ("r", "R", Kind::Restore), ("b", "B", Kind::Build)]
    {
        surface.on_key(lower, on_one(kind))?;
        surface.on_key(upper, on_all(kind))?;
    }
    surface.on_key("a", {
        let selected = selected.clone();
        move || {
            if let Some(id) = selected() {
                act(ops::apply_updates(Some(&[id])));
            }
        }
    })?;
    surface.on_key("A", move || act(ops::apply_updates(None)))?;
    surface.on_key("x", {
        let selected = selected.clone();
        move || {
            if let Some(id) = selected() {
                act(uninstall(id, false));
            }
        }
    })?;
    surface.on_key("X", move || act(clean(false)))?;
    surface.on_key("S", move || act(ops::sync()))?;
    surface.on_key("l", {
        let selected = selected.clone();
        move || {
            if let Some(id) = selected() {
                act(manager::load_named(&name(id), Reason::Manual));
                refresh();
            }
        }
    })?;
    surface.on_key("gx", {
        let selected = selected.clone();
        move || {
            if let Some(url) = selected().and_then(homepage) {
                let res = wl_nvim::lua::vim_fn("ui.open").and_then(|f| Ok(f.call::<()>(url)?));
                act(res.map_err(|e| e.to_string()));
            }
        }
    })?;
    for (lhs, delta) in [("J", 1i32), ("K", -1), ("<C-d>", PANEL_ROWS as i32 / 2), ("<C-u>", -(PANEL_ROWS as i32) / 2)]
    {
        let scroll = scroll.clone();
        surface.on_key(lhs, move || scroll.update(|o| *o = (*o as i32 + delta).max(0) as u16))?;
    }
    surface.on_key("s", {
        let sort = sort.clone();
        move || sort.update(|s| *s = if *s == Sort::State { Sort::Time } else { Sort::State })
    })?;
    UI.with(|u| *u.borrow_mut() = Some(Ui { surface, tick }));
    Ok(())
}

/// `confirm()`: whether the first choice was taken (the default is the
/// second, so <Esc> and <CR> keep things as they are).
fn ask(msg: &str, choices: &str) -> Result<bool> {
    let choice: i64 = vimscript::call("confirm", (msg, choices, 2)).map_err(|e| e.to_string())?;
    Ok(choice == 1)
}

/// Ask (unless forced), then delete the plugin's files.
fn uninstall(id: usize, force: bool) -> Result<()> {
    let msg = format!(
        "Uninstall {}?\nIt is still declared in registry.rs: the next start installs it again\nunless you remove it there (or set .enabled(false)).",
        name(id)
    );
    if force || ask(&msg, "&Uninstall\n&Keep")? {
        manager::notify_info(&format!("[abspm] {}", ops::uninstall(id)?));
        refresh();
    }
    Ok(())
}

fn name(id: usize) -> String {
    manager::with(|s| s.plugins[id].spec.name.clone()).unwrap_or_default()
}
