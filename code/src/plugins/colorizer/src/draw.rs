//! Showing them, while Neovim redraws.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use wl_nvim::highlight::{self, Highlight};
use wl_nvim::{Buffer, Buftype, DecorationProvider, DrawRange, DrawWin, Extmark, Namespace, lua, option, vimscript};
use wp_ui::Result;

use crate::config::Style;
use crate::parse::{self, Formats};
use crate::setup::config;

/// Just above the colours Neovim draws where a language server finds them
/// (4096, the default): those lag behind the text while it is changed.
const PRIORITY: u32 = 4097;

/// Of a longer line, only the part being drawn is searched, and this much
/// around it (bytes): a colour may start before it.
const LONG_LINE: usize = 2000;
const AROUND: usize = 100;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(true) };
    /// The colours there is a highlight group for.
    static DEFINED: RefCell<HashSet<u32>> = RefCell::default();
    /// Those seen without one. None can be defined during a redraw.
    static MISSING: RefCell<HashSet<u32>> = RefCell::default();
    /// What to look for in the window being drawn.
    static WINDOW: Cell<Option<Window>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct Window {
    formats: Formats,
    /// The editor's background, which shows through.
    behind: u32,
}

pub fn is_enabled() -> bool {
    ENABLED.get()
}

/// Show the colours or don't, everywhere: also those Neovim draws, where a
/// language server finds them.
pub fn set_enabled(on: bool) -> Result<()> {
    ENABLED.set(on);
    lua::lua().load("vim.lsp.document_color.enable(...)").call::<()>(on)?;
    Ok(vimscript::command("redraw!")?)
}

fn group(rgb: u32) -> String {
    format!("AbstractColorizer_{rgb:06x}")
}

/// Forget the groups: a colorscheme cleared them, or they are to look
/// different. They are defined again when seen.
pub fn forget_groups() {
    DEFINED.with(|d| d.borrow_mut().clear());
}

pub fn attach(ns: Namespace) -> Result<()> {
    Ok(DecorationProvider::new()
        .on_start(|_| is_enabled())
        .on_win(|w| {
            let window = window(w).unwrap_or(None);
            WINDOW.set(window);
            window.is_some()
        })
        .on_range(move |r| {
            // A line that is gone meanwhile: there is nothing to draw.
            let _ = draw(ns, r);
        })
        .on_end(|_| {
            if MISSING.with(|m| !m.borrow().is_empty()) {
                let _ = lua::schedule(define_missing);
            }
        })
        .attach(ns)?)
}

/// What to look for in `w`; `None` in what isn't a text.
fn window(w: DrawWin) -> wl_nvim::Result<Option<Window>> {
    if !matches!(w.buf.buftype()?, Buftype::Normal | Buftype::Acwrite | Buftype::Help) {
        return Ok(None);
    }
    let filetype: String = w.buf.option("filetype")?;
    let config = config();
    if config.ignore_filetypes.contains(&filetype) {
        return Ok(None);
    }
    let behind = match highlight::get("Normal", true)?.bg {
        Some(bg) => bg,
        None if option::get::<String>("background")? == "light" => 0xffffff,
        None => 0,
    };
    Ok(Some(Window { formats: config.formats(&filetype), behind }))
}

fn draw(ns: Namespace, range: DrawRange) -> wl_nvim::Result<()> {
    let Some(Window { formats, behind }) = WINDOW.get() else { return Ok(()) };
    let rows = range.rows();
    for (row, line) in (rows.start..).zip(range.buf.lines(rows.clone())?) {
        let mut from = 0;
        let mut to = line.len();
        if line.len() > LONG_LINE {
            if row == range.start.0 {
                from = floor(&line, range.start.1.saturating_sub(AROUND));
            }
            if row == range.end.0 {
                to = floor(&line, range.end.1 + AROUND);
            }
        }
        for (at, color) in parse::find(line.get(from..to).unwrap_or_default(), formats) {
            show(ns, range.buf, row, from + at.start..from + at.end, color.over(behind))?;
        }
    }
    Ok(())
}

/// The start of the character at `at`.
fn floor(line: &str, at: usize) -> usize {
    let mut at = at.min(line.len());
    while !line.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn show(ns: Namespace, buf: Buffer, row: usize, at: std::ops::Range<usize>, rgb: u32) -> wl_nvim::Result<()> {
    if !DEFINED.with(|d| d.borrow().contains(&rgb)) {
        MISSING.with(|m| m.borrow_mut().insert(rgb));
        return Ok(());
    }
    let mark = Extmark {
        end_row: Some(row),
        end_col: Some(at.end),
        hl_group: Some(group(rgb)),
        priority: Some(PRIORITY),
        ephemeral: true,
        ..Default::default()
    };
    buf.set_extmark(ns, row, at.start, &mark).map(drop)
}

fn define_missing() {
    let style = config().style;
    for rgb in MISSING.take() {
        let hl = match style {
            Style::Background => {
                Highlight { fg: Some(parse::text_on(rgb)), bg: Some(rgb), nocombine: true, ..Default::default() }
            },
            Style::Foreground => Highlight::fg(rgb),
        };
        // Neovim has room for some 20000 groups. One that fails isn't tried
        // again, or it would redraw forever.
        let _ = highlight::set(&group(rgb), &hl);
        DEFINED.with(|d| d.borrow_mut().insert(rgb));
    }
    // Drawn without them a moment ago.
    let _ = vimscript::command("redraw!");
}
