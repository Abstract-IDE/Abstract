//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("messages").setup({ .. })` applies a table over the current
//! one: every field is optional; anything missing or mistyped keeps its
//! value.
//!
//! ```lua
//! require("messages").setup({
//!   max_lines = 10,           -- a command's longer output opens in the pager
//!   skip = { "completion" },  -- kinds left out (:h ui-messages)
//!   icons = true,             -- on the command line
//!   search_count = true,      -- "[1/3]" beside a match
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The longest output of a typed command shown as a notification (lines).
    /// More opens in the pager.
    pub max_lines: usize,
    /// Kinds of messages not shown (`:h ui-messages`); `:messages` has them.
    pub skip: Vec<String>,
    /// An icon in place of the `:`, `/` or `?` of the command line.
    pub icons: bool,
    /// The number of a match and of all, beside the match searched for.
    pub search_count: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { max_lines: 10, skip: vec!["completion".into()], icons: true, search_count: true }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.max_lines, opts.get::<usize>("max_lines").ok());
        set(&mut self.skip, opts.words("skip"));
        set(&mut self.icons, opts.bool("icons"));
        set(&mut self.search_count, opts.bool("search_count"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_over_the_config() {
        let lua = mlua::Lua::new();
        let t: Table =
            lua.load(r#"{ max_lines = 5, skip = { "undo" }, icons = 1, search_count = false }"#).eval().unwrap();
        let mut c = Config::default();
        c.apply(&t);
        assert_eq!(c, Config { max_lines: 5, skip: vec!["undo".into()], search_count: false, ..Config::default() });
    }
}
