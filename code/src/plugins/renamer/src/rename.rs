//! Renaming: find a server that can, ask for the name, apply its edit.
//!
//! The servers attached to the buffer that rename are asked in turn whether
//! they can here (`textDocument/prepareRename`; one without it is taken at
//! its word), and the first that can does all of it: a second server's edit
//! would be for text the first has already changed.
//!
//! The LSP client is Lua-only, so this goes through mlua (neovim-rs' Lua).

use std::cell::Cell;
use std::rc::Rc;

use mlua::{Function, Table, Value};
use wl_nvim::extmark::{Extmark, Namespace};
use wl_nvim::lua::{self, Level, vim_fn};
use wl_nvim::{Buffer, Dict, Window, vimscript};
use wp_ui::geometry::{Dim, Position, Size};
use wp_ui::widget::{Input, InputOptions};
use wp_ui::{Error, Result};

use crate::config::Config;
use crate::edits::{self, Changes, Encoding, Pos};

const RENAME: &str = "textDocument/rename";
const PREPARE: &str = "textDocument/prepareRename";
const HIGHLIGHT: &str = "textDocument/documentHighlight";

/// Above semantic tokens and diagnostics (`vim.hl.priorities.user`); the
/// symbol itself above its other uses.
const PRIORITY: u32 = 200;

/// Rename the symbol under the cursor, asking for its new name beside it.
pub fn rename() -> Result<()> {
    start(None)
}

/// Rename the symbol under the cursor to `name`.
pub fn rename_to(name: &str) -> Result<()> {
    start(Some(name.to_string()))
}

/// A server that renames, with the cursor's position as it counts.
struct Client {
    client: Table,
    encoding: Encoding,
    encoding_name: String,
    params: Table,
}

impl Client {
    fn supports(&self, method: &str, buf: Buffer) -> bool {
        self.client
            .get::<Function>("supports_method")
            .and_then(|f| f.call((self.client.clone(), method, buf.id())))
            .unwrap_or(false)
    }

    /// Send a request about the symbol; `then` gets the error or the result.
    /// `false` when the server is gone.
    fn request(
        &self,
        method: &str,
        params: &Table,
        buf: Buffer,
        then: impl Fn(std::result::Result<Option<Table>, String>) + 'static,
    ) -> Result<bool> {
        let handler = lua::lua().create_function(move |_, (err, result): (Value, Value)| {
            then(match (err, result) {
                (Value::Table(e), _) => Err(e.get("message").unwrap_or_else(|_| "the request failed".into())),
                (_, Value::Table(t)) => Ok(Some(t)),
                _ => Ok(None),
            });
            Ok(())
        })?;
        Ok(self
            .client
            .get::<Function>("request")?
            .call((self.client.clone(), method, params, handler, buf.id()))?)
    }
}

/// One rename, from the key to the edit.
struct Rename {
    win: Window,
    buf: Buffer,
    /// The cursor and the text when it started: the positions sent are
    /// theirs.
    cursor: (usize, usize),
    tick: u64,
    /// The word under the cursor.
    word: String,
    clients: Vec<Client>,
    /// The new name, when it was given.
    name: Option<String>,
    config: Config,
}

fn start(name: Option<String>) -> Result<()> {
    let (win, buf) = (Window::current(), Buffer::current());
    let clients = clients(win, buf)?;
    if clients.is_empty() {
        say("No language server that renames is attached", Level::Warn);
        return Ok(());
    }
    let rename = Rename {
        win,
        buf,
        cursor: win.cursor()?,
        tick: buf.changedtick()?,
        word: vimscript::call("expand", ("<cword>",))?,
        clients,
        name,
        config: crate::config(),
    };
    try_client(Rc::new(rename), 0, None)
}

fn clients(win: Window, buf: Buffer) -> Result<Vec<Client>> {
    let filter = lua::lua().create_table()?;
    filter.set("bufnr", buf.id())?;
    filter.set("method", RENAME)?;
    let found: Vec<Table> = vim_fn("lsp.get_clients")?.call(filter)?;
    found
        .into_iter()
        .map(|client| {
            let name: String = client.get("offset_encoding").unwrap_or_else(|_| "utf-16".into());
            let params = vim_fn("lsp.util.make_position_params")?.call((win.id(), name.as_str()))?;
            Ok(Client { client, encoding: Encoding::parse(&name), encoding_name: name, params })
        })
        .collect()
}

