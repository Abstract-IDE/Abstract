//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("winbar").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("winbar").setup({
//!   symbols = true,           -- false: the file only
//!   separator = "",
//!   ignore_filetypes = {},    -- windows without a bar
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The symbols the cursor is in, after the file.
    pub symbols: bool,
    pub separator: String,
    /// Filetypes whose windows have no bar.
    pub ignore_filetypes: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { symbols: true, separator: "\u{f054}".into(), ignore_filetypes: Vec::new() }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.symbols, opts.bool("symbols"));
        set(&mut self.separator, opts.string("separator"));
        set(&mut self.ignore_filetypes, opts.words("ignore_filetypes"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_applied_over_the_config() {
        let lua = mlua::Lua::new();
        let mut config = Config::default();
        config.apply(&lua.load("{ symbols = 0, separator = '>', ignore_filetypes = { 'x' } }").eval().unwrap());
        assert_eq!(config, Config { separator: ">".into(), ignore_filetypes: vec!["x".into()], ..Default::default() });
    }
}
