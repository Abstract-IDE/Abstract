//! What happens to a chosen result.

use std::path::Path;
use std::rc::Rc;

use wl_nvim::{Dict, vimscript};
use wp_ui::Result;
use wp_ui::nvim::Buffer;

use crate::entry::{Entry, Target};
use crate::nvim;

/// Where to open a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Edit,
    Split,
    VSplit,
    Tab,
}

impl How {
    fn file_cmd(self) -> &'static str {
        match self {
            How::Edit => "edit",
            How::Split => "split",
            How::VSplit => "vsplit",
            How::Tab => "tabedit",
        }
    }

    fn buffer_cmd(self) -> &'static str {
        match self {
            How::Edit => "buffer",
            How::Split => "sbuffer",
            How::VSplit => "vertical sbuffer",
            How::Tab => "tab sbuffer",
        }
    }
}

/// A path for Ex commands: relative to the cwd when possible, escaped.
fn ex_path(root: &Path, rel: &str) -> Result<String> {
    let abs = root.join(rel);
    let shown: String = vimscript::call("fnamemodify", (abs.to_string_lossy().to_string(), ":~:."))?;
    Ok(vimscript::call("fnameescape", (shown,))?)
}

/// Open the file at `rel` (under `root`). Already the current buffer (and
/// opened in this window): only a jumplist mark — `:edit` would reload it,
/// or fail on unsaved changes (E37).
fn edit(how: How, root: &Path, rel: &str) -> Result<()> {
    if how == How::Edit && is_current_file(&root.join(rel)) {
        return Ok(vimscript::command("normal! m'")?);
    }
    Ok(vimscript::command(&format!("{} {}", how.file_cmd(), ex_path(root, rel)?))?)
}

fn is_current_file(path: &Path) -> bool {
    let current = Buffer::current().name().unwrap_or_default();
    if current.is_empty() {
        return false;
    }
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    real(path).is_some_and(|a| real(Path::new(&current)) == Some(a))
}

/// Open `entry` in the current window (or a split/tab).
/// `lines_buf` is the buffer lines-mode entries belong to.
pub fn open(entry: &Entry, how: How, root: &Path, lines_buf: Option<Buffer>) -> Result<()> {
    match &entry.target {
        Target::File { path } => edit(how, root, path),
        Target::Match { path, lnum, col } => {
            edit(how, root, path)?;
            nvim::jump(*lnum, *col)
        },
        Target::Buffer { bufnr, .. } => Ok(vimscript::command(&format!("{} {bufnr}", how.buffer_cmd()))?),
        Target::Line { lnum, indent } => {
            if let Some(buf) = lines_buf.filter(|b| b.is_valid()) {
                let current = Buffer::current().id();
                if how != How::Edit || current != buf.id() {
                    vimscript::command(&format!("{} {}", how.buffer_cmd(), buf.id()))?;
                }
            }
            nvim::jump(*lnum, *indent)
        },
        Target::Command { .. } | Target::Keymap { .. } | Target::Help { .. } | Target::Project { .. } => {
            crate::sources::choose(&entry.target, how)
        },
    }
}

/// Send every result to the quickfix list and open it.
pub fn quickfix(entries: &[Rc<Entry>], title: &str, root: &Path, lines_buf: Option<Buffer>) -> Result<()> {
    let file = |path: &str| root.join(path).to_string_lossy().into_owned();
    // Only results that are places: files, matches, buffers and lines.
    let items = entries
        .iter()
        .filter_map(|e| {
            let mut item = Dict::new();
            match &e.target {
                Target::File { path } => {
                    item.insert("filename", file(path));
                    item.insert("lnum", 1);
                    item.insert("text", path.as_str());
                },
                Target::Match { path, lnum, col } => {
                    item.insert("filename", file(path));
                    item.insert("lnum", *lnum as i64);
                    item.insert("col", *col as i64 + 1);
                    item.insert("text", e.text.as_str());
                },
                Target::Buffer { bufnr, .. } => {
                    item.insert("bufnr", *bufnr);
                    item.insert("lnum", nvim::last_line(Buffer::from_id(*bufnr)) as i64);
                    item.insert("text", e.text.as_str());
                },
                Target::Line { lnum, .. } => {
                    item.insert("bufnr", lines_buf.map_or(0, |b| b.id()));
                    item.insert("lnum", *lnum as i64);
                    item.insert("text", e.text.as_str());
                },
                _ => return None,
            }
            Some(item)
        })
        .collect();
    nvim::quickfix(title, items)
}
