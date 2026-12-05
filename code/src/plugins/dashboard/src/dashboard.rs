//! The dashboard buffer: opening it, drawing it, moving between its items
//! and running them.
//!
//! State lives in a thread-local; nothing borrows it across a call into
//! Neovim (an item's action, a render, a buffer switch can all re-enter
//! through autocmds).

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use wl_nvim::{Window, option, vimscript};
use wp_ui::nvim::{self, Buffer, KeymapOpts, Namespace, Renderer, Row};
use wp_ui::view::{Level, NotifyOptions, notify};
use wp_ui::{Error, Result};

use crate::config::{Action, Config};
use crate::layout;

pub const FILETYPE: &str = "abstract_dashboard";

#[derive(Clone)]
struct Dash {
    buf: Buffer,
    renderer: Rc<Renderer>,
    /// Each item's cursor spot, from the last render.
    spots: Vec<(usize, usize)>,
    /// The window size (cols, rows) those spots were laid out for.
    size: (u16, u16),
    selected: usize,
}

#[derive(Default)]
pub(crate) struct State {
    pub config: Config,
    /// Neovim was fed a file on stdin (`nvim -`): not a blank start.
    pub stdin: bool,
    dash: Option<Dash>,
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

fn dash() -> Option<Dash> {
    with_state(|s| s.dash.clone()).flatten().filter(|d| d.buf.is_valid())
}

// ============================================================================
// Opening
// ============================================================================

/// Show the dashboard in the current window: in the current buffer when it
/// is an empty, unnamed one (Neovim's startup buffer), else in a new one.
pub fn open() -> Result<()> {
    if let Some(d) = dash() {
        if Buffer::current() != d.buf {
            Window::current().set_buffer(d.buf)?;
        }
        hide_statusline();
        return render();
    }

    let cur = Buffer::current();
    let buf = if is_blank(cur) {
        cur
    } else {
        let b = Buffer::create(false, true)?;
        Window::current().set_buffer(b)?;
        b
    };
    for (name, value) in [("buftype", "nofile"), ("bufhidden", "wipe")] {
        buf.set_option(name, value)?;
    }
    for name in ["buflisted", "swapfile", "undofile"] {
        buf.set_option(name, false)?;
    }
    // Window-local, and only for this buffer: what is opened from the
    // dashboard in this window gets the usual values back.
    vimscript::command(
        "setlocal nonumber norelativenumber nocursorline nocursorcolumn nolist nowrap nospell \
         signcolumn=no foldcolumn=0 statuscolumn= colorcolumn= winbar= sidescrolloff=0",
    )?;

    let renderer = Rc::new(Renderer::new(buf, Namespace::create("AbstractDashboard")));
    with_state(|s| s.dash = Some(Dash { buf, renderer, spots: Vec::new(), size: (0, 0), selected: 0 }));
    keymaps(buf)?;
    autocmds(buf)?;
    // Last: FileType handlers see a finished buffer.
    buf.set_option("filetype", FILETYPE)?;
    hide_statusline();
    render()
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

fn keymaps(buf: Buffer) -> Result<()> {
    let keys: Vec<String> = with_state(|s| s.config.items.iter().map(|i| i.key.clone()).collect()).unwrap_or_default();
    for (i, key) in keys.iter().enumerate() {
        nvim::buf_keymap(buf, "n", key, KeymapOpts::default(), move || activate(i))?;
    }
    for key in ["<CR>", "<2-LeftMouse>"] {
        nvim::buf_keymap(buf, "n", key, KeymapOpts::default(), || {
            if let Some(d) = dash() {
                activate(d.selected);
            }
        })?;
    }
    Ok(())
}

fn autocmds(buf: Buffer) -> Result<()> {
    let group = nvim::augroup("AbstractDashboardBuffer")?;
    nvim::buf_autocmd(&["CursorMoved"], buf, Some(group), snap_cursor)?;
    nvim::buf_autocmd(&["BufWinEnter"], buf, Some(group), || {
        hide_statusline();
        report(render());
    })?;
    nvim::buf_autocmd(&["BufWinLeave"], buf, Some(group), restore_statusline)?;
    nvim::buf_autocmd(&["BufWipeout"], buf, Some(group), move || {
        restore_statusline();
        with_state(|s| s.dash.take_if(|d| d.buf == buf));
    })?;
    Ok(())
}

// ============================================================================
// Drawing
// ============================================================================

/// The window showing the dashboard: the current one when it does.
fn window(buf: Buffer) -> Option<Window> {
    let cur = Window::current();
    if cur.buffer().is_ok_and(|b| b == buf) {
        return Some(cur);
    }
    Window::list().into_iter().find(|w| !w.is_float() && w.buffer().is_ok_and(|b| b == buf))
}

/// Lay the dashboard out for its window's size and paint it.
pub fn render() -> Result<()> {
    let Some(d) = dash() else { return Ok(()) };
    let Some(win) = window(d.buf) else { return Ok(()) };
    let Some(config) = with_state(|s| s.config.clone()) else { return Ok(()) };
    let (cols, rows) = (win.width()? as u16, win.height()? as u16);
    let footer = (config.footer)();
    let frame = layout::layout(
        &config.header,
        &config.items,
        layout::Menu { width: config.width, gap: config.gap },
        &footer,
        cols,
        rows,
    );

    d.renderer.render(frame.lines.iter().map(Row::from_line).collect())?;
    d.buf.set_option("modifiable", false)?;

    let selected = d.selected.min(frame.spots.len().saturating_sub(1));
    let spot = frame.spots.get(selected).copied();
    // Stored before the cursor moves: `CursorMoved` snaps against these.
    with_state(|s| {
        if let Some(d) = s.dash.as_mut() {
            d.spots = frame.spots;
            d.size = (cols, rows);
            d.selected = selected;
        }
    });
    if let Some((row, col)) = spot {
        win.set_cursor(row, col)?;
        // Keep the frame's first row at the top (a resize may have scrolled).
        win.call(|| vimscript::command("call winrestview({'topline': 1})"))?;
    }
    Ok(())
}

/// Keep the cursor on an item: moving off one lands on the next item in
/// that direction.
fn snap_cursor() {
    let Some(d) = dash() else { return };
    let win = Window::current();
    let Ok((row, col)) = win.cursor() else { return };
    // A resize moved the cursor before the layout followed: these spots are
    // stale, and the render the resize triggers puts the cursor back.
    let size = (win.width().unwrap_or(0) as u16, win.height().unwrap_or(0) as u16);
    if d.spots.is_empty() || size != d.size {
        return;
    }
    let i = layout::snap(&d.spots, d.selected, row);
    with_state(|s| {
        if let Some(d) = s.dash.as_mut() {
            d.selected = i;
        }
    });
    let spot = d.spots[i];
    if spot != (row, col) {
        let _ = win.set_cursor(spot.0, spot.1);
    }
}

// ============================================================================
// Running items
// ============================================================================

fn activate(i: usize) {
    let Some(action) = with_state(|s| s.config.items.get(i).map(|it| it.action.clone())).flatten() else { return };
    with_state(|s| {
        if let Some(d) = s.dash.as_mut() {
            d.selected = i;
        }
    });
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
