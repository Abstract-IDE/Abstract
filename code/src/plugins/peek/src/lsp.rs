//! Asking the language servers, and choosing when they know several places.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Table, Value};
use wl_nvim::lua::{self, vim_fn};
use wl_nvim::{Buffer, Window, vimscript};
use wp_ui::Result;

use crate::setup::{inform, report};
use crate::window::{self, discard};

/// What to look for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Definition,
    TypeDefinition,
    Implementation,
    Declaration,
    References,
}

impl Kind {
    pub const ALL: [Kind; 5] =
        [Kind::Definition, Kind::TypeDefinition, Kind::Implementation, Kind::Declaration, Kind::References];

    /// Its name in the command and in Lua.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Definition => "definition",
            Kind::TypeDefinition => "type_definition",
            Kind::Implementation => "implementation",
            Kind::Declaration => "declaration",
            Kind::References => "references",
        }
    }

    fn method(self) -> &'static str {
        match self {
            Kind::Definition => "textDocument/definition",
            Kind::TypeDefinition => "textDocument/typeDefinition",
            Kind::Implementation => "textDocument/implementation",
            Kind::Declaration => "textDocument/declaration",
            Kind::References => "textDocument/references",
        }
    }

    /// As it reads in a sentence.
    fn text(self) -> &'static str {
        match self {
            Kind::TypeDefinition => "type definition",
            kind => kind.name(),
        }
    }
}

/// Somewhere in a file: `row` 1-based, `col` a 0-based byte.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    file: String,
    row: usize,
    col: usize,
    end: (usize, usize),
    text: String,
}

/// Show where the symbol under the cursor is defined, used, and so on.
pub fn peek(kind: Kind) -> Result<()> {
    let (win, buf) = (Window::current(), Buffer::current());
    let l = lua::lua();
    let filter = l.create_table()?;
    filter.set("bufnr", buf.id())?;
    filter.set("method", kind.method())?;
    if vim_fn("lsp.get_clients")?.call::<Table>(filter)?.is_empty() {
        inform(&format!("No language server here can find the {}", kind.text()));
        return Ok(());
    }
    let params = l.create_function(move |l, client: Table| {
        let encoding: String = client.get("offset_encoding")?;
        let make = vim_fn("lsp.util.make_position_params").map_err(mlua::Error::external)?;
        let params: Table = make.call((win.id(), encoding))?;
        if kind == Kind::References {
            let context = l.create_table()?;
            context.set("includeDeclaration", true)?;
            params.set("context", context)?;
        }
        Ok(params)
    })?;
    let at = win.cursor()?;
    let done = l.create_function(move |_, results: Table| {
        let places = read(&results).map_err(mlua::Error::external)?;
        // Not from inside the request: a server in this process answers at
        // once.
        lua::schedule(move || {
            // The cursor has moved on: it was about something else.
            if Window::current() == win && Buffer::current() == buf && win.cursor().is_ok_and(|c| c == at) {
                report(show(kind, places));
            }
        })
        .map_err(mlua::Error::external)
    })?;
    vim_fn("lsp.buf_request_all")?.call::<Value>((buf.id(), kind.method(), params, done))?;
    Ok(())
}

/// The places in the servers' answers, each once.
fn read(results: &Table) -> Result<Vec<Place>> {
    let mut answers: Vec<(i64, Table)> = Vec::new();
    for pair in results.pairs::<i64, Table>() {
        let (client, answer) = pair?;
        if let Ok(Value::Table(result)) = answer.get::<Value>("result") {
            answers.push((client, result));
        }
    }
    answers.sort_by_key(|(client, _)| *client);
    let mut places: Vec<Place> = Vec::new();
    for (client, result) in answers {
        let Some(client) = vim_fn("lsp.get_client_by_id")?.call::<Option<Table>>(client)? else { continue };
        let encoding: String = client.get("offset_encoding")?;
        // One place, or a list of them.
        let list = if result.contains_key("uri")? || result.contains_key("targetUri")? {
            lua::lua().create_sequence_from([result])?
        } else {
            result
        };
        let items: Table = vim_fn("lsp.util.locations_to_items")?.call((list, encoding))?;
        for item in items.sequence_values::<Table>() {
            let item = item?;
            let number = |key: &str| item.get::<Option<usize>>(key).ok().flatten().unwrap_or(1).max(1);
            let place = Place {
                file: item.get("filename")?,
                row: number("lnum"),
                col: number("col") - 1,
                end: (number("end_lnum"), number("end_col") - 1),
                text: item.get::<Option<String>>("text")?.unwrap_or_default().trim().to_string(),
            };
            if !places.iter().any(|p| (&p.file, p.row, p.col) == (&place.file, place.row, place.col)) {
                places.push(place);
            }
        }
    }
    Ok(places)
}

