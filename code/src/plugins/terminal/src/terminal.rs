use std::path::Path;

use wl_nvim::{Dict, KeymapOpts, Mode, keymap, vimscript};
use wp_ui::nvim::{self, Buffer, Window};
use wp_ui::view::{Level, NotifyOptions, notify};
use wp_ui::widget::Popup;
use wp_ui::{Error, Result};

use crate::state::{State, Term, on_this_tab, with_state};

// -----------------------------------------------------------------------------
// Neovim helpers
// -----------------------------------------------------------------------------

fn in_terminal_mode() -> bool {
    wl_nvim::editor::mode() == "t"
}

fn current_win() -> Option<Window> {
    Some(Window::current())
}

fn current_buf() -> Option<Buffer> {
    Some(Buffer::current())
}

/// Shell to run: the `shell` option, then `$SHELL`, then `sh`.
fn resolve_shell() -> String {
    let usable = |s: &str| !s.is_empty() && vimscript::call::<i64>("executable", (s,)).unwrap_or(0) == 1;
    if let Ok(shell) = wl_nvim::option::get::<String>("shell")
        && usable(&shell)
    {
        return shell;
    }
    if let Ok(shell) = std::env::var("SHELL")
        && usable(&shell)
    {
        return shell;
    }
    "sh".to_string()
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let opts = NotifyOptions { title: Some("Terminal".into()), level: Level::Error, ..Default::default() };
        if notify(e.to_string(), opts).is_err() {
            eprintln!("AbstractTerminal: {e}");
        }
    }
}

// -----------------------------------------------------------------------------
// Internals
// -----------------------------------------------------------------------------

/// Record whether terminal `idx` is in terminal mode. Only meaningful while
/// its float is the current window, so otherwise the old value is kept.
fn remember_mode(state: &mut State, idx: usize) {
    let term = &mut state.terms[idx];
    if term.popup.window().is_some_and(|w| Some(w) == current_win()) {
        term.insert = in_terminal_mode();
    }
}

/// Show terminal `idx` (hiding any other) and focus it.
fn show(state: &mut State, idx: usize) -> Result<()> {
    for (i, term) in state.terms.iter().enumerate() {
        if i != idx {
            term.popup.hide();
        }
    }
    state.current = idx;
    let title = state.title();
    let term = &state.terms[idx];
    // Open on another tab page: bring it here.
    if term.popup.is_open() && !on_this_tab(&term.popup) {
        term.popup.hide();
    }
    term.popup.set_title(title)?;
    term.popup.open()?;
    if let Some(win) = term.popup.window() {
        win.focus()?;
    }
    if term.insert {
        vimscript::command("startinsert")?;
    }
    Ok(())
}

/// Buffer-local autocmds for a new terminal. They only schedule work, so they
/// never run while the state is borrowed.
fn watch(buf: Buffer) -> Result<()> {
    nvim::buf_autocmd(&["TermClose"], buf, None, move || {
        let _ = nvim::schedule(move || report(on_exit(buf, None)));
    })?;
    // A shell that exits cleanly has its buffer deleted by Neovim's own
    // `TermClose` handler (which runs first, so ours above never does): see
    // it here, as the buffer leaves its (on-screen) window.
    nvim::buf_autocmd(&["BufWinLeave"], buf, None, move || {
        if job_exited(buf) {
            let _ = nvim::schedule(move || report(on_exit(buf, Some(true))));
        }
    })?;
    nvim::buf_autocmd(&["BufEnter", "WinEnter"], buf, None, move || {
        let _ = nvim::schedule(move || report(on_enter(buf)));
    })?;
    Ok(())
}

/// Whether the shell of terminal buffer `buf` has exited.
fn job_exited(buf: Buffer) -> bool {
    let Ok(chan) = buf.option::<i64>("channel") else { return false };
    chan <= 0 || vimscript::call::<Vec<i64>>("jobwait", (vec![chan], 0)).is_ok_and(|r| r.first() != Some(&-1))
}

/// The shell exited: drop the terminal and, if it was on screen (`visible`,
/// when already known), show the next one.
fn on_exit(buf: Buffer, visible: Option<bool>) -> Result<()> {
    if wl_nvim::editor::exiting() {
        return Ok(());
    }
    with_state(|state| {
        // Already gone if it was closed with `close()`.
        let Some(idx) = state.index_of(buf) else { return Ok(()) };
        let was_visible = visible.unwrap_or_else(|| on_this_tab(&state.terms[idx].popup));
        state.remove(idx);
        if buf.is_valid() {
            buf.delete(true)?;
        }
        state.prune();
        if state.terms.is_empty() {
            return Ok(());
        }
        if was_visible {
            show(state, state.current)
        } else {
            // The count in the title changed.
            let title = state.title();
            state.terms[state.current].popup.set_title(title)
        }
    })
}