/// Ask server `i` whether it can rename here, and go on with it, or with the
/// next one. `why` is what the last server said against it.
fn try_client(r: Rc<Rename>, i: usize, why: Option<String>) -> Result<()> {
    let Some(client) = r.clients.get(i) else {
        match why {
            Some(e) => say(&format!("Can't rename this: {e}"), Level::Warn),
            None => say("Nothing to rename here", Level::Warn),
        }
        return Ok(());
    };
    if !client.supports(PREPARE, r.buf) {
        return if r.word.is_empty() { try_client(r, i + 1, why) } else { go_on(r, i, word_under_cursor) };
    }
    let this = r.clone();
    let sent = client.request(PREPARE, &client.params, r.buf, move |answer| {
        let r = this.clone();
        // Not from inside the request: a server in this process answers at
        // once.
        later(move || match answer {
            Ok(Some(symbol)) => go_on(r, i, |r, encoding| Symbol::read(&symbol, r, encoding)),
            Ok(None) => try_client(r, i + 1, None),
            Err(e) => try_client(r, i + 1, Some(e)),
        });
    })?;
    if sent { Ok(()) } else { try_client(r, i + 1, why) }
}

/// What is being renamed.
struct Symbol {
    name: String,
    /// Row and byte columns, when the server said.
    at: Option<(usize, usize, usize)>,
}

/// The word under the cursor, for a server that doesn't say what it renames.
fn word_under_cursor(r: &Rename, _: Encoding) -> Symbol {
    Symbol { name: r.word.clone(), at: None }
}

impl Symbol {
    /// `prepareRename`'s answer: a range, a range with a placeholder, or
    /// `{ defaultBehavior }` (the word under the cursor).
    fn read(answer: &Table, r: &Rename, encoding: Encoding) -> Self {
        let range = match answer.get::<Value>("range") {
            Ok(Value::Table(t)) => edits::range(&t),
            _ => edits::range(answer),
        };
        let at = range.and_then(|range| span(r.buf, range, encoding));
        let text = at.and_then(|(row, from, to)| r.buf.line(row).ok()??.get(from..to).map(String::from));
        let name = answer.get::<Option<String>>("placeholder").ok().flatten().or(text);
        Self { name: name.unwrap_or_else(|| r.word.clone()), at }
    }
}

/// A range within a line as its row and byte columns.
fn span(buf: Buffer, (start, end): (Pos, Pos), encoding: Encoding) -> Option<(usize, usize, usize)> {
    let line = buf.line(start.0).ok()??;
    let to = if end.0 == start.0 { encoding.byte(&line, end.1) } else { line.len() };
    Some((start.0, encoding.byte(&line, start.1), to))
}

/// Server `i` renames: to the name given, or the one asked for.
fn go_on(r: Rc<Rename>, i: usize, symbol: impl FnOnce(&Rename, Encoding) -> Symbol) -> Result<()> {
    let symbol = symbol(&r, r.clients[i].encoding);
    match r.name.clone() {
        Some(name) => send(r, i, symbol.name, name),
        // Moved on while the server was thinking: don't get in the way.
        None if !r.still_there() => Ok(()),
        None => ask(r, i, symbol),
    }
}

impl Rename {
    fn unchanged(&self) -> bool {
        self.buf.is_valid() && self.buf.changedtick().is_ok_and(|t| t == self.tick)
    }

    fn still_there(&self) -> bool {
        self.unchanged()
            && Window::current() == self.win
            && Buffer::current() == self.buf
            && self.win.cursor().is_ok_and(|c| c == self.cursor)
    }
}