fn show(kind: Kind, mut places: Vec<Place>) -> Result<()> {
    match places.len() {
        0 => {
            inform(&match kind {
                Kind::References => "No references found".to_string(),
                _ => format!("No {} found", kind.text()),
            });
            Ok(())
        },
        1 => go(&places.remove(0)),
        _ => choose(kind, places),
    }
}

/// The buffer of a file, and whether it was made for this.
fn buffer(file: &str) -> Result<(Buffer, bool)> {
    let known: i64 = vimscript::call("bufexists", (file,))?;
    let buf = Buffer::from_id(vimscript::call("bufadd", (file,))?);
    let loaded = buf.is_loaded();
    vimscript::call::<wl_nvim::Value>("bufload", (buf.id(),))?;
    Ok((buf, known == 0 || !loaded && !buf.option::<bool>("buflisted")?))
}

fn go(place: &Place) -> Result<()> {
    let (buf, made) = buffer(&place.file)?;
    window::show(buf, place.row, place.col, made)
}

/// A list of the places (`vim.ui.select`), each previewed.
fn choose(kind: Kind, places: Vec<Place>) -> Result<()> {
    let l = lua::lua();
    let items = l.create_sequence_from(1..=places.len())?;
    let places = Rc::new(places);
    // Loaded for the preview only.
    let made: Rc<RefCell<Vec<Buffer>>> = Rc::default();
    let opts = l.create_table()?;
    let name = match kind {
        Kind::References => kind.name().to_string(),
        _ => format!("{}s", kind.text()),
    };
    opts.set("prompt", name[..1].to_uppercase() + &name[1..])?;
    let of = places.clone();
    opts.set(
        "format_item",
        l.create_function(move |_, i: usize| {
            let Some(p) = of.get(i - 1) else { return Ok(String::new()) };
            let file: String = vimscript::call("fnamemodify", (p.file.as_str(), ":~:.")).unwrap_or(p.file.clone());
            Ok(format!("{file}:{}  {}", p.row, p.text))
        })?,
    )?;
    let (of, loaded) = (places.clone(), made.clone());
    opts.set(
        "preview_item",
        l.create_function(move |l, i: usize| {
            let Some(p) = of.get(i - 1) else { return Ok(None) };
            let (buf, new) = buffer(&p.file).map_err(mlua::Error::external)?;
            if new && !loaded.borrow().contains(&buf) {
                loaded.borrow_mut().push(buf);
            }
            let shown = l.create_table()?;
            shown.set("buf", buf.id())?;
            shown.set("pos", [p.row, p.col])?;
            shown.set("pos_end", [p.end.0, p.end.1])?;
            Ok(Some(shown))
        })?,
    )?;
    let chosen = l.create_function(move |_, (_, i): (Value, Option<usize>)| {
        let place = i.and_then(|i| places.get(i - 1)).cloned();
        let made = made.take();
        // After the list is gone.
        lua::schedule(move || {
            if let Some(place) = place {
                report((|| {
                    let (buf, new) = buffer(&place.file)?;
                    window::show(buf, place.row, place.col, new || made.contains(&buf))
                })());
            }
            made.into_iter().for_each(discard);
        })
        .map_err(mlua::Error::external)
    })?;
    vim_fn("ui.select")?.call::<()>((items, opts, chosen))?;
    Ok(())
}
