//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("peek").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("peek").setup({
//!   width = 80,          -- of the text, when there is room
//!   height = 15,
//!   close_key = "q",     -- in the window; "" for none
//!   open_key = "<CR>",   -- show it in the window below instead
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The size of the text, when there is room.
    pub width: u32,
    pub height: u32,
    /// Closes the window, from inside it. Empty: no key.
    pub close_key: String,
    /// Shows the file in the window below instead, at the cursor.
    pub open_key: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { width: 80, height: 15, close_key: "q".into(), open_key: "<CR>".into() }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        let size = |key: &str| opts.int(key).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
        set(&mut self.width, size("width"));
        set(&mut self.height, size("height"));
        set(&mut self.close_key, opts.string("close_key"));
        set(&mut self.open_key, opts.string("open_key"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_applied_over_the_config() {
        let lua = mlua::Lua::new();
        let mut config = Config::default();
        config.apply(&lua.load("{ width = 0, height = 20, close_key = '', open_key = 5 }").eval().unwrap());
        assert_eq!(config, Config { height: 20, close_key: String::new(), ..Default::default() });
    }
}
