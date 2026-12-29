//! Where a buffer's symbols come from: the language server, the headings of
//! a Markdown text, or else the syntax tree.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{Table, Value};
use wl_nvim::lua::{self, vim_fn};
use wl_nvim::{Buffer, autocmd, editor};
use wp_ui::Result;

use crate::kinds::Kind;
use crate::symbols::{Pos, Symbol, headings, nest};
use crate::{bar, treesitter};

const METHOD: &str = "textDocument/documentSymbol";
/// The text may still be changing.
const ASK_AFTER_MS: u64 = 300;
/// A server that has just started knows nothing yet: it is asked again,
/// after longer and longer.
const TRIES: u32 = 6;

/// A buffer's symbols, all of them.
pub struct Tree {
    pub symbols: Vec<Symbol>,
    /// What the columns count.
    pub encoding: String,
}

#[derive(Default)]
struct Known {
    tree: Option<Rc<Tree>>,
    /// The text (`changedtick`) it is of.
    tick: u64,
    /// The last question: answers to others come late.
    asked: u64,
    tries: u32,
}

thread_local! {
    static KNOWN: RefCell<HashMap<Buffer, Known>> = RefCell::default();
}

fn with<R>(buf: Buffer, f: impl FnOnce(&mut Known) -> R) -> R {
    KNOWN.with_borrow_mut(|k| f(k.entry(buf).or_default()))
}

/// The symbols of a buffer, when something knows them all; else see
/// [`treesitter`].
pub fn tree(buf: Buffer) -> Result<Option<Rc<Tree>>> {
    if buf.filetype()? != "markdown" {
        return Ok(with(buf, |k| k.tree.clone()));
    }
    let tick = buf.changedtick()?;
    if let Some(tree) = with(buf, |k| k.tree.clone().filter(|_| k.tick == tick)) {
        return Ok(Some(tree));
    }
    let tree = Rc::new(Tree { symbols: headings(&buf.lines(..)?), encoding: "utf-8".into() });
    with(buf, |k| (k.tree, k.tick) = (Some(tree.clone()), tick));
    Ok(Some(tree))
}

/// The symbols of a buffer, from whatever knows them.
pub fn symbols(buf: Buffer) -> Result<Rc<Tree>> {
    if let Some(tree) = tree(buf)? {
        return Ok(tree);
    }
    // A text without a parser, or a parser that fails: none.
    let symbols = nest(treesitter::all(buf).unwrap_or_default());
    Ok(Rc::new(Tree { symbols, encoding: "utf-8".into() }))
}

/// Other symbols are known than before.
fn changed() {
    bar::update_soon(true);
    let _ = autocmd::exec(&["User"], Some("AbstractSymbolsChanged"), None::<wl_nvim::Value>);
}

/// The symbols beside the one of `depth` that `pos` is in, where there is no
/// [`tree`].
pub fn beside(buf: Buffer, pos: Pos, depth: usize) -> Result<Vec<Symbol>> {
    treesitter::beside(buf, pos, depth)
}

fn clients(buf: Buffer) -> Result<usize> {
    let filter = lua::lua().create_table()?;
    filter.set("bufnr", buf.id())?;
    filter.set("method", METHOD)?;
    Ok(vim_fn("lsp.get_clients")?.call::<Table>(filter)?.raw_len())
}

/// Ask the language servers for a buffer's symbols, soon; once however often
/// this is called until then.
pub fn refresh(buf: Buffer) {
    with(buf, |k| k.tries = 0);
    ask_in(buf, ASK_AFTER_MS);
}

/// [`refresh`], if nothing is known of it: a server may have finished
/// loading.
pub fn refresh_unknown(buf: Buffer) {
    if with(buf, |k| k.tree.is_none()) {
        refresh(buf);
    }
}

fn ask_in(buf: Buffer, ms: u64) {
    let asked = with(buf, |k| {
        k.asked += 1;
        k.asked
    });
    let _ = lua::defer(ms, move || {
        if buf.is_valid() && !editor::exiting() && with(buf, |k| k.asked == asked) {
            let _ = ask(buf, asked);
        }
    });
}

fn ask(buf: Buffer, asked: u64) -> Result<()> {
    if clients(buf)? == 0 {
        // Gone, or never there.
        if buf.filetype()? != "markdown" && with(buf, |k| k.tree.take()).is_some() {
            changed();
        }
        return Ok(());
    }
    let tick = buf.changedtick()?;
    let l = lua::lua();
    let params = l.create_table()?;
    params.set("textDocument", vim_fn("lsp.util.make_text_document_params")?.call::<Table>(buf.id())?)?;
    let done = l.create_function(move |_, results: Table| {
        let tree = read(&results).unwrap_or_default();
        let again = with(buf, |k| {
            if k.asked != asked {
                return None;
            }
            match tree {
                Some(tree) => (k.tree, k.tick) = (Some(Rc::new(tree)), tick),
                // What was known is still better than nothing, for now.
                None if k.tries < TRIES => {
                    k.tries += 1;
                    return Some(500 << k.tries);
                },
                None => k.tree = None,
            }
            None
        });
        match again {
            Some(ms) => ask_in(buf, ms),
            None => changed(),
        }
        Ok(())
    })?;
    vim_fn("lsp.buf_request_all")?.call::<Value>((buf.id(), METHOD, params, done))?;
    Ok(())
}

pub fn forget_gone() {
    KNOWN.with_borrow_mut(|k| k.retain(|buf, _| buf.is_valid()));
}

/// The first answer that has symbols.
fn read(results: &Table) -> Result<Option<Tree>> {
    let mut answers: Vec<(i64, Table)> = Vec::new();
    for pair in results.pairs::<i64, Table>() {
        let (client, answer) = pair?;
        if let Ok(Value::Table(list)) = answer.get::<Value>("result") {
            answers.push((client, list));
        }
    }
    answers.sort_by_key(|(client, _)| *client);
    for (client, list) in answers {
        // The older kind of answer is a flat list.
        let flat = list.get::<Option<Table>>(1)?.is_some_and(|first| first.contains_key("location").unwrap_or(false));
        let symbols = read_list(&list)?;
        if symbols.is_empty() {
            continue;
        }
        let client: Option<Table> = vim_fn("lsp.get_client_by_id")?.call(client)?;
        let encoding = client.and_then(|c| c.get("offset_encoding").ok()).unwrap_or_else(|| "utf-16".into());
        return Ok(Some(Tree { symbols: if flat { nest(symbols) } else { symbols }, encoding }));
    }
    Ok(None)
}

fn read_list(list: &Table) -> Result<Vec<Symbol>> {
    let pos = |range: &Table, end: &str| -> Result<Pos> {
        let at: Table = range.get(end)?;
        Ok((at.get("line")?, at.get("character")?))
    };
    let mut out = Vec::new();
    for item in list.sequence_values::<Table>() {
        let item = item?;
        let range: Table = match item.get::<Option<Table>>("location")? {
            Some(location) => location.get("range")?,
            None => item.get("range")?,
        };
        let start = pos(&range, "start")?;
        let at = match item.get::<Option<Table>>("selectionRange")? {
            Some(name) => pos(&name, "start")?,
            None => start,
        };
        let children = match item.get::<Value>("children")? {
            Value::Table(children) => read_list(&children)?,
            _ => Vec::new(),
        };
        out.push(Symbol {
            name: item.get("name")?,
            kind: Kind::Lsp(item.get("kind")?),
            start,
            end: pos(&range, "end")?,
            at,
            children,
        });
    }
    // In the order of the text: not every server's.
    out.sort_by_key(|s| s.start);
    Ok(out)
}
