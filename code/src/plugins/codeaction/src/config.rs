//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("codeaction").setup({ .. })` applies a table over the current
//! one: every field is optional; anything missing or mistyped keeps its
//! value.
//!
//! ```lua
//! require("codeaction").setup({
//!   context = 3,        -- unchanged lines around each change
//!   max_lines = 2000,   -- of a diff, at most
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Unchanged lines shown around each change.
    pub context: u32,
    /// The most lines of a diff to show.
    pub max_lines: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self { context: 3, max_lines: 2000 }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.context, opts.int("context").and_then(|n| u32::try_from(n).ok()));
        set(&mut self.max_lines, opts.int("max_lines").and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_applied_over_the_config() {
        let lua = mlua::Lua::new();
        let mut config = Config::default();
        config.apply(&lua.load("{ context = 0, max_lines = 'many' }").eval().unwrap());
        assert_eq!(config, Config { context: 0, ..Default::default() });
        config.apply(&lua.load("{ context = -1, max_lines = 0 }").eval().unwrap());
        assert_eq!(config, Config { context: 0, ..Default::default() });
    }
}
