//! A popup by the cursor: it goes when the cursor moves on, and is entered by
//! asking for it again.

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::rc::Rc;

use wl_nvim::{Augroup, Autocmd, Buffer, KeymapOpts, Mode, Window, lua};
use wp_ui::Result;
use wp_ui::geometry::{Dim, Position, Size, editor_size};
use wp_ui::nvim::WindowOptions;
use wp_ui::text::Line;
use wp_ui::widget::{Popup, PopupOptions};

use crate::setup::report;

const MAX_WIDTH: u32 = 100;
const MAX_HEIGHT: u32 = 25;

/// What a popup is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Hunk,
    Blame,
}

struct Open {
    what: What,
    popup: Popup,
    group: Augroup,
    entered: Cell<bool>,
}

thread_local! {
    /// `ManuallyDrop`: when Neovim exits with it open, it must not be torn
    /// down after Lua is.
    static OPEN: ManuallyDrop<RefCell<Option<Rc<Open>>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

/// Move into the popup, when it is open on `what`.
pub fn enter(what: What) -> Result<bool> {
    let open = OPEN.with(|o| o.borrow().clone()).filter(|o| o.what == what);
    let Some(win) = open.and_then(|o| o.popup.window()).filter(|w| w.is_valid()) else { return Ok(false) };
    win.focus()?;
    Ok(true)
}

pub fn close() {
    // Taken out first: closing the window runs autocmds that get here again.
    if let Some(open) = OPEN.with(|o| o.borrow_mut().take()) {
        let _ = open.group.delete();
        open.popup.close();
    }
}

/// Show `lines` by the cursor. In it, `<CR>` runs `on_enter` after closing.
pub fn show(
    what: What,
    title: &str,
    lines: &[Line],
    wrap: bool,
    on_enter: Option<Rc<dyn Fn() -> Result<()>>>,
) -> Result<()> {
    close();
    let (win, buf) = (Window::current(), Buffer::current());
    let (row, col) = win.cursor()?;
    let (row, col) = win.cell_of(row, col)?.unwrap_or_default();
    let width = MAX_WIDTH.min(editor_size()?.0.saturating_sub(4)).max(1);
    let popup = Popup::new(PopupOptions {
        size: Size { width: Dim::Fit { min: 1, max: width }, height: Dim::Fit { min: 1, max: MAX_HEIGHT } },
        position: Position::Beside { row, col },
        title: Some(Line::raw(format!(" {title} "))),
        enter: false,
        locked: true,
        window: WindowOptions { wrap: Some(wrap), ..WindowOptions::bare() },
        ..Default::default()
    })?;
    popup.set_content(lines)?;
    popup.open()?;
    if wrap && let Some(win) = popup.window() {
        win.set_local_option("linebreak", true)?;
        // Broken at words, it may take more lines.
        popup.relayout()?;
    }
    let opts = KeymapOpts { silent: true, nowait: true, ..Default::default() };
    for lhs in ["q", "<Esc>"] {
        popup.buffer().set_keymap_fn(Mode::Normal, lhs, &opts, close)?;
    }
    if let Some(on_enter) = on_enter {
        popup.buffer().set_keymap_fn(Mode::Normal, "<CR>", &opts, move || {
            close();
            report(on_enter());
        })?;
    }

    let group = Augroup::create("AbstractGitPopup", true)?;
    // Not from inside the autocmd: this closes windows.
    let end = || {
        let _ = lua::schedule(close);
    };
    Autocmd::new(["CursorMoved", "InsertEnter", "TextChanged"])
        .buffer(buf)
        .group(group)
        .create(move |_| end())?;
    Autocmd::new(["WinEnter", "BufEnter"]).group(group).create(move |_| {
        let Some(open) = OPEN.with(|o| o.borrow().clone()) else { return };
        let current = Window::current();
        if Some(current) == open.popup.window() {
            open.entered.set(true);
        } else if open.entered.get() || current != win || Buffer::current() != buf {
            end();
        }
    })?;
    OPEN.with(|o| *o.borrow_mut() = Some(Rc::new(Open { what, popup, group, entered: Cell::new(false) })));
    Ok(())
}
