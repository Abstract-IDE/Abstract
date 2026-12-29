//! Query buffers: a file per connection to write statements in (kept under
//! Neovim's data directory), and the keys that run them from any buffer
//! with a connection: the statement under the cursor, the selection, or
//! all of it.

use std::path::PathBuf;

use crate::core::split;
use wl_nvim::{Buffer, Window, vimscript};
use wp_ui::Result;
use wp_ui::nvim::{self, KeymapOpts, Namespace};

use crate::connections::{self, Connection};
use crate::state::{config, invalid, report};
use crate::{complete, drivers, query, results};

/// Set on buffers whose keys are installed.
const ATTACHED: &str = "conduit_attached";

/// Open `conn`'s query buffer (creating its file the first time) in the
/// window files go to.
pub fn open_query(conn: &Connection) -> Result<()> {
    let (_, info) =
        drivers::for_url(&conn.url_now()).ok_or_else(|| invalid(format!("no driver for {}", conn.display_url())))?;
    let ext = match info.filetype {
        "javascript" => "js",
        "" => "txt",
        ft => ft,
    };
    let dir = data_dir()?.join("queries");
    std::fs::create_dir_all(&dir).map_err(|e| invalid(format!("{}: {e}", dir.display())))?;
    let path = dir.join(format!("{}.{ext}", file_name(&conn.name)));
    focus_editing_window();
    vimscript::command(&format!("edit {}", vimscript::call::<String>("fnameescape", (path.display().to_string(),))?))?;
    let buf = Buffer::current();
    if buf.option::<String>("filetype").unwrap_or_default() != info.filetype && !info.filetype.is_empty() {
        buf.set_option("filetype", info.filetype)?;
    }
    buf.set_var("db", query::spec_of(conn))?;
    attach(buf)
}

/// Install the run keys and completion in `buf` (once).
pub fn attach(buf: Buffer) -> Result<()> {
    complete::prefetch(buf);
    if buf.var::<bool>(ATTACHED).unwrap_or(false) {
        return Ok(());
    }
    let keys = config().query_keys;
    let opts = KeymapOpts { nowait: false, ..Default::default() };
    for lhs in &keys.run {
        nvim::buf_keymap(buf, "n", lhs, opts, || report(run_cursor()))?;
        nvim::buf_keymap(buf, "x", lhs, opts, || report(run_selection()))?;
    }
    for lhs in &keys.run_all {
        nvim::buf_keymap(buf, "n", lhs, opts, || report(run_all()))?;
    }
    for lhs in &keys.cancel {
        nvim::buf_keymap(buf, "n", lhs, opts, results::stop)?;
    }
    buf.set_option("omnifunc", "v:lua.require'conduit'.omnifunc")?;
    buf.set_var(ATTACHED, true)?;
    Ok(())
}

/// The current buffer's connection, or one picked (then kept in `b:db`).
fn with_connection(then: impl FnOnce(Connection) -> Result<()> + 'static) -> Result<()> {
    let buf = Buffer::current();
    match connections::of_buffer(buf) {
        Some(c) => then(c),
        None => query::pick(move |c| {
            if buf.is_valid() {
                let _ = buf.set_var("db", query::spec_of(&c));
            }
            report(then(c));
        }),
    }
}

/// Run the statement under the cursor.
pub fn run_cursor() -> Result<()> {
    let buf = Buffer::current();
    let (row, col) = Window::current().cursor()?;
    with_connection(move |conn| {
        let lines = buf.lines(..)?;
        let text = lines.join("\n");
        let offset = lines.iter().take(row.saturating_sub(1)).map(|l| l.len() + 1).sum::<usize>() + col;
        let style = style_of(&conn)?;
        let stmt = split::statement_at(style, &text, offset).ok_or_else(|| invalid("no statement under the cursor"))?;
        flash(buf, &text, stmt.range.clone());
        results::start(conn, vec![stmt.text], false)
    })
}

/// Run every statement in the buffer.
pub fn run_all() -> Result<()> {
    let buf = Buffer::current();
    with_connection(move |conn| {
        let text = buf.lines(..)?.join("\n");
        query::run_text(conn, &text, false)
    })
}

