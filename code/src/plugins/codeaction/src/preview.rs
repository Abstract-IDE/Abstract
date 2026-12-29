//! The preview of an action: a buffer with what it changes, as a diff.
//!
//! The edit is applied to a copy of each file, by Neovim's own function, and
//! the copy compared with the file: what shows is what applying it does.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

use mlua::{Function, Lua, Table, Value};
use wl_nvim::lua::{self, vim_fn};
use wl_nvim::{Buffer, vimscript};
use wp_ui::{Error, Result};

use crate::changes::{self, Change, command, text};
use crate::config::Config;

const RESOLVE: &str = "codeAction/resolve";

/// The previews of one list of actions.
#[derive(Clone)]
pub struct Previews {
    config: Config,
    /// What each action seen so far shows. The key is the item's table, which
    /// the list holds on to for as long as it is open.
    seen: Rc<RefCell<HashMap<*const c_void, Vec<String>>>>,
}

impl Previews {
    pub fn new(config: Config) -> Self {
        Self { config, seen: Rc::default() }
    }

    /// `preview_item` for `item`, one of those `vim.lsp.buf.code_action()`
    /// gives `vim.ui.select`: `{ action, ctx }`.
    pub fn of(&self, l: &Lua, item: &Table) -> Result<Table> {
        let buf = Buffer::scratch()?;
        // Gone when the list shows another.
        buf.set_option("bufhidden", "wipe")?;
        let shown = l.create_table()?;
        shown.set("buf", buf.id())?;

        let key = item.to_pointer();
        if let Some(lines) = self.seen.borrow().get(&key) {
            fill(buf, lines)?;
            return Ok(shown);
        }
        let action: Table = item.get("action")?;
        let ctx: Table = item.get("ctx")?;
        let client: Option<Table> = vim_fn("lsp.get_client_by_id")?.call(ctx.get::<Value>("client_id")?)?;
        let Some(client) = client else {
            fill(buf, &note("The language server is gone"))?;
            return Ok(shown);
        };
        if needs_resolve(&action, &client)? {
            // One with an edit is most likely what it will say.
            let known = matches!(action.get::<Value>("edit")?, Value::Table(_));
            let now =
                if known { self.lines(&action, &encoding(&client)) } else { note("Asking the language server…") };
            fill(buf, &now)?;
            let (this, encoding) = (self.clone(), encoding(&client));
            let given = action.clone();
            let handler = l.create_function(move |_, (err, resolved): (Value, Value)| {
                let lines = match (err, resolved) {
                    (Value::Nil, Value::Table(resolved)) => this.lines(&resolved, &encoding),
                    // Applied as it was given, then.
                    (Value::Table(_), _) if has(&given, "edit") || has(&given, "command") => {
                        this.lines(&given, &encoding)
                    },
                    (Value::Table(e), _) => {
                        let why = e.get::<String>("message").unwrap_or_default();
                        note(&format!("The language server can't say: {why}"))
                    },
                    _ => note("The language server says nothing about it"),
                };
                // Another action may be selected by now: this one's buffer is
                // gone, what it shows is kept.
                if buf.is_valid() {
                    let _ = fill(buf, &lines);
                }
                this.seen.borrow_mut().insert(key, lines);
                Ok(())
            })?;
            let request: Function = client.get("request")?;
            request.call::<Value>((client, RESOLVE, action, handler, ctx.get::<Value>("bufnr")?))?;
            return Ok(shown);
        }
        let lines = self.lines(&action, &encoding(&client));
        fill(buf, &lines)?;
        self.seen.borrow_mut().insert(key, lines);
        Ok(shown)
    }

    /// What `action` does, for people.
    fn lines(&self, action: &Table, encoding: &str) -> Vec<String> {
        if let Ok(Value::Table(disabled)) = action.get::<Value>("disabled") {
            let why = disabled.get::<String>("reason").unwrap_or_default();
            return note(&format!("Can't be done here: {why}"));
        }
        let mut lines = match action.get::<Value>("edit") {
            Ok(Value::Table(edit)) => {
                diff(&edit, encoding, self.config).unwrap_or_else(|e| note(&format!("Can't show the changes: {e}")))
            },
            _ => Vec::new(),
        };
        if lines.len() > self.config.max_lines {
            let more = lines.len() - self.config.max_lines;
            lines.truncate(self.config.max_lines);
            lines.push(format!("… {more} more lines"));
        }
        if let Some(command) = command(action) {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.extend(note(&format!("Runs `{command}`: what it changes is known once it is done")));
        }
        if lines.is_empty() { note("Changes nothing") } else { lines }
    }
}

fn note(text: &str) -> Vec<String> {
    text.lines().map(|l| format!("  {l}")).collect()
}

fn fill(buf: Buffer, lines: &[String]) -> Result<()> {
    buf.set_lines(.., lines)?;
    // Highlighted as a diff, without what a filetype sets off.
    Ok(buf.set_option("syntax", "diff")?)
}

