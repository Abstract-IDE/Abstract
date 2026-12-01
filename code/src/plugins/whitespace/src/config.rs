use mlua::{Table, Value};
use wp_ui::{Result, lua};

// -----------------------------------------------------------------------------
// Configuration
// -----------------------------------------------------------------------------

/// The `vim.g` variable holding the user's options table.
const OPTS_VAR: &str = "abstract_whitespace_opts";

/// What each kind of whitespace is drawn as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyphs {
    /// A space between words.
    pub space: String,
    pub tab: String,
    pub nbsp: String,
    /// A space before the line's text.
    pub lead: String,
    /// A space after the line's text.
    pub trail: String,
    pub eol_unix: String,
    pub eol_dos: String,
    pub eol_mac: String,
}

impl Default for Glyphs {
    fn default() -> Self {
        Self {
            space: "·".into(),
            tab: "↦".into(),
            nbsp: "\u{a0}".into(),
            lead: "‹".into(),
            trail: "›".into(),
            eol_unix: "↲".into(),
            eol_dos: "↙".into(),
            eol_mac: "←".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Modes (as `mode()` reports them) in which whitespace is shown. In the
    /// visual modes only the selection is; in any other, every line.
    pub modes: Vec<String>,
    pub glyphs: Glyphs,
    pub ignore_filetypes: Vec<String>,
    pub ignore_buftypes: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            modes: vec!["v".into(), "V".into(), "\x16".into()],
            glyphs: Glyphs::default(),
            ignore_filetypes: vec!["help".into(), "markdown".into()],
            ignore_buftypes: vec!["terminal".into(), "prompt".into()],
        }
    }
}

impl Config {
    /// Save the user's options table to `vim.g.abstract_whitespace_opts`.
    pub fn store(opts: Value) -> Result<()> {
        let g: Table = lua::vim()?.get("g")?;
        g.set(OPTS_VAR, opts)?;
        Ok(())
    }

    /// Load from `vim.g.abstract_whitespace_opts`. Missing or mistyped fields
    /// keep their defaults.
    pub fn load() -> Result<Self> {
        let mut config = Self::default();
        let g: Table = lua::vim()?.get("g")?;
        let Value::Table(opts) = g.get::<Value>(OPTS_VAR)? else {
            return Ok(config);
        };

        if let Some(v) = words(&opts, "modes") {
            config.modes = v;
        }
        if let Some(v) = words(&opts, "ignore_filetypes") {
            config.ignore_filetypes = v;
        }
        if let Some(v) = words(&opts, "ignore_buftypes") {
            config.ignore_buftypes = v;
        }
        if let Ok(Value::Table(t)) = opts.get::<Value>("glyphs") {
            let g = &mut config.glyphs;
            for (key, slot) in [
                ("space", &mut g.space),
                ("tab", &mut g.tab),
                ("nbsp", &mut g.nbsp),
                ("lead", &mut g.lead),
                ("trail", &mut g.trail),
                ("eol_unix", &mut g.eol_unix),
                ("eol_dos", &mut g.eol_dos),
                ("eol_mac", &mut g.eol_mac),
            ] {
                if let Ok(Some(v)) = t.get::<Option<String>>(key) {
                    *slot = v;
                }
            }
        }
        Ok(config)
    }
}

/// A list of words: `{ "a", "b" }`, or a set: `{ a = true, b = false }`.
fn words(opts: &Table, key: &str) -> Option<Vec<String>> {
    let Ok(Value::Table(t)) = opts.get::<Value>(key) else { return None };
    let mut out = Vec::new();
    for (k, v) in t.pairs::<Value, Value>().flatten() {
        match (k, v) {
            (Value::Integer(_), Value::String(s)) => out.push(s.to_string_lossy()),
            (Value::String(s), Value::Boolean(true)) => out.push(s.to_string_lossy()),
            _ => {},
        }
    }
    Some(out)
}
