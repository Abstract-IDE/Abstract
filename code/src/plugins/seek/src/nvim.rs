//! What seek asks Neovim, through neovim-rs's C calls. Only the filetype of
//! a file on disk goes through Lua: `vim.filetype.match` has no C side.

use std::cmp::Reverse;
use std::path::Path;

use wl_nvim::highlight::{self, Highlight};
use wl_nvim::{Dict, Value, editor, lua, vimscript};
use wp_ui::Result;
use wp_ui::nvim::{Buffer, Window};

/// Seek's highlight groups: links by default, and `SeekCount` with
/// Comment's colours, never italic (Comment often is).
pub fn define_highlights() -> Result<()> {
    for (name, to) in
        [("SeekMode", "Title"), ("SeekDir", "Comment"), ("SeekLnum", "LineNr"), ("SeekModified", "WarningMsg")]
    {
        highlight::set(name, &Highlight { default: true, ..Highlight::link(to) })?;
    }
    let comment = highlight::get("Comment", true)?;
    highlight::set("SeekCount", &Highlight { italic: false, default: true, ..comment })?;
    Ok(())
}

/// A listed buffer, as buffers mode shows it.
pub struct BufInfo {
    pub buf: i64,
    /// Relative to the cwd (or `~`), or `[No Name]`.
    pub name: String,
    pub modified: bool,
    lastused: i64,
}

/// `getbufinfo({ buflisted = 1 })`.
fn listed() -> Vec<Dict> {
    let mut filter = Dict::new();
    filter.insert("buflisted", 1);
    vimscript::call("getbufinfo", (filter,)).unwrap_or_default()
}

fn shown_name(name: &str) -> String {
    vimscript::call("fnamemodify", (name, ":~:.")).unwrap_or_else(|_| name.to_string())
}

/// Listed buffers, most recently used first; `origin` (the current one) last.
pub fn buffers(origin: Buffer) -> Vec<BufInfo> {
    let mut list: Vec<BufInfo> = listed()
        .iter()
        .filter_map(|b| {
            let name = b.get_as::<String>("name").unwrap_or_default();
            Some(BufInfo {
                buf: b.get_as("bufnr")?,
                name: if name.is_empty() { "[No Name]".into() } else { shown_name(&name) },
                modified: b.get_as::<i64>("changed") == Some(1),
                lastused: b.get_as("lastused").unwrap_or(0),
            })
        })
        .collect();
    list.sort_by_key(|b| (b.buf == origin.id(), Reverse(b.lastused)));
    list
}

/// A buffer holding a file or a help page.
fn is_text(b: Buffer) -> bool {
    b.option::<String>("buftype").is_ok_and(|bt| bt.is_empty() || bt == "help")
}

fn load(b: Buffer) {
    if !b.is_loaded() {
        let _ = vimscript::call::<Value>("bufload", (b.id(),));
    }
}

/// The buffer lines mode searches: `origin` when it holds a file (or a help
/// page), else the most recently used listed buffer that does.
pub fn lines_buffer(origin: Buffer) -> Option<Buffer> {
    if origin.is_valid() && is_text(origin) {
        return Some(origin);
    }
    let best = listed()
        .iter()
        .filter_map(|b| {
            let buf = Buffer::from_id(b.get_as("bufnr")?);
            let named = b.get_as::<String>("name").is_some_and(|n| !n.is_empty());
            (buf != origin && named && is_text(buf)).then(|| (b.get_as::<i64>("lastused").unwrap_or(0), buf))
        })
        .max_by_key(|(lastused, _)| *lastused)
        .map(|(_, buf)| buf)?;
    load(best);
    Some(best)
}

/// The visual selection (leaving visual mode), or the word under the cursor.
pub fn selection_or_word() -> Result<String> {
    let mode = editor::mode();
    if matches!(mode.as_str(), "v" | "V" | "\u{16}") {
        let pos = |mark: &str| vimscript::call::<Value>("getpos", (mark,));
        let mut opts = Dict::new();
        opts.insert("type", mode.as_str());
        let region = vimscript::call::<Vec<String>>("getregion", (pos("v")?, pos(".")?, opts));
        editor::feedkeys(&editor::replace_termcodes("<Esc>"), "nx", false);
        if let Ok(lines) = region {
            return Ok(lines.join(" ").trim().to_string());
        }
    }
    Ok(vimscript::call("expand", ("<cword>",))?)
}

/// A loaded buffer showing `path`. Full names are compared: `bufnr(path)`
/// is a pattern that also matches other buffers (`a.js` finds `a.json`).
pub fn loaded_buffer(path: &Path) -> Result<Option<Buffer>> {
    let full: String = vimscript::call("fnamemodify", (path.to_string_lossy().as_ref(), ":p"))?;
    Ok(Buffer::list().into_iter().find(|b| b.is_loaded() && b.name().is_ok_and(|n| n == full)))
}

/// Lines `[first, stop)` (0-based) of `b`, its filetype and its line count;
/// nothing for a buffer that's gone. Loads `b` first if it isn't.
pub fn buffer_lines(b: Buffer, first: usize, stop: usize) -> Result<(Vec<String>, String, usize)> {
    if !b.is_valid() {
        return Ok((Vec::new(), String::new(), 0));
    }
    load(b);
    let count = b.line_count()?;
    let lines = if first < count { b.lines(first..stop.min(count))? } else { Vec::new() };
    Ok((lines, b.option("filetype")?, count))
}

/// The line the cursor was last on in `b` (1 if unknown).
pub fn last_line(b: Buffer) -> usize {
    b.mark('"').map(|(row, _)| row).ok().filter(|&row| row > 0).unwrap_or(1)
}

/// The file `b` holds, as a full path; `None` when it isn't a file on disk
/// (a terminal, help, a scratch or unnamed buffer, a directory).
pub fn file_of(b: Buffer) -> Option<String> {
    if !b.is_valid() || !b.option::<String>("buftype").is_ok_and(|bt| bt.is_empty()) {
        return None;
    }
    let name = b.name().ok().filter(|n| !n.is_empty())?;
    // Neovim names a file buffer by its full path; `:p` covers the rest.
    let full = if Path::new(&name).is_absolute() {
        name
    } else {
        vimscript::call("fnamemodify", (name.as_str(), ":p")).ok()?
    };
    Path::new(&full).is_file().then_some(full)
}

/// The filetype Neovim would give `path` (`""` when it can't tell).
pub fn filetype(path: &Path) -> Result<String> {
    let l = lua::lua();
    let opts = l.create_table()?;
    opts.set("filename", path.to_string_lossy().as_ref())?;
    let ft: Option<String> = lua::vim_fn("filetype.match")?.call(opts)?;
    Ok(ft.unwrap_or_default())
}

/// Put the cursor on (`lnum`, byte `col`) in the current window, centred.
pub fn jump(lnum: usize, col: usize) -> Result<()> {
    let win = Window::current();
    let count = win.buffer()?.line_count()?;
    let _ = win.set_cursor(lnum.clamp(1, count.max(1)), col);
    Ok(vimscript::command("normal! zz")?)
}

/// Replace the quickfix list with `items` (`setqflist()` dicts) and open it.
pub fn quickfix(title: &str, items: Vec<Dict>) -> Result<()> {
    let mut what = Dict::new();
    what.insert("title", title);
    what.insert("items", items);
    vimscript::call::<Value>("setqflist", (Vec::<Value>::new(), " ", what))?;
    Ok(vimscript::command("botright copen")?)
}
