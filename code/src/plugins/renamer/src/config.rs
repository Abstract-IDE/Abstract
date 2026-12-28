//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("renamer").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("renamer").setup({
//!   title = "Rename",   -- the prompt's title
//!   min_width = 15,     -- the prompt fits the name, within these
//!   max_width = 45,
//!   highlight = true,   -- where the symbol is used, while asking
//!   quickfix = true,    -- list what changed in the quickfix list
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The prompt's title.
    pub title: String,
    /// The prompt's width fits the name, within `min_width..=max_width`.
    pub min_width: u32,
    pub max_width: u32,
    /// Highlight where the symbol is used in the buffer while asking.
    pub highlight: bool,
    /// List what changed in the quickfix list (without opening it).
    pub quickfix: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { title: "Rename".into(), min_width: 15, max_width: 45, highlight: true, quickfix: true }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        let width = |key: &str| opts.int(key).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
        set(&mut self.title, opts.string("title"));
        set(&mut self.min_width, width("min_width"));
        set(&mut self.max_width, width("max_width"));
        set(&mut self.highlight, opts.bool("highlight"));
        set(&mut self.quickfix, opts.bool("quickfix"));
    }
}