fn encoding(client: &Table) -> String {
    client.get("offset_encoding").unwrap_or_else(|_| "utf-16".into())
}

fn has(action: &Table, key: &str) -> bool {
    matches!(action.get::<Value>(key), Ok(Value::Table(_) | Value::String(_)))
}

/// Whether the server has more to say about `action`: as Neovim decides it
/// when applying.
fn needs_resolve(action: &Table, client: &Table) -> Result<bool> {
    // A command, or one that can't be done, is all there is.
    if matches!(action.get::<Value>("command")?, Value::String(_)) || action.get::<Value>("disabled")? != Value::Nil {
        return Ok(false);
    }
    if action.get::<Value>("edit")? != Value::Nil && action.get::<Value>("command")? != Value::Nil {
        return Ok(false);
    }
    Ok(client.get::<Function>("supports_method")?.call((client, RESOLVE))?)
}

/// A file as it is, and a copy being edited.
struct Copy {
    uri: String,
    before: String,
    buf: Buffer,
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = self.buf.delete(true);
    }
}

fn diff(edit: &Table, encoding: &str, config: Config) -> Result<Vec<String>> {
    let mut files: Vec<String> = Vec::new();
    let mut copies: Vec<Copy> = Vec::new();
    for change in changes::read(edit) {
        match change {
            Change::Create(uri) => files.push(format!("new file {}", name(&uri)?)),
            Change::Delete(uri) => files.push(format!("deleted file {}", name(&uri)?)),
            Change::Rename { from, to } => {
                files.push(format!("rename from {}", name(&from)?));
                files.push(format!("rename to {}", name(&to)?));
                // Edited under its new name from here on.
                if let Some(copy) = copies.iter_mut().find(|c| c.uri == from) {
                    copy.uri = to;
                } else {
                    copies.push(copy(&from, to)?);
                }
            },
            Change::Text { uri, edits } => {
                let at = match copies.iter().position(|c| c.uri == uri) {
                    Some(at) => at,
                    None => {
                        copies.push(copy(&uri, uri.clone())?);
                        copies.len() - 1
                    },
                };
                apply(&edits, copies[at].buf, encoding)?;
            },
        }
    }
    let mut lines = files;
    for copy in &copies {
        let after = text(&copy.buf.lines(..)?);
        let hunks = compare(&copy.before, &after, config.context)?;
        if hunks.is_empty() {
            continue;
        }
        let name = name(&copy.uri)?;
        lines.push(format!("--- {name}"));
        lines.push(format!("+++ {name}"));
        lines.extend(hunks.lines().map(String::from));
    }
    Ok(lines)
}

/// The text of the file at `uri`, in a scratch buffer of its own: as it is
/// in its buffer, else on disk; empty when there is no such file (yet).
fn copy(uri: &str, named: String) -> Result<Copy> {
    let path = path(uri)?;
    let open = Buffer::list().into_iter().find(|b| b.is_loaded() && b.name().is_ok_and(|n| n == path));
    let lines = match open {
        Some(buf) => buf.lines(..)?,
        None => {
            let text = std::fs::read(&path).unwrap_or_default();
            String::from_utf8_lossy(&text).lines().map(String::from).collect()
        },
    };
    let buf = Buffer::scratch()?;
    buf.set_lines(.., &lines)?;
    // Not `lines`: what a buffer can't hold (a NUL) is no change.
    Ok(Copy { uri: named, before: text(&buf.lines(..)?), buf })
}

/// Apply `TextEdit`s to `buf`. Neovim sorts the ones it is given in place,
/// and asks before those that want confirming: it gets a copy without that.
fn apply(edits: &Table, buf: Buffer, encoding: &str) -> Result<()> {
    let edits: Table = vim_fn("deepcopy")?.call(edits)?;
    for edit in edits.sequence_values::<Table>() {
        edit?.set("annotationId", Value::Nil)?;
    }
    Ok(vim_fn("lsp.util.apply_text_edits")?.call((edits, buf.id(), encoding))?)
}

fn compare(before: &str, after: &str, context: u32) -> Result<String> {
    let opts = lua::lua().create_table()?;
    opts.set("ctxlen", context)?;
    opts.set("algorithm", "histogram")?;
    opts.set("indent_heuristic", true)?;
    let diff: Value = vim_fn("text.diff")?.call((before, after, opts))?;
    match diff {
        Value::String(s) => Ok(s.to_string_lossy()),
        _ => Err(Error::invalid("no diff")),
    }
}

fn path(uri: &str) -> Result<String> {
    Ok(vim_fn("uri.to_fname")?.call(uri)?)
}

/// The file at `uri`, from the working directory or `~` when it is there.
fn name(uri: &str) -> Result<String> {
    Ok(vimscript::call("fnamemodify", (path(uri)?, ":~:."))?)
}
