use mlua::Table;
use wl_utils::opts::{Opts, set};

// -----------------------------------------------------------------------------
// Configuration
// -----------------------------------------------------------------------------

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
    /// Apply `require("whitespace").setup({ .. })`'s table over this.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.modes, opts.words("modes"));
        set(&mut self.ignore_filetypes, opts.words("ignore_filetypes"));
        set(&mut self.ignore_buftypes, opts.words("ignore_buftypes"));
        if let Some(t) = opts.table("glyphs") {
            let g = &mut self.glyphs;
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
                set(slot, t.string(key));
            }
        }
    }
}
