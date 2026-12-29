//! The place the cursor is on in a list, over the window it would open in.
//! It is a copy of the text: nothing is loaded, and nothing attaches, while
//! you look around.

use std::cell::RefCell;

use wl_nvim::extmark::{Extmark, Namespace};
use wl_nvim::lua::{self, vim_fn};
use wl_nvim::{Buffer, Relative, WinConfig, Window, vimscript};
use wp_ui::Result;
use wp_ui::nvim::BufferExt;
use wp_ui::theme::groups;

use crate::place::{Place, byte};

/// Below every popup.
const ZINDEX: u32 = 20;
/// Bigger files are shown without colours.
const MAX_COLOURED: usize = 1024 * 1024;
/// Still bigger ones, not at all.
const MAX_SHOWN: u64 = 20 * 1024 * 1024;

/// Whose text the copy is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Text {
    /// With its `changedtick`.
    Buffer(Buffer, u64),
    /// With when it was written.
    File(String, Option<std::time::SystemTime>),
}

#[derive(Default)]
struct State {
    win: Option<Window>,
    /// The window it is over.
    over: Option<Window>,
    /// The copy, kept while its text is wanted.
    copy: Option<(Buffer, Text)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn namespace() -> Namespace {
    Namespace::create("abstract_lists_preview")
}

pub fn window() -> Option<Window> {
    STATE.with_borrow(|s| s.win).filter(|w| w.is_valid())
}

/// The lines of a file, as an editor would have them.
fn read(file: &str) -> std::result::Result<Vec<String>, String> {
    let size = std::fs::metadata(file).map_err(|e| e.to_string())?.len();
    if size > MAX_SHOWN {
        return Err("too big to show here".into());
    }
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.lines().map(|l| l.replace('\0', "\u{fffd}")).collect())
}

fn filetype(file: &str, copy: Buffer) -> Result<String> {
    let what = lua::lua().create_table()?;
    what.set("filename", file)?;
    what.set("buf", copy.id())?;
    Ok(vim_fn("filetype.match")?.call::<Option<String>>(what)?.unwrap_or_default())
}

/// A buffer with the text of `place`'s file; the same one for the same text.
pub fn copy(place: &Place) -> Result<Buffer> {
    let loaded = place.known().filter(|b| b.is_loaded());
    let text = match loaded {
        Some(buf) => Text::Buffer(buf, buf.changedtick()?),
        None => {
            let written = std::fs::metadata(&place.file).and_then(|m| m.modified()).ok();
            Text::File(place.file.clone(), written)
        },
    };
    let old = STATE.with_borrow_mut(|s| s.copy.take()).filter(|(b, _)| b.is_valid());
    if let Some((buf, of)) = &old
        && *of == text
    {
        STATE.with_borrow_mut(|s| s.copy = old.clone());
        return Ok(*buf);
    }
    let buf = match old {
        Some((buf, _)) => buf,
        None => {
            let buf = Buffer::scratch()?;
            buf.set_option("modifiable", false)?;
            // Nothing to undo.
            buf.set_option("undolevels", -1)?;
            buf
        },
    };
    // Of the old text: a parser would follow every change to the new one.
    buf.set_syntax("")?;
    let (lines, filetype) = match loaded {
        Some(from) => {
            let lines = from.lines(..)?;
            buf.write_all(&lines)?;
            let tab: i64 = from.option("tabstop")?;
            buf.set_option("tabstop", tab)?;
            (lines, from.filetype()?)
        },
        None => match read(&place.file) {
            Ok(lines) => {
                buf.write_all(&lines)?;
                let filetype = filetype(&place.file, buf)?;
                (lines, filetype)
            },
            Err(e) => {
                buf.write_all([format!("  {e}")])?;
                (Vec::new(), String::new())
            },
        },
    };
    if lines.iter().map(String::len).sum::<usize>() <= MAX_COLOURED {
        buf.set_syntax(&filetype)?;
    }
    STATE.with_borrow_mut(|s| s.copy = Some((buf, text)));
    Ok(buf)
}

/// Show `place` over the window `over`.
pub fn show(over: Window, place: &Place) -> Result<()> {
    let buf = copy(place)?;
    let config = WinConfig {
        relative: Some(Relative::Win(over)),
        row: Some(0.0),
        col: Some(0.0),
        width: Some(over.width()?.max(1)),
        height: Some(over.height()?.max(1)),
        focusable: Some(false),
        zindex: Some(ZINDEX),
        noautocmd: true,
        ..Default::default()
    };
    let win = match window().filter(|_| STATE.with_borrow(|s| s.over == Some(over))) {
        Some(win) if win.buffer()? == buf => {
            if (win.width()?, win.height()?) != (over.width()?, over.height()?) {
                win.set_config(&WinConfig { noautocmd: false, ..config })?;
            }
            win
        },
        _ => {
            hide();
            let win = Window::open(buf, false, &config)?;
            STATE.with_borrow_mut(|s| (s.win, s.over) = (Some(win), Some(over)));
            // As the window below has it, for the text not to move.
            for name in ["number", "relativenumber", "wrap", "linebreak"] {
                win.set_local_option(name, over.option::<bool>(name)?)?;
            }
            for name in ["signcolumn", "foldcolumn", "statuscolumn"] {
                win.set_local_option(name, over.option::<String>(name)?)?;
            }
            win.set_local_option("foldenable", false)?;
            win.set_local_option("cursorline", false)?;
            win.set_local_option("winhighlight", "NormalFloat:Normal")?;
            win
        },
    };
    win.set_local_option("winbar", heading(place)?)?;

    let row = place.row.clamp(1, buf.line_count()?.max(1));
    let line = buf.line(row - 1)?.unwrap_or_default();
    let encoding = place.encoding.as_deref();
    let col = byte(&line, place.col, encoding);
    win.view_line(Some(row))?;
    win.set_cursor(row, col)?;

    buf.clear_namespace(namespace(), ..)?;
    let whole = Extmark { line_hl_group: Some(groups::CODE_LINE.into()), ..Default::default() };
    buf.set_extmark(namespace(), row - 1, 0, &whole)?;
    let end = match place.end {
        Some((last, end)) if last == row => byte(&line, end, encoding),
        // More lines: of the first, all.
        Some((last, _)) if last > row => line.len(),
        _ => col,
    };
    if end > col {
        let range = Extmark {
            end_col: Some(end),
            hl_group: Some(groups::CODE_MATCH.into()),
            priority: Some(200),
            ..Default::default()
        };
        buf.set_extmark(namespace(), row - 1, col, &range)?;
    }
    Ok(())
}

/// The file, along the top.
fn heading(place: &Place) -> Result<String> {
    let name: String = vimscript::call("fnamemodify", (place.file.as_str(), ":~:."))?;
    let name = if name.is_empty() { "[No Name]".into() } else { name.replace('%', "%%") };
    Ok(format!(" {name}:{}", place.row))
}

pub fn hide() {
    // Taken out first: closing it runs autocmds that may get here again.
    if let Some(win) = STATE.with_borrow_mut(|s| s.win.take()).filter(|w| w.is_valid()) {
        let _ = win.close(true);
    }
}

/// Scroll it by half its height.
pub fn scroll(down: bool) -> Result<()> {
    let Some(win) = window() else { return Ok(()) };
    let half = i64::from(win.height()? / 2).max(1);
    Ok(win.scroll_lines(if down { half } else { -half })?)
}
