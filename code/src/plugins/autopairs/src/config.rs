//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("autopairs").setup({ .. })` applies a table over the current
//! one: every field is optional; anything missing or mistyped keeps its
//! value.
//!
//! ```lua
//! require("autopairs").setup({
//!   brackets = { ["("] = ")", ["["] = "]", ["{"] = "}" },
//!   quotes = { '"', "'", "`" },
//!   cr = true,                        -- <CR> opens a pair over three lines
//!   bs = true,                        -- <BS> deletes an empty pair
//!   ignore_filetypes = { "seek" },    -- nothing closes itself in these
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Opening and closing brackets.
    pub brackets: Vec<(char, char)>,
    pub quotes: Vec<char>,
    /// `<CR>` between a pair opens it over three lines.
    pub cr: bool,
    /// `<BS>` between an empty pair deletes both.
    pub bs: bool,
    /// Filetypes where nothing closes itself.
    pub ignore_filetypes: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            brackets: vec![('(', ')'), ('[', ']'), ('{', '}')],
            quotes: vec!['"', '\'', '`'],
            cr: true,
            bs: true,
            ignore_filetypes: Vec::new(),
        }
    }
}

/// The only character of `s`.
fn single(s: &str) -> Option<char> {
    let mut chars = s.chars();
    chars.next().filter(|_| chars.next().is_none())
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        if let Some(t) = opts.table("brackets") {
            let mut brackets: Vec<_> = t
                .pairs::<String, String>()
                .flatten()
                .filter_map(|(open, close)| Some((single(&open)?, single(&close)?)))
                .filter(|(open, close)| open != close)
                .collect();
            brackets.sort_unstable();
            self.brackets = brackets;
        }
        set(&mut self.quotes, opts.words("quotes").map(|q| q.iter().filter_map(|q| single(q)).collect()));
        set(&mut self.cr, opts.bool("cr"));
        set(&mut self.bs, opts.bool("bs"));
        set(&mut self.ignore_filetypes, opts.words("ignore_filetypes"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_over_the_config() {
        let lua = mlua::Lua::new();
        let t: Table = lua
            .load(r#"{ brackets = { ["<"] = ">", ["ab"] = "c", ["|"] = "|" }, quotes = { "'", "''" }, bs = false, cr = 1 }"#)
            .eval()
            .unwrap();
        let mut c = Config::default();
        c.apply(&t);
        assert_eq!(c, Config { brackets: vec![('<', '>')], quotes: vec!['\''], bs: false, ..Config::default() });
    }
}
