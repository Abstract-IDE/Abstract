//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("helpview").setup({ .. })` applies a table over the current
//! one: every field is optional; anything missing or mistyped keeps its
//! value.
//!
//! ```lua
//! require("helpview").setup({
//!   rule = "─",        -- drawn across the window between chapters; "" for as written
//!   code_label = true, -- the language of a code block, and how to run it
//!   short_urls = true, -- an icon in place of https://
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// What the lines between chapters and sections are drawn with, across
    /// the window. Empty: they stay as written.
    pub rule: String,
    /// The language of a code block, and the key that runs it.
    pub code_label: bool,
    /// An icon in place of a URL's `https://`.
    pub short_urls: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { rule: "─".into(), code_label: true, short_urls: true }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.rule, opts.string("rule"));
        set(&mut self.code_label, opts.bool("code_label"));
        set(&mut self.short_urls, opts.bool("short_urls"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_over_the_config() {
        let lua = mlua::Lua::new();
        let t: Table = lua.load(r#"{ rule = "", code_label = 1, short_urls = false }"#).eval().unwrap();
        let mut c = Config::default();
        c.apply(&t);
        assert_eq!(c, Config { rule: String::new(), short_urls: false, ..Config::default() });
    }
}
