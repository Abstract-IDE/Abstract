//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("git").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("git").setup({
//!   signs = {                 -- one or two cells each; "" for none
//!     add = "│", change = "│", delete = "_", topdelete = "‾",
//!     changedelete = "~", untracked = "┆",
//!   },
//!   staged_signs = true,      -- fainter, what is staged and not committed
//!   untracked = false,        -- signs in files git doesn't have
//!   priority = 6,             -- of the signs
//!   update_ms = 100,          -- after the last change of the text
//!   max_lines = 40000,        -- no signs in longer files
//!   line_blame = false,       -- who changed the cursor's line, after it
//!   line_blame_delay_ms = 1000,
//!   line_blame_format = "{author}, {time} - {summary}",   -- and {sha}
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

use crate::hunks::Sign;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signs {
    pub add: String,
    pub change: String,
    pub delete: String,
    pub topdelete: String,
    pub changedelete: String,
    pub untracked: String,
}

impl Signs {
    pub fn text(&self, sign: Sign) -> &str {
        match sign {
            Sign::Add => &self.add,
            Sign::Change => &self.change,
            Sign::Delete => &self.delete,
            Sign::TopDelete => &self.topdelete,
            Sign::ChangeDelete => &self.changedelete,
            Sign::Untracked => &self.untracked,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The text of each sign, of one or two cells. Empty: no sign.
    pub signs: Signs,
    /// Also show, fainter, what is staged and not committed.
    pub staged_signs: bool,
    /// Signs in files git doesn't have, on every line.
    pub untracked: bool,
    pub priority: u32,
    /// How long after the last change of the text the signs follow.
    pub update_ms: u64,
    /// Files with more lines have no signs.
    pub max_lines: usize,
    /// Show who changed the line the cursor is on, at its end.
    pub line_blame: bool,
    pub line_blame_delay_ms: u64,
    /// With `{author}`, `{time}`, `{summary}` and `{sha}`.
    pub line_blame_format: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            signs: Signs {
                add: "│".into(),
                change: "│".into(),
                delete: "_".into(),
                topdelete: "‾".into(),
                changedelete: "~".into(),
                untracked: "┆".into(),
            },
            staged_signs: true,
            untracked: false,
            priority: 6,
            update_ms: 100,
            max_lines: 40_000,
            line_blame: false,
            line_blame_delay_ms: 1000,
            line_blame_format: "{author}, {time} - {summary}".into(),
        }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        if let Some(signs) = opts.table("signs") {
            let sign = |key: &str| signs.string(key).filter(|s| wp_ui::text::display_width(s) <= 2);
            set(&mut self.signs.add, sign("add"));
            set(&mut self.signs.change, sign("change"));
            set(&mut self.signs.delete, sign("delete"));
            set(&mut self.signs.topdelete, sign("topdelete"));
            set(&mut self.signs.changedelete, sign("changedelete"));
            set(&mut self.signs.untracked, sign("untracked"));
        }
        set(&mut self.staged_signs, opts.bool("staged_signs"));
        set(&mut self.untracked, opts.bool("untracked"));
        set(&mut self.priority, opts.int("priority").and_then(|n| n.try_into().ok()));
        set(&mut self.update_ms, opts.int("update_ms").and_then(|n| n.try_into().ok()));
        set(&mut self.max_lines, opts.int("max_lines").and_then(|n| n.try_into().ok()));
        set(&mut self.line_blame, opts.bool("line_blame"));
        set(&mut self.line_blame_delay_ms, opts.int("line_blame_delay_ms").and_then(|n| n.try_into().ok()));
        set(&mut self.line_blame_format, opts.string("line_blame_format"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_applied_over_the_config() {
        let lua = mlua::Lua::new();
        let mut config = Config::default();
        let opts = "{ signs = { add = '+', change = 'long', delete = 1 }, priority = -1, untracked = true }";
        config.apply(&lua.load(opts).eval().unwrap());
        let mut expected = Config { untracked: true, ..Default::default() };
        expected.signs.add = "+".into();
        assert_eq!(config, expected);
    }
}
