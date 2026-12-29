//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("surround").setup({ .. })` applies a table over the current
//! one: every field is optional; anything missing or mistyped keeps its
//! value.
//!
//! ```lua
//! require("surround").setup({
//!   keys = { add = "ys", visual = "S", insert = false },  -- false: not mapped
//!   aliases = { b = ")", q = { '"', "'", "`" } },         -- several: the nearest
//!   surrounds = { ["*"] = { "**", "**" } },               -- pairs of your own
//!   highlight = true,       -- show what is about to change while asking
//!   move_cursor = "begin",  -- or "stay"
//!   close_tags = { "html" },    -- filetypes where `>` closes a tag; false: none
//!   rename_tags = { "html" },   -- where both ends of a tag are renamed as one
//! })
//! ```

use std::collections::BTreeMap;

use mlua::{Table, Value};
use wl_utils::opts::{Opts, set};

use crate::change::Delims;

/// The keys mapped; an empty one isn't.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys {
    /// Then a motion and a surround.
    pub add: String,
    /// Around the line.
    pub add_line: String,
    /// As `add`, on lines of their own.
    pub add_block: String,
    pub add_line_block: String,
    /// Then a surround.
    pub delete: String,
    /// Then a surround and the one to put in its place.
    pub change: String,
    pub change_block: String,
    /// Around the selection.
    pub visual: String,
    pub visual_block: String,
    /// At the cursor, in insert mode.
    pub insert: String,
    pub insert_block: String,
}

impl Default for Keys {
    fn default() -> Self {
        Self {
            add: "ys".into(),
            add_line: "yss".into(),
            add_block: "yS".into(),
            add_line_block: "ySS".into(),
            delete: "ds".into(),
            change: "cs".into(),
            change_block: "cS".into(),
            visual: "S".into(),
            visual_block: "gS".into(),
            insert: "<C-g>s".into(),
            insert_block: "<C-g>S".into(),
        }
    }
}

/// Where the cursor goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MoveCursor {
    /// To where the surround begins.
    #[default]
    Begin,
    /// Nowhere: it stays on its character.
    Stay,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub keys: Keys,
    /// Characters that stand for another, or for the nearest of several
    /// (adding, for the first).
    pub aliases: BTreeMap<char, Vec<char>>,
    /// Pairs of your own, by their character.
    pub surrounds: BTreeMap<char, Delims>,
    /// Highlight what is about to change, while asking for the surround.
    pub highlight: bool,
    pub move_cursor: MoveCursor,
    /// Filetypes where the `>` that ends a tag puts what closes it after the
    /// cursor.
    pub close_tags: Vec<String>,
    /// Filetypes where changing a tag's name changes it at the other end
    /// too.
    pub rename_tags: Vec<String>,
}

/// Filetypes with tags in them.
const MARKUP: &[&str] = &[
    "astro",
    "blade",
    "eruby",
    "glimmer",
    "handlebars",
    "heex",
    "html",
    "htmldjango",
    "javascript",
    "javascriptreact",
    "jsx",
    "markdown",
    "php",
    "rescript",
    "svelte",
    "templ",
    "tsx",
    "typescriptreact",
    "vue",
    "xhtml",
    "xml",
];

impl Default for Config {
    fn default() -> Self {
        let aliases = [('a', ">"), ('b', ")"), ('B', "}"), ('r', "]"), ('q', "\"'`"), ('s', ")]}>'\"`")];
        Self {
            keys: Keys::default(),
            aliases: aliases.into_iter().map(|(c, of)| (c, of.chars().collect())).collect(),
            surrounds: BTreeMap::new(),
            highlight: true,
            move_cursor: MoveCursor::Begin,
            close_tags: MARKUP.iter().map(|s| s.to_string()).collect(),
            rename_tags: MARKUP.iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// The only character of `s`.
fn single(s: &str) -> Option<char> {
    let mut chars = s.chars();
    chars.next().filter(|_| chars.next().is_none())
}

impl Keys {
    fn apply(&mut self, t: &Table) {
        for (name, key) in [
            ("add", &mut self.add),
            ("add_line", &mut self.add_line),
            ("add_block", &mut self.add_block),
            ("add_line_block", &mut self.add_line_block),
            ("delete", &mut self.delete),
            ("change", &mut self.change),
            ("change_block", &mut self.change_block),
            ("visual", &mut self.visual),
            ("visual_block", &mut self.visual_block),
            ("insert", &mut self.insert),
            ("insert_block", &mut self.insert_block),
        ] {
            let off = (t.bool(name) == Some(false)).then(String::new);
            set(key, t.string(name).or(off));
        }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        if let Some(keys) = opts.table("keys") {
            self.keys.apply(&keys);
        }
        if let Some(t) = opts.table("aliases") {
            for (name, of) in t.pairs::<String, Value>().flatten() {
                let Some(name) = single(&name) else { continue };
                let of: Vec<char> = match of {
                    Value::String(s) => single(&s.to_string_lossy()).into_iter().collect(),
                    Value::Table(t) => t.sequence_values::<String>().flatten().filter_map(|s| single(&s)).collect(),
                    Value::Boolean(false) => {
                        self.aliases.remove(&name);
                        continue;
                    },
                    _ => continue,
                };
                if !of.is_empty() {
                    self.aliases.insert(name, of);
                }
            }
        }
        if let Some(t) = opts.table("surrounds") {
            // Read as any value: `pairs` stops at one it can't convert.
            for (name, pair) in t.pairs::<String, Value>().flatten() {
                let Value::Table(pair) = pair else { continue };
                let (Some(name), Ok(left), Ok(right)) = (single(&name), pair.get::<String>(1), pair.get::<String>(2))
                else {
                    continue;
                };
                if !left.is_empty() && !right.is_empty() {
                    self.surrounds.insert(name, Delims::new(left, right));
                }
            }
        }
        set(&mut self.highlight, opts.bool("highlight"));
        set(
            &mut self.move_cursor,
            opts.string("move_cursor").and_then(|m| match m.as_str() {
                "begin" => Some(MoveCursor::Begin),
                "stay" => Some(MoveCursor::Stay),
                _ => None,
            }),
        );
        for (name, filetypes) in [("close_tags", &mut self.close_tags), ("rename_tags", &mut self.rename_tags)] {
            let off = (opts.bool(name) == Some(false)).then(Vec::new);
            set(filetypes, opts.words(name).or(off));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_over_the_config() {
        let lua = mlua::Lua::new();
        let t: Table = lua
            .load(
                r#"{ keys = { add = "sa", insert = false, change = 1 }, move_cursor = "stay", highlight = "no",
                     close_tags = false, rename_tags = { "xml" },
                     aliases = { x = { "(", "[" }, b = "]", s = false, long = ")", y = 1 },
                     surrounds = { ["*"] = { "**", "**" }, ["_"] = { "_" }, ["+"] = "+" } }"#,
            )
            .eval()
            .unwrap();
        let mut c = Config::default();
        c.apply(&t);
        let mut want = Config {
            move_cursor: MoveCursor::Stay,
            close_tags: vec![],
            rename_tags: vec!["xml".into()],
            ..Config::default()
        };
        want.keys = Keys { add: "sa".into(), insert: "".into(), ..Keys::default() };
        want.aliases.insert('x', vec!['(', '[']);
        want.aliases.insert('b', vec![']']);
        want.aliases.remove(&'s');
        want.surrounds.insert('*', Delims::new("**", "**"));
        assert_eq!(c, want);
    }
}
