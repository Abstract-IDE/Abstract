//! The results window: a split at the bottom of the editor showing the
//! latest run (see [`crate::grid`] for how it is drawn). Starting a run
//! stops the one before it.

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::time::Duration;

use crate::core::{Output, Value};
use tokio::task::AbortHandle;
use wl_nvim::Window;
use wp_ui::Result;
use wp_ui::nvim::{SplitConfig, SplitDir, Timer, WindowOptions};
use wp_ui::widget::popup::Host;
use wp_ui::widget::{Popup, PopupOptions};

use crate::connections::Connection;
use crate::grid::{self, RowRef};
use crate::run::{self, Event, Limits, Run};
use crate::state::{config, invalid, report, with_config};
use crate::{runtime, viewer};

pub const FILETYPE: &str = "conduit_results";

#[derive(Default)]
struct State {
    popup: Option<Popup>,
    run: Option<Run>,
    /// Which run is current: events of older ones are dropped.
    seq: u64,
    abort: Option<AbortHandle>,
    /// What each drawn line shows.
    rows: Vec<Option<RowRef>>,
    /// A draw is queued.
    queued: bool,
    /// Redraws a running statement's clock.
    clock: Option<Timer>,
    /// Finished runs, newest first (at most [`HISTORY`]).
    history: Vec<Run>,
}

/// How many finished runs are kept.
const HISTORY: usize = 50;

impl State {
    /// End the current run (when it still runs) and keep it in the history.
    fn finish(&mut self, stopped: bool) {
        let Some(r) = self.run.as_mut() else { return };
        if r.end(stopped) {
            self.history.insert(0, r.clone());
            self.history.truncate(HISTORY);
        }
    }
}

