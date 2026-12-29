//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("hover").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("hover").setup({
//!   sources = { "lsp", "man", "dictionary" },  -- in this order
//!   max_width = 80,    -- the popup fits the text, up to these
//!   max_height = 20,
//!   scroll = 2,        -- lines <C-d> and <C-u> scroll
//!   man_filetypes = { "c", "sh", "bash", "zsh", "fish", "tcl", "make" },
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

/// Who may know the word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// The language servers.
    Lsp,
    /// The word's man page.
    Man,
    /// What the word means in English (dictionaryapi.dev, over the network).
    Dictionary,
}

impl Source {
    pub fn title(self) -> &'static str {
        match self {
            Source::Lsp => "LSP",
            Source::Man => "Man",
            Source::Dictionary => "Dictionary",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [Source::Lsp, Source::Man, Source::Dictionary]
            .into_iter()
            .find(|s| s.title().eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Asked in this order.
    pub sources: Vec<Source>,
    /// The popup fits the text, up to these.
    pub max_width: u32,
    pub max_height: u32,
    /// Lines `<C-d>` and `<C-u>` scroll the popup.
    pub scroll: u32,
    /// Where words may be commands or functions with a man page.
    pub man_filetypes: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sources: vec![Source::Lsp, Source::Man, Source::Dictionary],
            max_width: 80,
            max_height: 20,
            scroll: 2,
            man_filetypes: ["c", "sh", "bash", "zsh", "fish", "tcl", "make"].map(String::from).into(),
        }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        let size = |key: &str| opts.int(key).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
        if let Ok(Some(names)) = opts.get::<Option<Vec<String>>>("sources") {
            self.sources = names.iter().filter_map(|n| Source::parse(n)).collect();
        }
        set(&mut self.max_width, size("max_width"));
        set(&mut self.max_height, size("max_height"));
        set(&mut self.scroll, size("scroll"));
        set(&mut self.man_filetypes, opts.get("man_filetypes").ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_applied_over_the_config() {
        let lua = mlua::Lua::new();
        let mut config = Config::default();
        config.apply(&lua.load("{ sources = { 'man', 'LSP', 'oracle' }, scroll = 5, max_width = 0 }").eval().unwrap());
        assert_eq!(config, Config { sources: vec![Source::Man, Source::Lsp], scroll: 5, ..Default::default() });
        config.apply(&lua.load("{ sources = 'lsp', man_filetypes = { 'perl' } }").eval().unwrap());
        assert_eq!(config.sources, [Source::Man, Source::Lsp]);
        assert_eq!(config.man_filetypes, ["perl"]);
    }
}
