//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("session").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("session").setup({
//!   dir = vim.fn.stdpath("data") .. "/.cache/sessions",
//!   autosave = true,  -- when quitting, and before loading another
//!   ignore_filetypes = { "gitcommit", "gitrebase" },
//!   options = { "buffers", "curdir", "tabpages" },  -- 'sessionoptions'
//! })
//! ```

use std::path::PathBuf;

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Where the sessions are; `None` is `.cache/sessions` in Neovim's data
    /// directory.
    pub dir: Option<PathBuf>,
    /// Save when quitting, and before loading another. Not with no file
    /// open: that would forget what was there.
    pub autosave: bool,
    /// Filetypes that aren't worth a session, nor a place in one.
    pub ignore_filetypes: Vec<String>,
    /// What is saved ('sessionoptions').
    pub options: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect();
        Self {
            dir: None,
            autosave: true,
            ignore_filetypes: words(&["gitcommit", "gitrebase"]),
            options: words(&["buffers", "curdir", "folds", "globals", "help", "tabpages", "winsize"]),
        }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.dir, opts.string("dir").filter(|d| !d.is_empty()).map(|d| Some(d.into())));
        set(&mut self.autosave, opts.bool("autosave"));
        set(&mut self.ignore_filetypes, opts.words("ignore_filetypes"));
        set(&mut self.options, opts.words("options"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_over_the_config() {
        let lua = mlua::Lua::new();
        let t: Table = lua.load(r#"{ dir = "/s", autosave = "no", options = { "curdir" } }"#).eval().unwrap();
        let mut c = Config::default();
        c.apply(&t);
        assert_eq!(c, Config { dir: Some("/s".into()), options: vec!["curdir".into()], ..Config::default() });
    }
}
