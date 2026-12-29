//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("lists").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("lists").setup({
//!   height = 10,              -- of the lists at the bottom
//!   width = 40,               -- of those on the right
//!   preview = true,           -- show the place the cursor is on
//!   symbol_kinds = { "Class", "Function", .. },
//!   quickfix = true,          -- the keys and the preview in its window too
//!   quickfix_height = 10,     -- at most; fewer items take less
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Of the lists at the bottom.
    pub height: u32,
    /// Of the lists on the right.
    pub width: u32,
    /// Show the place the cursor is on, over the window it would open in.
    pub preview: bool,
    /// The LSP symbol kinds that are listed; what is in others is, too.
    pub symbol_kinds: Vec<String>,
    /// The same in the quickfix and location list windows.
    pub quickfix: bool,
    /// How high those get, at most: with fewer items they are lower. 0: left
    /// as they are.
    pub quickfix_height: u32,
}

impl Default for Config {
    fn default() -> Self {
        // `Object`: rust-analyzer's `impl` blocks.
        let kinds = "Class Constructor Enum Field Function Interface Method Module Namespace Object Package Property \
                     Struct";
        Self {
            height: 10,
            width: 40,
            preview: true,
            symbol_kinds: kinds.split_whitespace().map(String::from).collect(),
            quickfix: true,
            quickfix_height: 10,
        }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        let size = |key: &str, min: u32| opts.int(key).and_then(|n| u32::try_from(n).ok()).filter(|n| *n >= min);
        set(&mut self.height, size("height", 1));
        set(&mut self.width, size("width", 1));
        set(&mut self.preview, opts.bool("preview"));
        set(&mut self.symbol_kinds, opts.words("symbol_kinds"));
        set(&mut self.quickfix, opts.bool("quickfix"));
        set(&mut self.quickfix_height, size("quickfix_height", 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_applied_over_the_config() {
        let lua = mlua::Lua::new();
        let mut config = Config::default();
        let opts = "{ height = 0, width = 50, preview = false, symbol_kinds = { 'Enum' }, quickfix_height = 0 }";
        config.apply(&lua.load(opts).eval().unwrap());
        let want = Config {
            width: 50,
            preview: false,
            symbol_kinds: vec!["Enum".into()],
            quickfix_height: 0,
            ..Default::default()
        };
        assert_eq!(config, want);
    }
}
