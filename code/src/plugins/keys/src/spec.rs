//! Keys given as a Lua list, mapped and named:
//!
//! ```lua
//! {
//!   { "<Leader>l", group = "LSP" },
//!   { "<Leader>lf", function() .. end, desc = "Format", mode = { "n", "x" } },
//!   { mode = "i", { "<M-x>", "<Cmd>x<CR>", desc = "Save and quit" } },
//! }
//! ```
//!
//! An entry's options (`mode`, `buffer`, `nowait`, `silent`, `remap`,
//! `expr`) are also those of the entries inside it. One with keys and a
//! `desc` only describes keys that do something already.

use std::cell::RefCell;

use mlua::{Table, Value};
use wl_nvim::Mode;
use wl_nvim::lua::vim_fn;
use wp_ui::{Error, Result};

use crate::keys::split;
use crate::tree::{Entry, Kind};

/// What an entry passes on to those in it.
const INHERITED: &[&str] = &["mode", "buffer", "nowait", "silent", "remap", "expr", "replace_keycodes"];

/// A name given to keys, in these modes.
struct Named {
    modes: Vec<String>,
    entry: Entry,
}

thread_local! {
    static NAMED: RefCell<Vec<Named>> = RefCell::default();
}

/// The names of keys in `mode`.
pub fn named(mode: &str) -> Vec<Entry> {
    NAMED.with_borrow(|n| n.iter().filter(|n| n.modes.iter().any(|m| m == mode)).map(|n| n.entry.clone()).collect())
}

/// Name the keys that start with `lhs`.
pub fn group(modes: &[Mode], lhs: &str, name: &str) -> Result<()> {
    remember(modes.iter().map(|m| m.as_str().to_string()).collect(), lhs, name, Kind::Group)
}

fn remember(modes: Vec<String>, lhs: &str, desc: &str, kind: Kind) -> Result<()> {
    let modes: Vec<String> = modes
        .into_iter()
        .flat_map(|m| match m.as_str() {
            "v" => vec!["x".to_string()],
            "" => vec!["n".into(), "x".into(), "o".into()],
            "!" => vec!["i".into(), "c".into()],
            _ => vec![m],
        })
        .collect();
    let raw: mlua::String = vim_fn("api.nvim_replace_termcodes")?.call((lhs, true, true, true))?;
    let keys: String = vim_fn("fn.keytrans")?.call(raw)?;
    let entry = Entry::new(split(&keys), desc, kind);
    NAMED.with_borrow_mut(|named| {
        // Given again (on every LspAttach): the last counts, once.
        named.retain(|n| {
            !(n.entry.keys == entry.keys && n.modes == modes && (n.entry.kind == Kind::Group) == (kind == Kind::Group))
        });
        named.push(Named { modes, entry });
    });
    Ok(())
}

/// Map and name the keys of a list.
pub fn add(list: &Table) -> Result<()> {
    walk(list, &mut |e: &Table| {
        let lhs: String = e.get(1)?;
        let modes = modes(e)?;
        if let Some(name) = e.get::<Option<String>>("group")? {
            return remember(modes, &lhs, &name, Kind::Group);
        }
        let rhs: Value = e.get(2)?;
        let desc: Option<String> = e.get("desc")?;
        if rhs.is_nil() {
            return remember(modes, &lhs, &desc.unwrap_or_default(), Kind::Builtin);
        }
        let opts = wl_nvim::lua::lua().create_table()?;
        for name in INHERITED.iter().filter(|n| **n != "mode") {
            opts.set(*name, e.get::<Value>(*name)?)?;
        }
        if e.get::<Value>("silent")?.is_nil() {
            opts.set("silent", true)?;
        }
        opts.set("desc", desc)?;
        Ok(vim_fn("keymap.set")?.call::<()>((modes, lhs, rhs, opts))?)
    })
}