/// Run the visual selection (from visual mode).
pub fn run_selection() -> Result<()> {
    let buf = Buffer::current();
    let mode = wl_nvim::editor::mode();
    let pos = |which: &str| -> Result<(usize, usize)> {
        let p: Vec<i64> = vimscript::call("getpos", (which,))?;
        Ok((p.get(1).copied().unwrap_or(1).max(1) as usize, p.get(2).copied().unwrap_or(1).max(1) as usize))
    };
    let (a, b) = (pos("v")?, pos(".")?);
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    // Leave visual mode (and set `'<` `'>` as usual).
    wl_nvim::editor::feedkeys("\x1b", "n", false);
    let lines = buf.lines(start.0 - 1..end.0)?;
    let text = match mode.as_str() {
        "V" => lines.join("\n"),
        // Charwise (blockwise is taken as charwise): from the start column to
        // the end of the character under the end column.
        _ => {
            let mut out = lines.clone();
            if let Some(last) = out.last_mut() {
                let end_byte =
                    last[..].char_indices().map(|(i, c)| i + c.len_utf8()).find(|&i| i >= end.1).unwrap_or(last.len());
                last.truncate(end_byte.min(last.len()));
            }
            if let Some(first) = out.first_mut() {
                let from = (start.1 - 1).min(first.len());
                *first = first[from..].to_owned();
            }
            out.join("\n")
        },
    };
    with_connection(move |conn| query::run_text(conn, &text, false))
}

fn style_of(conn: &Connection) -> Result<crate::core::StatementStyle> {
    drivers::for_url(&conn.url_now())
        .map(|(_, d)| d.statements)
        .ok_or_else(|| invalid(format!("no driver for {}", conn.display_url())))
}

/// Highlight bytes `range` of `text` (the buffer's lines joined) for a
/// moment: what just ran.
fn flash(buf: Buffer, text: &str, range: std::ops::Range<usize>) {
    let ns = Namespace::create("ConduitFlash");
    let to_pos = |offset: usize| {
        let before = &text[..offset.min(text.len())];
        let row = before.matches('\n').count();
        let col = before.rfind('\n').map_or(before.len(), |i| before.len() - i - 1);
        (row, col)
    };
    let (sr, sc) = to_pos(range.start);
    let (er, ec) = to_pos(range.end);
    let mark = wl_nvim::Extmark {
        end_row: Some(er),
        end_col: Some(ec),
        hl_group: Some(crate::hl::FLASH.into()),
        priority: Some(250),
        ..Default::default()
    };
    if buf.set_extmark(ns, sr, sc, &mark).is_ok() {
        let _ = nvim::defer(250, move || {
            let _ = buf.clear_namespace(ns, ..);
        });
    }
}

/// Add `text` at the end of the current buffer, after a blank line, and put
/// the cursor on it (in place of the only line when the buffer is empty).
pub fn append(text: &str) -> Result<()> {
    let buf = wl_nvim::Buffer::current();
    let count = buf.line_count()?;
    let last = buf.line(count.saturating_sub(1))?.unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if count == 1 && last.is_empty() {
        buf.set_lines(0..1, lines)?;
        return Ok(Window::current().set_cursor(1, 0)?);
    }
    if !last.trim().is_empty() {
        lines.insert(0, String::new());
    }
    let first = count + 1 + usize::from(!last.trim().is_empty());
    buf.set_lines(count..count, lines)?;
    Ok(Window::current().set_cursor(first, 0)?)
}

/// `stdpath("data")/conduit`.
pub fn data_dir() -> Result<PathBuf> {
    let data: String = vimscript::call("stdpath", ("data",))?;
    Ok(PathBuf::from(data).join("conduit"))
}

/// `name` as a file name: path separators and odd characters become `_`.
fn file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' })
        .collect();
    if s.is_empty() { "query".into() } else { s }
}

/// Go to a window that shows files (not the sidebar, results or a float).
fn focus_editing_window() {
    let ours = |w: Window| {
        w.is_float()
            || w.buffer().is_ok_and(|b| {
                let ft = b.option::<String>("filetype").unwrap_or_default();
                ft == results::FILETYPE || ft == crate::sidebar::FILETYPE
            })
    };
    if !ours(Window::current()) {
        return;
    }
    let tab = wl_nvim::TabPage::current();
    if let Some(w) = tab.windows().unwrap_or_default().into_iter().find(|w| !ours(*w)) {
        let _ = w.focus();
    } else {
        let _ = vimscript::command("botright vnew");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(file_name("prod/db 1"), "prod_db_1");
        assert_eq!(file_name(""), "query");
    }
}
