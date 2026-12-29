//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("schemas").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("schemas").setup({
//!   select = {},      -- only these, by name; empty: all
//!   ignore = {},      -- not these
//!   extra = {         -- more; with a name of the catalog's, over that one
//!     { name = "mine", url = "file:///home/me/mine.json", fileMatch = { "mine.json" } },
//!   },
//!   update_days = 7,  -- a newer catalog after so many days; 0: never
//!   url = "https://www.schemastore.org/api/json/catalog.json",
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

use crate::catalog::Schema;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The names of the only schemas wanted; empty: all.
    pub select: Vec<String>,
    /// The names of those not wanted.
    pub ignore: Vec<String>,
    /// More schemas. One named like one of the catalog's goes over it: its
    /// URL and its files, each unless empty.
    pub extra: Vec<Schema>,
    /// A newer catalog is downloaded when the last is this old, once a
    /// language server asks for it. 0: never.
    pub update_days: u32,
    /// Where from.
    pub url: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            select: Vec::new(),
            ignore: Vec::new(),
            extra: Vec::new(),
            update_days: 7,
            url: "https://www.schemastore.org/api/json/catalog.json".into(),
        }
    }
}

impl Config {
    /// Apply a Lua options table over this config.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.select, opts.words("select"));
        set(&mut self.ignore, opts.words("ignore"));
        set(&mut self.extra, opts.table("extra").map(|t| t.sequence_values().flatten().filter_map(schema).collect()));
        set(&mut self.update_days, opts.int("update_days").and_then(|n| u32::try_from(n).ok()));
        set(&mut self.url, opts.string("url"));
    }
}

fn schema(entry: Table) -> Option<Schema> {
    let files = entry.string("fileMatch").map(|file| vec![file]).or_else(|| entry.words("fileMatch"));
    Some(Schema {
        name: entry.string("name")?,
        url: entry.string("url").unwrap_or_default(),
        file_match: files.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_applied_over_the_config() {
        let lua = mlua::Lua::new();
        let mut config = Config::default();
        let opts = r#"{
            ignore = { "a" }, update_days = 0, url = 5,
            extra = { { name = "m", url = "u", fileMatch = "m.json" }, { url = "no name" }, { name = "n" } },
        }"#;
        config.apply(&lua.load(opts).eval().unwrap());
        let extra = vec![
            Schema { name: "m".into(), url: "u".into(), file_match: vec!["m.json".into()] },
            Schema { name: "n".into(), ..Default::default() },
        ];
        assert_eq!(config, Config { ignore: vec!["a".into()], extra, update_days: 0, ..Default::default() });
    }
}
