//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("hop").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("hop").setup({
//!   keys = "asdfghjkl",       -- what labels are made of, the best ones first
//!   dim = true,               -- gray out the text meanwhile
//!   jump_to_only_one = true,  -- a single word needs no label
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// What labels are made of, the best ones first. At least two.
    pub keys: Vec<char>,
    /// Gray out the text while choosing.
    pub dim: bool,
    /// Jump at once when there is only one place to go.
    pub jump_to_only_one: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { keys: "qwertyuiopasdfghjklzxcvbnm".chars().collect(), dim: true, jump_to_only_one: false }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        let mut keys: Vec<char> = Vec::new();
        for c in opts.string("keys").unwrap_or_default().chars() {
            if !c.is_whitespace() && !c.is_control() && !keys.contains(&c) {
                keys.push(c);
            }
        }
        if keys.len() > 1 {
            self.keys = keys;
        }
        set(&mut self.dim, opts.bool("dim"));
        set(&mut self.jump_to_only_one, opts.bool("jump_to_only_one"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_over_the_config() {
        let lua = mlua::Lua::new();
        let apply = |src: &str| {
            let mut c = Config::default();
            c.apply(&lua.load(src).eval().unwrap());
            c
        };
        let c = apply("{ keys = 'ab a', dim = false, jump_to_only_one = 1 }");
        assert_eq!(c, Config { keys: vec!['a', 'b'], dim: false, jump_to_only_one: false });
        // One key can't tell places apart.
        assert_eq!(apply("{ keys = 'aa' }"), Config::default());
    }
}
