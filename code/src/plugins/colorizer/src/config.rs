//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("colorizer").setup({ .. })` applies a table over the current
//! one: every field is optional; anything missing or mistyped keeps its
//! value.
//!
//! ```lua
//! require("colorizer").setup({
//!   style = "background",             -- or "foreground"
//!   hex = true,                       -- #RGB #RGBA #RRGGBB #RRGGBBAA
//!   argb = true,                      -- 0xAARRGGBB
//!   functions = true,                 -- rgb() hsl() hwb() oklch()
//!   name_filetypes = { "css" },       -- where names are colours: red
//!   ignore_filetypes = {},
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

use crate::parse::Formats;

/// How a colour is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    /// Behind its text, which is black or white, whichever reads better.
    #[default]
    Background,
    /// Its text in it.
    Foreground,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub style: Style,
    /// `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`.
    pub hex: bool,
    /// `0xAARRGGBB`.
    pub argb: bool,
    /// `rgb()`, `hsl()`, `hwb()`, `oklch()`.
    pub functions: bool,
    /// Filetypes where names are colours (`red`): elsewhere they are words.
    pub name_filetypes: Vec<String>,
    /// Filetypes left alone.
    pub ignore_filetypes: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            style: Style::Background,
            hex: true,
            argb: true,
            functions: true,
            name_filetypes: ["css", "less", "sass", "scss"].map(String::from).into(),
            ignore_filetypes: Vec::new(),
        }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(
            &mut self.style,
            opts.string("style").and_then(|s| match s.as_str() {
                "background" => Some(Style::Background),
                "foreground" => Some(Style::Foreground),
                _ => None,
            }),
        );
        set(&mut self.hex, opts.bool("hex"));
        set(&mut self.argb, opts.bool("argb"));
        set(&mut self.functions, opts.bool("functions"));
        set(&mut self.name_filetypes, opts.words("name_filetypes"));
        set(&mut self.ignore_filetypes, opts.words("ignore_filetypes"));
    }

    /// What to look for in `filetype`.
    pub fn formats(&self, filetype: &str) -> Formats {
        Formats {
            hex: self.hex,
            // `#123` is an issue there.
            numbers: !matches!(filetype, "markdown" | "gitcommit" | "text"),
            argb: self.argb,
            functions: self.functions,
            names: self.name_filetypes.iter().any(|f| f == filetype),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_over_the_config() {
        let lua = mlua::Lua::new();
        let t: Table = lua
            .load(
                r#"{ style = "foreground", hex = false, argb = 1, name_filetypes = { "x" }, ignore_filetypes = "y" }"#,
            )
            .eval()
            .unwrap();
        let mut c = Config::default();
        c.apply(&t);
        let want =
            Config { style: Style::Foreground, hex: false, name_filetypes: vec!["x".into()], ..Config::default() };
        assert_eq!(c, want);
        assert!(c.formats("x").names && !c.formats("css").names);
    }
}
