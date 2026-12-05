//! The references mode: where the symbol under the cursor is used, as the
//! language servers attached to the buffer say (`textDocument/references`,
//! the declaration included).
//!
//! The request goes to every server that can answer it; the list fills when
//! the last one has. The reference under the cursor itself is left out. With
//! one reference left, seek closes and jumps to it; with none, it closes and
//! says so. Answers only act on the window that asked: arriving after it was
//! closed (or another one opened), they are dropped.
//!
//! The LSP client is Lua-only, so this goes through mlua (neovim-rs' Lua).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mlua::{Function, Table, Value};
use wl_nvim::{Buffer, Window};
use wp_ui::view::{Level, NotifyOptions, notify};

use crate::actions::{self, How};
use crate::engine::Matcher;
use crate::entry::{Entry, Mode, Target};

const METHOD: &str = "textDocument/references";

/// One place a server named.
struct Place {
    file: String,
    lnum: usize,
    /// 0-based byte column of its start...
    col: usize,
    /// ...and of its end (exclusive), when it ends on the same line.
    end_col: Option<usize>,
    text: String,
}

/// Where the request was made: the window that asked (by serial), the
/// cursor, the file.
#[derive(Clone)]
struct Origin {
    serial: u64,
    file: String,
    lnum: usize,
    col: usize,
    root: PathBuf,
}

impl Origin {
    /// Whether the seek window that asked is the one open, still showing
    /// references.
    fn showing(&self) -> bool {
        crate::open_session().is_some_and(|s| s.serial() == self.serial && s.mode() == Mode::References)
    }
}

/// Ask the servers attached to `buf` (shown in `win`) for the references to
/// the symbol under `win`'s cursor, and fill `matcher` with them, for the
/// seek window `serial`. Paths under `root` are shown relative to it.
pub fn references(serial: u64, win: Window, buf: Buffer, root: &Path, matcher: Matcher) {
    let (lnum, col) = win.cursor().unwrap_or((0, 0));
    let file = canonical(&buf.name().unwrap_or_default());
    let origin = Origin { serial, file, lnum, col, root: root.to_path_buf() };
    if let Err(e) = request(win, buf, origin.clone(), matcher.clone()) {
        matcher.complete();
        close_with(&origin, &e.to_string());
    }
}

/// What the servers said so far.
#[derive(Default)]
struct Answers {
    places: Vec<Place>,
    /// A server's error (`ContentModified`, ...), shown when nothing came.
    error: Option<String>,
}

fn request(win: Window, buf: Buffer, origin: Origin, matcher: Matcher) -> mlua::Result<()> {
    let l = wl_nvim::lua::lua();
    let vim: Table = l.globals().get("vim")?;
    let lsp: Table = vim.get("lsp")?;
    let util: Table = lsp.get("util")?;

    let filter = l.create_table()?;
    filter.set("bufnr", buf.id())?;
    filter.set("method", METHOD)?;
    let clients: Vec<Table> = lsp.get::<Function>("get_clients")?.call(filter)?;
    if clients.is_empty() {
        matcher.complete();
        close_with(&origin, "No language server that finds references is attached");
        return Ok(());
    }

    let pending = Rc::new(Cell::new(clients.len()));
    let answers: Rc<RefCell<Answers>> = Rc::default();
    let finish = {
        let (pending, answers) = (pending.clone(), answers.clone());
        Rc::new(move || {
            pending.set(pending.get().saturating_sub(1));
            if pending.get() > 0 {
                return;
            }
            let Answers { places, error } = std::mem::take(&mut *answers.borrow_mut());
            let (origin, matcher) = (origin.clone(), matcher.clone());
            // Not from inside the request: a server in this process answers
            // at once, while seek is still being built.
            let _ = wl_nvim::lua::schedule(move || deliver(places, error, &origin, &matcher));
        })
    };

    for client in clients {
        let encoding: String = client.get("offset_encoding").unwrap_or_else(|_| "utf-16".into());
        let params: Table = util.get::<Function>("make_position_params")?.call((win.id(), encoding.as_str()))?;
        let context = l.create_table()?;
        context.set("includeDeclaration", true)?;
        params.set("context", context)?;

        let to_items: Function = util.get("locations_to_items")?;
        let (answers, on_answer) = (answers.clone(), finish.clone());
        let handler = l.create_function(move |_, (err, result): (Value, Value)| {
            match (result, err) {
                (Value::Table(locations), _) => {
                    let items: Vec<Table> = to_items.call((locations, encoding.as_str())).unwrap_or_default();
                    answers.borrow_mut().places.extend(items.into_iter().filter_map(place));
                },
                (_, Value::Table(err)) => {
                    let msg: String = err.get("message").unwrap_or_else(|_| "the request failed".into());
                    answers.borrow_mut().error = Some(msg);
                },
                _ => {},
            }
            on_answer();
            Ok(())
        })?;
        let sent: bool =
            client.get::<Function>("request")?.call((client.clone(), METHOD, params, handler, buf.id()))?;
        if !sent {
            finish();
        }
    }
    Ok(())
}