fn ask(r: Rc<Rename>, i: usize, symbol: Symbol) -> Result<()> {
    let (row, col) = symbol.at.map_or((r.cursor.0, r.cursor.1), |(row, from, _)| (row + 1, from));
    let cell = match r.win.cell_of(row, col)? {
        // Its start is scrolled out of view.
        None => r.win.cell_of(r.cursor.0, r.cursor.1)?,
        cell => cell,
    };
    let input = Input::new(InputOptions {
        title: Some(format!(" {} ", r.config.title)),
        width: Size { width: Dim::Fit { min: r.config.min_width, max: r.config.max_width }, height: Dim::Cells(1) },
        position: cell.map_or(Position::Center, |(row, col)| Position::Beside { row, col }),
        initial: symbol.name.clone(),
        // Edited the Vim way: `<Esc>` to normal mode, `<Esc>`/`q` there
        // cancels.
        vim_modes: true,
        ..Default::default()
    })?;
    let marks = Marks::new(&r, i, &symbol);
    let clear = marks.clone();
    let opened = input.open(move |name| {
        clear.clear();
        let name = name.map(|n| n.trim().to_string()).unwrap_or_default();
        if !name.is_empty() && name != symbol.name {
            report(send(r.clone(), i, symbol.name.clone(), name));
        }
    });
    if opened.is_err() {
        marks.clear();
    }
    opened
}

/// The symbol, and where else it is used in the buffer, highlighted while
/// asking.
#[derive(Clone)]
struct Marks {
    buf: Buffer,
    ns: Namespace,
    cleared: Rc<Cell<bool>>,
}

impl Marks {
    fn new(r: &Rename, i: usize, symbol: &Symbol) -> Self {
        let marks = Self {
            buf: r.buf,
            ns: Namespace::create("abstract_renamer"),
            cleared: Rc::new(Cell::new(!r.config.highlight)),
        };
        if !r.config.highlight {
            return marks;
        }
        if let Some(at) = symbol.at {
            marks.add(at, "LspReferenceTarget", PRIORITY + 1);
        }
        let client = &r.clients[i];
        if client.supports(HIGHLIGHT, r.buf) {
            let (this, encoding) = (marks.clone(), client.encoding);
            // Decoration: without it, the rename goes on.
            let _ = client.request(HIGHLIGHT, &client.params, r.buf, move |answer| {
                let Ok(Some(uses)) = answer else { return };
                for u in uses.sequence_values::<Table>().flatten() {
                    let range = u.get::<Table>("range").ok().and_then(|t| edits::range(&t));
                    if let Some(at) = range.and_then(|range| span(this.buf, range, encoding)) {
                        this.add(at, "LspReferenceText", PRIORITY);
                    }
                }
            });
        }
        marks
    }

    fn add(&self, (row, from, to): (usize, usize, usize), group: &str, priority: u32) {
        // Answered after the prompt was closed.
        if self.cleared.get() {
            return;
        }
        let mark = Extmark {
            end_row: Some(row),
            end_col: Some(to),
            hl_group: Some(group.into()),
            priority: Some(priority),
            ..Default::default()
        };
        let _ = self.buf.set_extmark(self.ns, row, from, &mark);
    }

    fn clear(&self) {
        if !self.cleared.replace(true) && self.buf.is_valid() {
            let _ = self.buf.clear_namespace(self.ns, ..);
        }
    }
}

/// Have server `i` rename `old` to `new`, and apply what it answers.
fn send(r: Rc<Rename>, i: usize, old: String, new: String) -> Result<()> {
    let client = &r.clients[i];
    client.params.set("newName", new.as_str())?;
    let this = r.clone();
    let sent = client.request(RENAME, &client.params, r.buf, move |answer| {
        let (r, old, new) = (this.clone(), old.clone(), new.clone());
        later(move || match answer {
            Ok(Some(edit)) => apply(&r, i, &edit, &old, &new),
            Ok(None) => {
                say("The language server changed nothing", Level::Warn);
                Ok(())
            },
            Err(e) => {
                say(&format!("Couldn't rename `{old}`: {e}"), Level::Error);
                Ok(())
            },
        });
    })?;
    if !sent {
        return Err(Error::invalid("the language server is gone"));
    }
    Ok(())
}