/// Call `f` with each entry that has keys; the first error is returned,
/// after the rest.
fn walk(entry: &Table, f: &mut impl FnMut(&Table) -> Result<()>) -> Result<()> {
    let mut result = Ok(());
    if entry.get::<Value>(1)?.is_string() {
        let done = f(entry).map_err(|e| {
            let lhs: String = entry.get(1).unwrap_or_default();
            Error::invalid(format!("{lhs}: {e}"))
        });
        result = result.and(done);
    }
    for i in 1..=entry.raw_len() {
        let Value::Table(inner) = entry.get::<Value>(i)? else { continue };
        for name in INHERITED {
            if inner.get::<Value>(*name)?.is_nil() {
                inner.set(*name, entry.get::<Value>(*name)?)?;
            }
        }
        result = result.and(walk(&inner, f));
    }
    result
}

/// `mode = { "n", "x" }`, `"n"` or `"nx"`; normal mode without.
fn modes(entry: &Table) -> Result<Vec<String>> {
    match entry.get::<Value>("mode")? {
        Value::Nil => Ok(vec!["n".into()]),
        Value::String(s) => {
            let s = s.to_str()?.to_string();
            Ok(if s.is_empty() { vec![s] } else { s.chars().map(String::from).collect() })
        },
        Value::Table(list) => Ok(list.sequence_values().collect::<mlua::Result<_>>()?),
        other => Err(Error::invalid(format!("mode is a {}", other.type_name()))),
    }
}

/// What a mapping without a description says: its keys, without what only
/// Neovim reads.
pub fn describe(rhs: &str) -> String {
    let mut text = rhs.trim();
    if let Some(name) = text.strip_prefix("<Plug>") {
        return name.trim_start_matches('(').trim_end_matches(')').into();
    }
    for start in ["<Cmd>", "<cmd>", "<CMD>", ":", "<C-U>", "<C-u>", "call ", "lua "] {
        text = text.strip_prefix(start).unwrap_or(text);
    }
    text.trim_end_matches("<CR>").trim_end_matches("<cr>").trim().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_have_the_options_of_those_around_them() {
        let lua = mlua::Lua::new();
        let list: Table = lua
            .load(
                r#"{
                    { "a", group = "A" },
                    { mode = { "i", "t" }, nowait = true, { "b", "x" }, { { "c", "y", mode = "nx", nowait = false } } },
                    { "d", "z" },
                }"#,
            )
            .eval()
            .unwrap();
        let mut seen = Vec::new();
        walk(&list, &mut |e| {
            seen.push((e.get::<String>(1)?, modes(e)?.concat(), e.get::<Option<bool>>("nowait")?));
            Ok(())
        })
        .unwrap();
        let entry = |k: &str, m: &str, w| (k.to_string(), m.to_string(), w);
        assert_eq!(
            seen,
            [entry("a", "n", None), entry("b", "it", Some(true)), entry("c", "nx", Some(false)), entry("d", "n", None)]
        );
    }

    #[test]
    fn one_wrong_entry_does_not_stop_the_rest() {
        let lua = mlua::Lua::new();
        let list: Table = lua.load("{ { 'a' }, { 'b' }, { 'c' } }").eval().unwrap();
        let mut seen = 0;
        let result = walk(&list, &mut |e| {
            seen += 1;
            if e.get::<String>(1)? == "a" { Err(Error::invalid("no")) } else { Ok(()) }
        });
        assert_eq!(seen, 3);
        assert!(result.unwrap_err().to_string().contains("a: "));
    }

    #[test]
    fn a_mapping_describes_itself() {
        assert_eq!(describe("<Plug>(GitSigns)"), "GitSigns");
        assert_eq!(describe("<Cmd>Trouble toggle<CR>"), "Trouble toggle");
        assert_eq!(describe(":<C-U>call foo()<CR>"), "foo()");
        assert_eq!(describe("ggVG"), "ggVG");
    }
}
