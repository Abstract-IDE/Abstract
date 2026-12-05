//! Opening the dashboard (an ab-nui [`Surface`] shown in the current window)
//! and what it does around that: running items, hiding the status line,
//! leaving no startup buffer behind.
//!
//! State lives in a thread-local; nothing borrows it across a call into
//! Neovim (an item's action, a buffer switch can re-enter through autocmds).

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use wl_nvim::{Window, option, vimscript};
use wp_ui::nvim::{self, Buffer, WindowOptions};
use wp_ui::view::{Level, ListState, NotifyOptions, Surface, notify};
use wp_ui::{Error, Result};

use crate::config::{Action, Config};
use crate::view;

pub const FILETYPE: &str = "abstract_dashboard";

/// The menu's keys besides the items' own (what ab-nui's `List` moves with).
const NAVIGATION: &[&str] = &[
    "j",
    "k",
    "<Down>",
    "<Up>",
    "g",
    "G",
    "<Home>",
    "<End>",
    "<C-d>",
    "<C-u>",
    "<C-f>",
    "<C-b>",
    "<PageDown>",
    "<PageUp>",
    "<CR>",
];

#[derive(Default)]
pub(crate) struct State {
    pub config: Config,
    /// Neovim was fed a file on stdin (`nvim -`): not a blank start.
    pub stdin: bool,
    /// The dashboard, while it is shown.
    surface: Option<Surface>,
    /// `laststatus` from before the dashboard hid the status line.
    laststatus: Option<i64>,
}

thread_local! {
    // `ManuallyDrop`: nothing to tear down at thread exit (after Lua is gone).
    static STATE: ManuallyDrop<RefCell<Option<State>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

pub(crate) fn init_state(config: Config) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        match s.as_mut() {
            Some(state) => state.config = config,
            None => *s = Some(State { config, ..Default::default() }),
        }
    });
}

// ============================================================================
// Opening
// ============================================================================

/// Show the dashboard in the current window. An empty startup buffer it
/// replaces is wiped, so none is left behind.
pub fn open() -> Result<()> {
    if let Some(surface) = with_state(|s| s.surface.clone()).flatten() {
        if surface.is_visible() {
            return Ok(());
        }
        // Gone from its window without our noticing: start afresh.
        surface.close();
    }
    let Some(config) = with_state(|s| s.config.clone()) else { return Ok(()) };

    let win = Window::current();
    let replaced = Buffer::current();
    // Read once: the footer doesn't change while the dashboard is up.
    let footer = (config.footer)();
    let menu = ListState::new();
    let run: Rc<dyn Fn(usize)> = Rc::new(activate);
    // Just the dashboard: no line numbers, signs, cursor line… (for its
    // buffer only; a file opened in this window gets the usual ones).
    // Only the keys it uses: every other key (`;f`, `<leader>…`) keeps
    // doing what it does elsewhere.
    let mut keys: Vec<String> = config.items.iter().map(|i| i.key.clone()).collect();
    keys.extend(NAVIGATION.iter().map(|k| k.to_string()));
    let surface = Surface::window(win, WindowOptions::bare())?
        .hide_on_esc(false)
        .only_keys(keys)
        .show(move || view::tree(&config, &footer, &menu, run.clone()))?;

    let buf = surface.popup().buffer();
    buf.set_option("filetype", FILETYPE)?;
    with_state(|s| s.surface = Some(surface));
    // Shown somewhere else (`:edit`, a file opened from it): it's done.
    let group = nvim::unique_augroup("AbstractDashboardBuffer")?;
    nvim::buf_autocmd(&["BufWinLeave"], buf, Some(group), move || {
        restore_statusline();
        let _ = nvim::schedule(move || {
            if let Some(surface) = with_state(|s| s.surface.take()).flatten() {
                surface.close();
            }
            let _ = nvim::del_augroup(group);
        });
    })?;
    hide_statusline();

    if replaced != buf && is_blank(replaced) {
        let _ = replaced.delete(true);
    }
    Ok(())
}

/// An empty, unnamed, unmodified file buffer: nothing would be lost.
pub fn is_blank(buf: Buffer) -> bool {
    let opt = |name| buf.option::<String>(name).unwrap_or_default();
    buf.name().is_ok_and(|n| n.is_empty())
        && opt("buftype").is_empty()
        && !buf.option::<bool>("modified").unwrap_or(true)
        && buf.line_count().is_ok_and(|n| n <= 1)
        && buf.line(0).is_ok_and(|l| l.is_none_or(|l| l.is_empty()))
}

// ============================================================================
// Running items
// ============================================================================

fn activate(i: usize) {
    let Some(action) = with_state(|s| s.config.items.get(i).map(|it| it.action.clone())).flatten() else { return };
    match action {
        Action::Command(cmd) => report(vimscript::command(cmd.trim_start_matches(':')).map_err(Error::from)),
        Action::Run(f) => report(f()),
    }
}

// ============================================================================
// The status line
// ============================================================================

fn hide_statusline() {
    let hide = with_state(|s| s.config.hide_statusline && s.laststatus.is_none()).unwrap_or(false);
    if !hide {
        return;
    }
    if let Ok(prev) = option::get::<i64>("laststatus") {
        with_state(|s| s.laststatus = Some(prev));
        let _ = option::set("laststatus", 0);
    }
}

fn restore_statusline() {
    if let Some(prev) = with_state(|s| s.laststatus.take()).flatten() {
        let _ = option::set("laststatus", prev);
    }
}

/// Show an error from a callback, where there is no caller to return it to.
pub(crate) fn report(res: Result<()>) {
    if let Err(e) = res {
        let opts = NotifyOptions { title: Some("Dashboard".into()), level: Level::Error, ..Default::default() };
        if notify(e.to_string(), opts).is_err() {
            eprintln!("AbstractDashboard: {e}");
        }
    }
}