thread_local! {
    static STATE: ManuallyDrop<RefCell<State>> = ManuallyDrop::new(RefCell::new(State::default()));
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// Run `statements` against `conn` and show what they produce. `whole`:
/// they came unsplit (`:DB!`). On a production connection, statements that
/// change data are confirmed first.
pub fn start(conn: Connection, statements: Vec<String>, whole: bool) -> Result<()> {
    if statements.is_empty() {
        return Err(invalid("nothing to run"));
    }
    let kind = crate::drivers::for_url(&conn.url_now()).map(|(_, d)| d.kind);
    let writes = kind.is_some_and(|k| statements.iter().any(|st| crate::guard::changes_data(k, st)));
    if conn.kind == crate::config::ConnType::Production && writes {
        let first = statements.iter().find(|st| kind.is_some_and(|k| crate::guard::changes_data(k, st)));
        let what = first.and_then(|st| st.lines().next()).unwrap_or_default();
        let question = format!("{} is a PRODUCTION connection. Run \"{what}\"?", conn.name);
        return crate::prompt::confirm(&question, move || report(start_now(conn, statements, whole)));
    }
    start_now(conn, statements, whole)
}

fn start_now(conn: Connection, statements: Vec<String>, whole: bool) -> Result<()> {
    stop();
    let url = conn.resolved_url();
    let cfg = config();
    let limits = Limits {
        max_rows: cfg.max_rows,
        timeout: cfg.timeout_secs.map(Duration::from_secs),
        stop_on_error: cfg.stop_on_error,
    };
    let seq = with(|s| {
        s.seq += 1;
        s.run = Some(Run::new(conn, statements.clone(), whole));
        s.seq
    });
    let abort = runtime::stream(
        move |tx| run::execute(url, statements, limits, tx),
        move |event: Event| {
            let max = with_config(|c| c.max_messages);
            let current = with(|s| {
                if s.seq != seq {
                    return false;
                }
                if let Some(r) = s.run.as_mut() {
                    r.apply(event, max);
                }
                true
            });
            if current {
                draw_soon();
            }
        },
        move || {
            let current = with(|s| {
                if s.seq != seq {
                    return false;
                }
                s.finish(false);
                s.abort = None;
                s.clock = None;
                true
            });
            if current {
                draw_soon();
                crate::manager::refresh();
            }
        },
    );
    let clock = Timer::interval(1000, || {
        if with(|s| s.run.as_ref().is_some_and(|r| r.is_running())) {
            draw_soon();
        }
    })
    .ok();
    with(|s| {
        s.abort = Some(abort);
        s.clock = clock;
    });
    open(false)?;
    draw()
}

/// Stop the current run (what it produced stays on screen).
pub fn stop() {
    let abort = with(|s| {
        s.clock = None;
        s.finish(true);
        s.abort.take()
    });
    if let Some(a) = abort {
        a.abort();
        draw_soon();
    }
    crate::manager::refresh();
}

/// The finished runs, newest first.
pub fn history() -> Vec<Run> {
    with(|s| s.history.clone())
}

/// Show the `i`th finished run (newest first) in the results window again,
/// without running it.
pub fn show_past(i: usize) -> Result<()> {
    let past = with(|s| s.history.get(i).cloned()).ok_or_else(|| invalid("no such run"))?;
    stop();
    with(|s| {
        s.seq += 1;
        s.run = Some(past);
    });
    open(false)?;
    draw()
}

/// Run the `i`th finished run's statements again.
pub fn rerun_past(i: usize) -> Result<()> {
    let past = with(|s| s.history.get(i).map(|r| (r.conn.clone(), r.statements(), r.whole)));
    match past {
        Some((conn, statements, whole)) => start(conn, statements, whole),
        None => Err(invalid("no such run")),
    }
}

/// Whether a run is going.
pub fn is_running() -> bool {
    with(|s| s.run.as_ref().is_some_and(Run::is_running))
}

/// Run the last statements again.
pub fn rerun() -> Result<()> {
    let last = with(|s| s.run.as_ref().map(|r| (r.conn.clone(), r.statements(), r.whole)));
    match last {
        Some((conn, statements, whole)) => start(conn, statements, whole),
        None => Err(invalid("nothing has run yet")),
    }
}

/// The last run's tables (for exporting).
pub fn last_tables() -> Vec<crate::core::Table> {
    with(|s| {
        s.run
            .as_ref()
            .map(|r| {
                r.blocks
                    .iter()
                    .flat_map(|b| &b.outputs)
                    .filter_map(|o| match o {
                        Output::Table(t) => Some(t.clone()),
                        Output::Messages(m) => Some(grid::messages_table(m)),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn popup() -> Result<Popup> {
    if let Some(p) = with(|s| s.popup.clone()) {
        return Ok(p);
    }
    let cfg = config();
    let split = SplitConfig {
        dir: SplitDir::Below,
        // At the bottom of the editor, under every window.
        win: Some(Window::from_id(-1)),
        size: Some(cfg.results.height),
        enter: false,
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
        winfixheight: Some(true),
        ..Default::default()
    };
    let popup = Popup::new(PopupOptions { host: Host::Split(split), window, ..Default::default() })?;
    let buf = popup.buffer();
    buf.set_option("filetype", FILETYPE)?;
    buf.set_option("modifiable", false)?;
    let keys = cfg.results.keys;
    for lhs in &keys.expand {
        popup.on_key("n", lhs, || report(expand()))?;
    }
    for lhs in &keys.rerun {
        popup.on_key("n", lhs, || report(rerun()))?;
    }
    for lhs in &keys.cancel {
        popup.on_key("n", lhs, stop)?;
    }
    for lhs in &keys.close {
        popup.on_key("n", lhs, close)?;
    }
    with(|s| s.popup = Some(popup.clone()));
    Ok(popup)
}

/// Show the window (the cursor in it when `focus`).
pub fn open(focus: bool) -> Result<()> {
    let popup = popup()?;
    if !popup.is_open() {
        popup.open()?;
        draw()?;
    }
    if focus && let Some(w) = popup.window() {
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
        None => open(true),
    }
}

/// Draw once the events that came together are in.
fn draw_soon() {
    if with(|s| std::mem::replace(&mut s.queued, true)) {
        return;
    }
    let _ = wp_ui::nvim::schedule(|| {
        with(|s| s.queued = false);
        report(draw());
    });
}

fn draw() -> Result<()> {
    let Some(popup) = with(|s| s.popup.clone()).filter(Popup::is_open) else { return Ok(()) };
    let max_col = with_config(|c| c.max_column_width);
    let Some(drawn) = with(|s| s.run.as_ref().map(|r| grid::draw(r, max_col))) else { return Ok(()) };
    let win = popup.window();
    // At the end before drawing: stay at the end (a subscription's newest
    // messages come in at the bottom).
    let follow = win.and_then(|w| w.cursor().ok()).is_some_and(|(row, _)| {
        let rows = with(|s| s.rows.len());
        rows <= 1 || row >= rows
    });
    let count = drawn.lines.len();
    let buf = popup.buffer();
    buf.set_option("modifiable", true)?;
    let res = popup.set_content(&drawn.lines);
    buf.set_option("modifiable", false)?;
    res?;
    with(|s| s.rows = drawn.rows);
    if follow
        && is_running()
        && let Some(w) = win
    {
        let _ = w.set_cursor(count.max(1), 0);
    }
    Ok(())
}

/// The value under the cursor, in a float.
fn expand() -> Result<()> {
    let Some(win) = with(|s| s.popup.clone()).and_then(|p| p.window()) else { return Ok(()) };
    let (row, col) = win.cursor()?;
    let found = with(|s| {
        let r = s.rows.get(row.saturating_sub(1))?.clone()?;
        grid::value_at(s.run.as_ref()?, &r, col)
    });
    let Some((name, value)) = found else { return Ok(()) };
    let filetype = match &value {
        Value::Json(_) | Value::Array(_) | Value::Map(_) => Some("json"),
        Value::Text(t) if t.trim_start().starts_with(['{', '[']) => Some("json"),
        _ => None,
    };
    let text = match &value {
        // JSON stored as text: pretty-printed when it parses.
        Value::Text(t) if filetype.is_some() => serde_json::from_str::<serde_json::Value>(t)
            .ok()
            .and_then(|j| serde_json::to_string_pretty(&j).ok())
            .unwrap_or_else(|| t.clone()),
        v => v.full(),
    };
    viewer::show(&name, &text, filetype)
}
