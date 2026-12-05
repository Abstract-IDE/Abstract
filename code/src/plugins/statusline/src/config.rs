//! Options: [`Config`], given to [`crate::setup`]; from Lua,
//! `require("statusline").setup({ exclude_filetypes, hide_filetypes,
//! hidden_clients, ignored_floats })` applies a table over the current one
//! (`ignored_floats = { { filetype = "seek" }, { buftype = "terminal" } }`).

use mlua::Table;
use wl_utils::opts::{Opts, set};

use crate::window_kind::WindowKind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Filetypes that show just the file name (`%f`).
    pub exclude_filetypes: Vec<String>,
    /// Filetypes whose status line is blank, in the editor's background.
    pub hide_filetypes: Vec<String>,
    /// Language servers not listed (a buffer with only these shows none).
    pub hidden_clients: Vec<String>,
    /// Floating windows the line ignores: while one of these has the
    /// cursor, the line keeps showing the window that was in use before, in
    /// the mode it was in.
    pub ignored_floats: Vec<WindowKind>,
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
            ignored_floats: Vec::new(),
        }
    }
}

impl Config {
    /// Apply `require("statusline").setup({ .. })`'s table over this.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.exclude_filetypes, opts.words("exclude_filetypes"));
        set(&mut self.hide_filetypes, opts.words("hide_filetypes"));
        set(&mut self.hidden_clients, opts.words("hidden_clients"));
        if let Some(list) = opts.table("ignored_floats") {
            self.ignored_floats =
                list.sequence_values::<Table>().flatten().filter_map(|t| WindowKind::from_lua(&t)).collect();
        }
    }
}
