//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("keys").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("keys").setup({
//!   delay_ms = 200,           -- before the popup; marks and such don't wait
//!   close_after_ms = 5000,    -- without a key; 0: never
//!   presets = true,           -- Neovim's own keys too
//!   spelling_suggestions = 20,
//!   ignore_filetypes = {},    -- buffers where keys are left alone
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// How long a prefix waits for the next key before the popup shows.
    /// Marks, registers and spelling show at once.
    pub delay_ms: u64,
    /// How long the popup stays without a key before it closes, as with
    /// `<Esc>`; 0: until one comes.
    pub close_after_ms: u64,
    /// Neovim's own keys too, not only mappings.
    pub presets: bool,
    /// How many words `z=` shows.
    pub spelling_suggestions: u32,
    /// Filetypes whose buffers' keys are left alone.
    pub ignore_filetypes: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            delay_ms: 200,
            close_after_ms: 5000,
            presets: true,
            spelling_suggestions: 20,
            ignore_filetypes: Vec::new(),
        }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.delay_ms, opts.int("delay_ms").and_then(|n| n.try_into().ok()));
        set(&mut self.close_after_ms, opts.int("close_after_ms").and_then(|n| n.try_into().ok()));
        set(&mut self.presets, opts.bool("presets"));
        set(&mut self.spelling_suggestions, opts.int("spelling_suggestions").and_then(|n| n.try_into().ok()));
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
        config.apply(&lua.load("{ delay_ms = 500, presets = 1, ignore_filetypes = { 'x' } }").eval().unwrap());
        assert_eq!(config, Config { delay_ms: 500, ignore_filetypes: vec!["x".into()], ..Default::default() });
        config.apply(&lua.load("{ close_after_ms = 0 }").eval().unwrap());
        assert_eq!(config.close_after_ms, 0);
        config.apply(&lua.load("{ close_after_ms = -1 }").eval().unwrap());
        assert_eq!(config.close_after_ms, 0);
    }
}
