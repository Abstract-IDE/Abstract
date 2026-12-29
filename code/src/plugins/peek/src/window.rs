//! The windows: one over the other when peeked from inside one. Their keys
//! are the buffer's only while the cursor is in them, as the file may be
//! shown elsewhere too.

use std::cell::RefCell;
use std::mem::ManuallyDrop;

use wl_nvim::{Augroup, Autocmd, BorrowedKey, Buffer, KeymapOpts, Mode, Window, lua, vimscript};
use wp_ui::Result;
use wp_ui::geometry::{Position, Size, editor_size};
use wp_ui::nvim::{TitlePos, WindowOptions};
use wp_ui::text::Line;
use wp_ui::widget::{Popup, PopupOptions};

use crate::setup::report;

struct Peek {
    popup: Popup,
    win: Window,
    /// The buffer it was opened with, when that was made for it.
    made: Option<Buffer>,
    /// Where the cursor was.
    from: Window,
    keys: Vec<BorrowedKey>,
}

thread_local! {
    /// The open ones, the last on top. `ManuallyDrop`: Lua is gone at thread
    /// exit.
    static OPEN: ManuallyDrop<RefCell<Vec<Peek>>> = const { ManuallyDrop::new(RefCell::new(Vec::new())) };
}

fn peeks<R>(f: impl FnOnce(&mut Vec<Peek>) -> R) -> R {
    OPEN.with(|o| f(&mut o.borrow_mut()))
}

/// Show `buf` at `row` (1-based) and `col` (a byte) in a window beside the
/// cursor, and go there.
pub fn open(buf: Buffer, row: usize, col: usize) -> Result<()> {
    show(buf, row, col, false)
}

/// [`open`]; a buffer `made` for it is deleted with it, unless it was changed
/// or is shown elsewhere.
pub(crate) fn show(buf: Buffer, row: usize, col: usize, made: bool) -> Result<()> {
    let config = crate::config();
    let from = Window::current();
    let (at_row, at_col) = from.cursor()?;
    let cell = from.cell_of(at_row, at_col)?.unwrap_or_default();
    let (cols, lines) = editor_size()?;
    let opts = PopupOptions {
        size: Size::cells(
            config.width.min(cols.saturating_sub(4)).max(1),
            config.height.min(lines.saturating_sub(4)).max(1),
        ),
        position: Position::Beside { row: cell.0, col: cell.1 },
        title: Some(title(buf)),
        title_pos: TitlePos::Left,
        // A window like any other, to work in.
        minimal: false,
        on_top: true,
        window: WindowOptions { winbar: Some(""), cursorline: Some(true), ..Default::default() },
        ..Default::default()
    };
    watch()?;
    let popup = Popup::with_buffer(buf, opts)?;
    popup.open()?;
    let Some(win) = popup.window() else { return Ok(()) };
    peeks(|o| {
        o.push(Peek { popup, win, made: made.then_some(buf), from, keys: Vec::new() });
    });
    // The file may be shorter by now.
    let row = row.clamp(1, buf.line_count()?.max(1));
    win.set_cursor(row, col)?;
    win.call(|| vimscript::command("normal! zvzt"))?;
    follow()
}

fn title(buf: Buffer) -> Line {
    let name = buf.name().unwrap_or_default();
    let short = vimscript::call("fnamemodify", (name.as_str(), ":~:.")).unwrap_or(name);
    Line::raw(format!(" {} ", if short.is_empty() { "[No Name]" } else { &short }))
}

fn watch() -> Result<()> {
    let group = Augroup::create("AbstractPeek", true)?;
    Autocmd::new(["WinEnter", "BufEnter", "WinLeave"]).group(group).create(|_| {
        // Once the cursor is where it is going.
        let _ = lua::schedule(|| report(follow()));
    })?;
    Autocmd::new(["WinClosed"]).group(group).create(|_| {
        let _ = lua::schedule(clean);
    })?;
    Ok(())
}

