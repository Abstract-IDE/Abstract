//! `:DB`, as in vim-dadbod:
//!
//! - `:DB [conn] {statements}` runs them on `conn` (a connection's name or a
//!   URL), else on the buffer's connection (`b:db`, `t:db`, `g:db`), else on
//!   one picked from a list;
//! - `:[range]DB [conn]` runs the lines in the range;
//! - `:DB [conn] < file` runs a file;
//! - `:DB [conn]` alone opens the connection's query buffer;
//! - `:DB b:db = {conn}` (or `g:`, `t:`, `w:`) sets which connection a
//!   buffer, every buffer, a tab or a window uses;
//! - `:DB!` sends the input as one statement instead of splitting it.

use wl_nvim::{Buffer, Window, vimscript};
use wp_ui::Result;
use wp_ui::nvim::CommandArgs;

use crate::connections::{self, Connection, Origin};
use crate::state::{invalid, message, report};
use crate::{buffer, drivers, results};

/// `:DB …`.
pub fn command(args: CommandArgs) -> Result<()> {
    let text = args.args.trim();
    if let Some((var, spec)) = assignment(text) {
        return assign(var, spec);
    }
    let (first, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let (conn, input) = match connections::resolve(first).filter(|_| !first.is_empty()) {
        // A connection's name or a URL first; a name wins over a statement
        // starting with the same word.
        Some(c) => (Some(c), rest.trim().to_owned()),
        None => (connections::of_buffer(Buffer::current()), text.to_owned()),
    };
    let input = if let Some(path) = input.strip_prefix('<') {
        let path = expand_path(path.trim());
        std::fs::read_to_string(&path).map_err(|e| invalid(format!("{path}: {e}")))?
    } else if input.is_empty() && args.range > 0 {
        let lines = Buffer::current().lines(args.line1 - 1..args.line2)?;
        lines.join("\n")
    } else {
        input
    };
    let whole = args.bang;
    match conn {
        Some(c) if input.trim().is_empty() => buffer::open_query(&c),
        Some(c) => run_text(c, &input, whole),
        None => pick(move |c| {
            if input.trim().is_empty() {
                report(buffer::open_query(&c));
            } else {
                report(run_text(c, &input, whole));
            }
        }),
    }
}

/// Split `input` into statements (unless `whole`) and run them on `conn`.
pub fn run_text(conn: Connection, input: &str, whole: bool) -> Result<()> {
    let statements = if whole {
        vec![input.trim().to_owned()]
    } else {
        let style = drivers::for_url(&conn.url_now())
            .map(|(_, d)| d.statements)
            .ok_or_else(|| invalid(format!("no driver for {}", conn.display_url())))?;
        crate::core::split::statements(style, input).into_iter().map(|s| s.text).collect()
    };
    results::start(conn, statements, whole)
}

/// `b:db = spec` → (`"b:db"`, `"spec"`).
fn assignment(text: &str) -> Option<(&str, &str)> {
    let (lhs, rhs) = text.split_once('=')?;
    let lhs = lhs.trim();
    let (scope, name) = lhs.split_once(':')?;
    let valid = matches!(scope, "b" | "g" | "t" | "w")
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    (valid && !rhs.trim().is_empty()).then(|| (lhs, rhs.trim()))
}

fn assign(var: &str, spec: &str) -> Result<()> {
    let conn = connections::resolve(spec).ok_or_else(|| invalid(format!("\"{spec}\" is no connection or URL")))?;
    let (scope, name) = var.split_once(':').unwrap_or(("g", var));
    match scope {
        "b" => {
            Buffer::current().set_var(name, spec)?;
            if name == "db" {
                buffer::attach(Buffer::current())?;
            }
        },
        "w" => Window::current().set_var(name, spec)?,
        "t" => vimscript::command(&format!("let t:{name} = {}", vim_string(spec)))?,
        _ => wl_nvim::editor::set_var(name, spec)?,
    }
    message(&format!("{var} = {}", conn.name), wp_ui::view::Level::Info);
    Ok(())
}

/// A Vim string literal of `s`.
fn vim_string(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn expand_path(path: &str) -> String {
    vimscript::call::<String>("expand", (path,)).unwrap_or_else(|_| path.to_owned())
}

/// Ask which connection to use (Seek's picker, through `vim.ui.select`),
/// then call `then` with it. "Add a connection…" is offered last.
pub fn pick(then: impl FnOnce(Connection) + 'static) -> Result<()> {
    let conns = connections::all();
    let lua = wp_ui::lua::lua()?;
    let items = lua.create_table()?;
    for c in &conns {
        let driver = c.driver_name().unwrap_or("?");
        items.push(format!("{}  ({driver})", c.name))?;
    }
    const ADD: &str = "+ Add a connection…";
    items.push(ADD)?;
    let opts = lua.create_table()?;
    opts.set("prompt", "Connection")?;
    let then = std::cell::RefCell::new(Some(then));
    let on_choice = lua.create_function(move |_, (_item, idx): (mlua::Value, Option<usize>)| {
        let Some(i) = idx else { return Ok(()) };
        let Some(f) = then.borrow_mut().take() else { return Ok(()) };
        match conns.get(i - 1) {
            Some(c) => f(c.clone()),
            None => report(crate::sidebar::add_connection(Some(Box::new(f)))),
        }
        Ok(())
    })?;
    let select: mlua::Function = lua.load("return vim.ui.select").eval()?;
    select.call::<()>((items, opts, on_choice))?;
    Ok(())
}

/// The name `b:db` gets for `conn`: its name when it has one, else its URL.
pub fn spec_of(conn: &Connection) -> String {
    if conn.origin == Origin::Url { conn.url.clone() } else { conn.name.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assignments() {
        assert_eq!(assignment("b:db = postgres://h/x"), Some(("b:db", "postgres://h/x")));
        assert_eq!(assignment("g:prod=sqlite:a.db?x=1"), Some(("g:prod", "sqlite:a.db?x=1")));
        assert_eq!(assignment("SELECT a = 1"), None);
        assert_eq!(assignment("b:db ="), None);
        assert_eq!(assignment("x:db = y"), None);
    }
}
