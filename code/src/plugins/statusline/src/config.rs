//! Options: [`Config`], given to [`crate::setup`]; from Lua,
//! `require("statusline").setup({ exclude_filetypes, hide_filetypes,
//! hidden_clients })` applies a table over the current one.

use mlua::Table;
use wl_utils::opts::{Opts, set};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Filetypes that show just the file name (`%f`).
    pub exclude_filetypes: Vec<String>,
    /// Filetypes whose status line is blank, in the editor's background.
    pub hide_filetypes: Vec<String>,
    /// Language servers not listed (a buffer with only these shows none).
    pub hidden_clients: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect();
        Self {
            exclude_filetypes: words(&[
                "NvimTree",
                "Outline",
                "TelescopePrompt",
                "Trouble",
                "neo-tree",
                "dashboard",
                "lir",
                "neogitstatus",
                "packer",
                "spectre_panel",
                "startify",
                "toggleterm",
            ]),
            hide_filetypes: words(&["alpha"]),
            hidden_clients: words(&["null-ls"]),
        }
    }
}

impl Config {
    /// Apply `require("statusline").setup({ .. })`'s table over this.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.exclude_filetypes, opts.words("exclude_filetypes"));
        set(&mut self.hide_filetypes, opts.words("hide_filetypes"));
        set(&mut self.hidden_clients, opts.words("hidden_clients"));
    }
}