/// A quickfix-style item (`locations_to_items`) as a place.
fn place(item: Table) -> Option<Place> {
    let file: String = item.get("filename").ok()?;
    let lnum: usize = item.get("lnum").ok()?;
    let col: usize = item.get("col").unwrap_or(1);
    let end_lnum: Option<usize> = item.get("end_lnum").ok();
    let end_col: Option<usize> = item.get("end_col").ok();
    let end_col = end_col.filter(|_| end_lnum == Some(lnum)).map(|c| c.saturating_sub(1));
    let text: String = item.get("text").unwrap_or_default();
    Some(Place { file: canonical(&file), lnum, col: col.saturating_sub(1), end_col, text })
}

/// The reference the cursor is on: the one around it, or (when the server
/// gave no ends) the nearest one starting at or before it on its line.
fn under_cursor(places: &[Place], origin: &Origin) -> Option<usize> {
    let col = origin.col;
    let mut nearest: Option<(usize, usize)> = None;
    for (i, p) in places.iter().enumerate() {
        if p.file != origin.file || p.lnum != origin.lnum || p.col > col {
            continue;
        }
        match p.end_col {
            Some(end) if col < end => return Some(i),
            Some(_) => {},
            None if nearest.is_none_or(|(_, c)| p.col > c) => nearest = Some((i, p.col)),
            None => {},
        }
    }
    nearest.map(|(i, _)| i)
}

/// Hand the places to the list, or jump to the only one, or say there are
/// none — only while the seek window that asked is open on references.
fn deliver(mut places: Vec<Place>, error: Option<String>, origin: &Origin, matcher: &Matcher) {
    if !origin.showing() {
        matcher.complete();
        return;
    }
    if let Some(i) = under_cursor(&places, origin) {
        places.remove(i);
    }
    places.sort_by(|a, b| (&a.file, a.lnum, a.col).cmp(&(&b.file, b.lnum, b.col)));
    places.dedup_by(|a, b| a.file == b.file && a.lnum == b.lnum && a.col == b.col);
    let entries: Vec<Entry> = places.into_iter().map(|p| entry(p, &origin.root)).collect();
    match entries.len() {
        0 => {
            crate::close();
            match error {
                Some(e) => warn(&format!("The language server couldn't find references: {e}")),
                None => warn("No references found"),
            }
        },
        1 => {
            crate::close();
            if let Some(entry) = entries.into_iter().next() {
                crate::report(actions::open(&entry, How::Edit, &origin.root, None));
            }
        },
        _ => matcher.extend(entries),
    }
    matcher.complete();
}

fn entry(p: Place, root: &Path) -> Entry {
    let file = Path::new(&p.file);
    let real_root = canonical(&root.to_string_lossy());
    let path = file
        .strip_prefix(root)
        .or_else(|_| file.strip_prefix(&real_root))
        .map(|rel| rel.to_string_lossy().into_owned())
        .unwrap_or_else(|_| p.file.clone());
    let text = p.text.trim().to_string();
    Entry::new(Target::Match { path, lnum: p.lnum, col: p.col }, text)
}

/// `path` with symbolic links resolved (servers name files by their real
/// path; the buffer may have been opened through a link).
fn canonical(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string())
}

/// Close the seek window that asked (when it is open on references) and say
/// why. Scheduled: this may run while seek is still opening.
fn close_with(origin: &Origin, msg: &str) {
    let (origin, msg) = (origin.clone(), msg.to_string());
    let _ = wl_nvim::lua::schedule(move || {
        if origin.showing() {
            crate::close();
            warn(&msg);
        }
    });
}

fn warn(msg: &str) {
    let opts = NotifyOptions { title: Some("References".into()), level: Level::Warn, ..Default::default() };
    let _ = notify(msg, opts);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(lnum: usize, col: usize, end_col: Option<usize>) -> Place {
        Place { file: "/f".into(), lnum, col, end_col, text: String::new() }
    }

    fn origin(lnum: usize, col: usize) -> Origin {
        Origin { serial: 0, file: "/f".into(), lnum, col, root: PathBuf::from("/") }
    }

    #[test]
    fn only_the_reference_under_the_cursor_is_left_out() {
        // `v.push(v.len())` on line 3, the cursor on the first `v`.
        let places = [at(3, 4, Some(5)), at(3, 11, Some(12)), at(7, 0, Some(1))];
        assert_eq!(under_cursor(&places, &origin(3, 4)), Some(0));
        assert_eq!(under_cursor(&places, &origin(3, 11)), Some(1));
        assert_eq!(under_cursor(&places, &origin(3, 8)), None);
    }

    #[test]
    fn without_ends_the_nearest_start_before_the_cursor() {
        let places = [at(3, 4, None), at(3, 11, None)];
        assert_eq!(under_cursor(&places, &origin(3, 12)), Some(1));
        assert_eq!(under_cursor(&places, &origin(3, 2)), None);
    }
}