/// Give the window with the cursor its keys, and take back those of others.
fn follow() -> Result<()> {
    let current = Window::current();
    let mut dropped = Vec::new();
    let inside = peeks(|o| {
        let mut inside = false;
        for peek in o.iter_mut() {
            dropped.append(&mut peek.keys);
            inside |= peek.win == current;
        }
        inside
    });
    drop(dropped);
    if !inside {
        return Ok(());
    }
    // The buffer it shows now: `gd` in it goes to another.
    let buf = current.buffer()?;
    let config = crate::config();
    let opts = |desc: &str| KeymapOpts { silent: true, nowait: true, desc: Some(desc.into()), ..Default::default() };
    let mut keys = Vec::new();
    if !config.close_key.is_empty() {
        keys.push(buf.borrow_key(Mode::Normal, &config.close_key, &opts("Close the peek window"), || {
            let _ = lua::schedule(|| close(Window::current()));
        })?);
    }
    if !config.open_key.is_empty() {
        keys.push(buf.borrow_key(Mode::Normal, &config.open_key, &opts("Open in the window below"), || {
            let _ = lua::schedule(|| report(open_below()));
        })?);
    }
    let popup = peeks(|o| {
        let peek = o.iter_mut().find(|p| p.win == current)?;
        peek.keys = keys;
        Some(peek.popup.clone())
    });
    if let Some(popup) = popup {
        popup.set_title(title(buf))?;
    }
    Ok(())
}

fn take(pick: impl Fn(&Peek) -> bool) -> Vec<Peek> {
    peeks(|o| {
        let (out, kept) = std::mem::take(o).into_iter().partition(|p| pick(p));
        *o = kept;
        out
    })
}

/// Close one, back to where it was opened from.
fn close(win: Window) {
    for peek in take(|p| p.win == win) {
        let inside = Window::current() == win;
        end(&peek);
        if inside && peek.from.is_valid() {
            let _ = peek.from.focus();
        }
        leave(peek);
    }
}

/// Close them all.
pub fn close_all() {
    let mut all = take(|_| true);
    let inside = all.iter().any(|p| p.win == Window::current());
    let from = all.first().map(|p| p.from);
    all.iter().rev().for_each(end);
    if let Some(from) = from.filter(|w| inside && w.is_valid()) {
        let _ = from.focus();
    }
    while let Some(peek) = all.pop() {
        leave(peek);
    }
}

/// Those closed by other means (`:q`).
fn clean() {
    for peek in take(|p| !p.win.is_valid()) {
        end(&peek);
        leave(peek);
    }
}

fn end(peek: &Peek) {
    // A change made here isn't to be lost sight of.
    if let Some(buf) = peek.made.filter(|b| b.is_valid())
        && buf.option::<bool>("modified").unwrap_or(false)
    {
        let _ = buf.set_option("buflisted", true);
    }
    peek.popup.close();
}

fn leave(mut peek: Peek) {
    peek.keys.clear();
    if let Some(buf) = peek.made {
        discard(buf);
    }
}

/// Delete a buffer that was made for this, unless it is in use.
pub(crate) fn discard(buf: Buffer) {
    let is = |option: &str| buf.option::<bool>(option).unwrap_or(true);
    let peeked = peeks(|o| o.iter().any(|p| p.made == Some(buf)));
    if !buf.is_valid() || peeked || is("modified") || is("buflisted") {
        return;
    }
    let shown: Vec<i64> = vimscript::call("win_findbuf", (buf.id(),)).unwrap_or_default();
    if shown.is_empty() {
        let _ = buf.delete(false);
    }
}

/// What the window shows, where the first was opened from, at the cursor.
fn open_below() -> Result<()> {
    let win = Window::current();
    let (buf, (row, col)) = (win.buffer()?, win.cursor()?);
    let Some(from) = peeks(|o| o.first().map(|p| p.from)) else { return Ok(()) };
    if !from.is_valid() {
        return Ok(());
    }
    // It stays now.
    buf.set_option("buflisted", true)?;
    close_all();
    from.focus()?;
    // `<C-o>` comes back.
    vimscript::command("normal! m'")?;
    if from.buffer()? != buf {
        from.set_buffer(buf)?;
    }
    from.set_cursor(row, col)?;
    Ok(vimscript::command("normal! zvzz")?)
}
