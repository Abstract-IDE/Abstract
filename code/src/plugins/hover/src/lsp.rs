//! What the language servers say about the symbol under the cursor.

use std::rc::Rc;

use mlua::{Function, Table, Value};
use wl_nvim::extmark::{Extmark, Namespace};
use wl_nvim::lua::{self, vim_fn};
use wl_nvim::{Buffer, Window};
use wp_ui::Result;

use crate::popup::Content;

const HOVER: &str = "textDocument/hover";
/// Above semantic tokens and diagnostics (`vim.hl.priorities.user`).
const PRIORITY: u32 = 200;

/// Whether a server attached to `buf` answers this.
pub fn knows(buf: Buffer) -> bool {
    let clients = || -> Result<Vec<Table>> {
        let filter = lua::lua().create_table()?;
        filter.set("bufnr", buf.id())?;
        filter.set("method", HOVER)?;
        Ok(vim_fn("lsp.get_clients")?.call(filter)?)
    };
    clients().is_ok_and(|c| !c.is_empty())
}

/// Where what is described is marked while the popup is open.
pub fn namespace() -> Namespace {
    Namespace::create("abstract_hover")
}

pub fn ask(win: Window, buf: Buffer, answer: Rc<dyn Fn(Option<Content>)>) -> Result<()> {
    let l = lua::lua();
    let params = l.create_function(move |_, client: Table| {
        let encoding: String = client.get("offset_encoding")?;
        let make = vim_fn("lsp.util.make_position_params").map_err(mlua::Error::external)?;
        make.call::<Table>((win.id(), encoding))
    })?;
    let done = l.create_function(move |_, results: Table| {
        let lines = read(buf, &results).map_err(mlua::Error::external)?;
        // Not from inside the request: a server in this process answers at
        // once.
        let answer = answer.clone();
        lua::schedule(move || answer((!lines.is_empty()).then_some(Content::Markdown(lines))))
            .map_err(mlua::Error::external)
    })?;
    vim_fn("lsp.buf_request_all")?.call::<Value>((buf.id(), HOVER, params, done))?;
    Ok(())
}

/// The answers as one text, each under its server's name when there are
/// several.
fn read(buf: Buffer, results: &Table) -> Result<Vec<String>> {
    let mut answers: Vec<(i64, Table)> = Vec::new();
    for pair in results.pairs::<i64, Table>() {
        let (client, answer) = pair?;
        if let Ok(Value::Table(result)) = answer.get::<Value>("result") {
            answers.push((client, result));
        }
    }
    answers.sort_by_key(|(client, _)| *client);

    let to_markdown: Function = vim_fn("lsp.util.convert_input_to_markdown_lines")?;
    let mut texts: Vec<(i64, Vec<String>)> = Vec::new();
    for (client, result) in &answers {
        let contents: Value = result.get("contents")?;
        if contents.is_nil() {
            continue;
        }
        let lines: Vec<String> = match &contents {
            Value::Table(t) if t.get::<Option<String>>("kind").ok().flatten().as_deref() == Some("plaintext") => {
                let text: String = t.get("value").unwrap_or_default();
                if text.trim().is_empty() { Vec::new() } else { plain(&text) }
            },
            _ => to_markdown.call(contents)?,
        };
        if lines.iter().all(|l| l.trim().is_empty()) {
            continue;
        }
        if let Ok(Value::Table(range)) = result.get::<Value>("range") {
            // Decoration: without it, the rest is still shown.
            let _ = mark(buf, *client, &range);
        }
        texts.push((*client, lines));
    }
    if let [(_, only)] = &mut texts[..] {
        return Ok(std::mem::take(only));
    }
    let mut out = Vec::new();
    for (client, lines) in texts {
        if !out.is_empty() {
            out.push("---".into());
        }
        out.push(format!("# {}", client_of(client)?.get::<String>("name")?));
        out.extend(lines);
    }
    Ok(out)
}

/// Text that isn't markdown, as markdown that shows it as it is.
fn plain(text: &str) -> Vec<String> {
    let lines = text.trim_matches('\n').split('\n').map(String::from);
    std::iter::once("````text".into()).chain(lines).chain(["````".into()]).collect()
}

fn client_of(id: i64) -> Result<Table> {
    Ok(vim_fn("lsp.get_client_by_id")?.call(id)?)
}

fn mark(buf: Buffer, client: i64, range: &Table) -> Result<()> {
    let encoding: String = client_of(client)?.get("offset_encoding")?;
    let at: Table = vim_fn("range.lsp")?.call((buf.id(), range, encoding))?;
    let mark = Extmark {
        end_row: Some(at.get("end_row")?),
        end_col: Some(at.get("end_col")?),
        hl_group: Some("LspReferenceTarget".into()),
        priority: Some(PRIORITY),
        ..Default::default()
    };
    buf.set_extmark(namespace(), at.get("start_row")?, at.get("start_col")?, &mark)?;
    Ok(())
}