fn apply(r: &Rename, i: usize, edit: &Table, old: &str, new: &str) -> Result<()> {
    // The edit is for the text as it was.
    if !r.unchanged() {
        say(&format!("`{old}` not renamed: the text changed meanwhile"), Level::Warn);
        return Ok(());
    }
    let client = &r.clients[i];
    let changes = Changes::read(edit, |uri| vim_fn("uri.to_fname").ok()?.call(uri).ok());
    if changes.is_empty() {
        say("The language server changed nothing", Level::Warn);
        return Ok(());
    }
    vim_fn("lsp.util.apply_workspace_edit")?.call::<()>((edit, client.encoding_name.as_str()))?;
    if r.config.quickfix && changes.count() > 0 {
        quickfix(&format!("Rename {old} to {new}"), &changes, client.encoding)?;
    }
    say(&summary(&changes, old, new), Level::Info);
    Ok(())
}

/// `` `a` is now `b`: 5 places in 2 files ``.
fn summary(changes: &Changes, old: &str, new: &str) -> String {
    let n = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let mut msg =
        format!("`{old}` is now `{new}`: {} in {}", n(changes.count(), "place"), n(changes.files.len(), "file"));
    if changes.renamed > 0 {
        msg.push_str(&format!(", {} renamed", n(changes.renamed, "file")));
    }
    // Neovim changes the buffers, not the files — but renames files at once,
    // and what refers to them is only right once saved.
    if changes.files.len() > 1 || changes.renamed > 0 {
        msg.push_str("\nNot saved yet (`:wa` saves them all)");
    }
    msg
}

/// List what changed, where it is now, as a new quickfix list (`:colder`
/// brings the one before it back). Not opened.
fn quickfix(title: &str, changes: &Changes, encoding: Encoding) -> Result<()> {
    let buffers: Vec<(String, Buffer)> = Buffer::list().into_iter().filter_map(|b| Some((b.name().ok()?, b))).collect();
    let mut items = Vec::with_capacity(changes.count());
    for (file, edits) in &changes.files {
        let buf = buffers.iter().find(|(name, _)| name == file).map(|&(_, b)| b);
        let line = |row: usize| buf.and_then(|b| b.line(row).ok().flatten()).unwrap_or_default();
        for (start, end) in edits::places_after(edits, encoding) {
            let text = line(start.0);
            let mut item = Dict::new();
            item.insert("filename", file.as_str());
            item.insert("lnum", start.0 as i64 + 1);
            item.insert("col", encoding.byte(&text, start.1) as i64 + 1);
            item.insert("end_lnum", end.0 as i64 + 1);
            item.insert("end_col", encoding.byte(&line(end.0), end.1) as i64 + 1);
            item.insert("text", text.trim());
            items.push(item);
        }
    }
    let mut what = Dict::new();
    what.insert("title", title);
    what.insert("items", items);
    vimscript::call::<wl_nvim::Value>("setqflist", (Vec::<wl_nvim::Value>::new(), " ", what))?;
    Ok(())
}

/// Run `f` on the next tick, showing its error.
fn later(f: impl FnOnce() -> Result<()> + 'static) {
    let _ = lua::schedule(move || report(f()));
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        say(&e.to_string(), Level::Error);
    }
}

fn say(msg: &str, level: Level) {
    let _ = lua::notify_titled(msg, level, "Rename");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::Edit;

    #[test]
    fn the_summary_counts_places_and_files() {
        let edit = Edit { start: (0, 0), end: (0, 1), text: "b".into() };
        let mut c = Changes { files: vec![("/x".into(), vec![edit.clone()])], renamed: 0 };
        assert_eq!(summary(&c, "a", "b"), "`a` is now `b`: 1 place in 1 file");
        c.files.push(("/y".into(), vec![edit.clone(), edit]));
        c.renamed = 1;
        assert_eq!(
            summary(&c, "a", "b"),
            "`a` is now `b`: 3 places in 2 files, 1 file renamed\nNot saved yet (`:wa` saves them all)"
        );
        // Another file refers to the renamed one.
        c.files.truncate(1);
        assert!(summary(&c, "a", "b").contains("Not saved yet"));
    }
}
