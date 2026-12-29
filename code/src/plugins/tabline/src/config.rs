//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("tabline").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("tabline").setup({
//!   ignore_filetypes = {},            -- windows that are no file: a sidebar
//!   name_var = "abstract_tab_name",   -- the tab variable a tab is named by
//!   max_name = 40,                    -- longer names are cut
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Filetypes whose windows are left out: they name no tab and aren't
    /// listed (a file explorer's sidebar).
    pub ignore_filetypes: Vec<String>,
    /// The tab variable (`t:`) a plugin names its tab with.
    pub name_var: String,
    /// The most cells a name takes.
    pub max_name: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self { ignore_filetypes: Vec::new(), name_var: "abstract_tab_name".into(), max_name: 40 }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.ignore_filetypes, opts.words("ignore_filetypes"));
        set(&mut self.name_var, opts.string("name_var").filter(|v| !v.is_empty()));
        set(&mut self.max_name, opts.int("max_name").filter(|&n| n > 0).map(|n| n as usize));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_over_the_config() {
        let lua = mlua::Lua::new();
        let t: Table = lua.load(r#"{ ignore_filetypes = { "tree" }, name_var = "", max_name = 0 }"#).eval().unwrap();
        let mut c = Config::default();
        c.apply(&t);
        assert_eq!(c, Config { ignore_filetypes: vec!["tree".into()], ..Config::default() });
    }
}
