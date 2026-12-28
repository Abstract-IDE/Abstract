//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("grapple").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("grapple").setup({
//!   scope = "git",  -- or "git_branch", "cwd", "global"
//!   icons = true,   -- the files' icons in the list
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

use crate::scope::Scope;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// What has tags of its own.
    pub scope: Scope,
    /// Show the files' icons in the list.
    pub icons: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { scope: Scope::Git, icons: true }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.scope, opts.string("scope").and_then(|s| Scope::parse(&s)));
        set(&mut self.icons, opts.bool("icons"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_over_the_config() {
        let lua = mlua::Lua::new();
        let mut c = Config::default();
        c.apply(&lua.load(r#"{ scope = "cwd", icons = false }"#).eval().unwrap());
        assert_eq!(c, Config { scope: Scope::Cwd, icons: false });
        c.apply(&lua.load(r#"{ scope = "moon", icons = "x" }"#).eval().unwrap());
        assert_eq!(c, Config { scope: Scope::Cwd, icons: false });
    }
}