/// Entering a terminal window (a click, `<C-w>w`): resume terminal mode if
/// that is how the terminal was left.
fn on_enter(buf: Buffer) -> Result<()> {
    if current_buf() != Some(buf) || in_terminal_mode() {
        return Ok(());
    }
    let insert = with_state(|state| Ok(state.index_of(buf).is_some_and(|i| state.terms[i].insert)))?;
    if insert {
        vimscript::command("startinsert")?;
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Public API
// -----------------------------------------------------------------------------

/// Toggle the floating terminal. Creates one if none exist, its shell in
/// `cwd` (`None`: Neovim's working directory).
pub fn toggle(cwd: Option<&Path>) -> Result<()> {
    let none = with_state(|state| {
        state.prune();
        if state.terms.is_empty() {
            return Ok(true);
        }
        match state.visible() {
            Some(i) => {
                remember_mode(state, i);
                state.terms[i].popup.hide();
            },
            None => show(state, state.current)?,
        }
        Ok(false)
    })?;
    if none { new(cwd) } else { Ok(()) }
}

/// Create a new terminal and show it, its shell in `cwd` (`None`: Neovim's
/// working directory).
pub fn new(cwd: Option<&Path>) -> Result<()> {
    with_state(|state| {
        state.prune();
        if let Some(i) = state.visible() {
            remember_mode(state, i);
        }

        let buf = Buffer::scratch()?;
        // Keep the terminal running while its float is hidden.
        buf.set_option("bufhidden", "hide")?;
        let popup = Popup::with_buffer(buf, state.config.popup_options())?;
        state.terms.push(Term { buf, popup, insert: false });
        let idx = state.terms.len() - 1;
        show(state, idx)?;

        // `jobstart(.., { term = true })` turns the current buffer into a terminal.
        let mut opts = Dict::new();
        opts.insert("term", true);
        if let Some(dir) = cwd {
            opts.insert("cwd", dir.to_string_lossy().into_owned());
        }
        let job = vimscript::call::<i64>("jobstart", (vec![resolve_shell()], opts));
        if !matches!(job, Ok(id) if id > 0) {
            state.remove(idx);
            let _ = buf.delete(true);
            return Err(match job {
                Err(e) => e.into(),
                Ok(_) => Error::invalid("could not start the shell"),
            });
        }

        watch(buf)?;
        state.terms[idx].insert = true;
        Ok(vimscript::command("startinsert")?)
    })
}

/// Show the next (`step = 1`) or previous (`step = -1`) terminal. Does
/// nothing unless a terminal float is on screen.
fn cycle(step: isize, wrap: bool) -> Result<()> {
    with_state(|state| {
        state.prune();
        let len = state.terms.len() as isize;
        let Some(visible) = state.visible() else { return Ok(()) };
        if len < 2 {
            return Ok(());
        }
        let next = visible as isize + step;
        let next = if wrap {
            next.rem_euclid(len)
        } else if (0..len).contains(&next) {
            next
        } else {
            return Ok(());
        };
        remember_mode(state, visible);
        show(state, next as usize)
    })
}

/// Show the next terminal (wrapping round), if one is on screen.
pub fn next() -> Result<()> {
    cycle(1, true)
}

/// Show the previous terminal (wrapping round), if one is on screen.
pub fn prev() -> Result<()> {
    cycle(-1, true)
}

/// Close the current terminal (killing its shell). If it was on screen, the
/// next terminal takes its place.
pub fn close() -> Result<()> {
    with_state(|state| {
        state.prune();
        if state.terms.is_empty() {
            return Ok(());
        }
        let was_visible = state.terms[state.current].popup.is_open();
        let term = state.remove(state.current);
        // Kills the job; its TermClose handler then finds nothing left to do.
        term.buf.delete(true)?;
        if was_visible && !state.terms.is_empty() {
            show(state, state.current)?;
        }
        Ok(())
    })
}

/// Bind `key` in normal, insert and terminal mode to toggle the terminal.
pub fn map_toggle_key(key: &str) -> Result<()> {
    let opts = KeymapOpts { silent: true, desc: Some("Toggle floating terminal".into()), ..KeymapOpts::default() };
    for mode in [Mode::Normal, Mode::Insert, Mode::Terminal] {
        keymap::set_fn(mode, key, &opts, || report(toggle(None)))?;
    }
    Ok(())
}
