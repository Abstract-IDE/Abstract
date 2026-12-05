//! Seek's configuration: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("seek").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("seek").setup({
//!   layout = { width = 0.8, height = 0.8, preview_ratio = 0.5, min_width_for_preview = 100, preview = true },
//!   modes = { "files", "grep", "buffers", "lines" },  -- enabled, in this order
//!   default_mode = "files",
//!   prefixes = { grep = ">", buffers = "#", lines = "/" },  -- "" disables a prefix
//!   page_size = 200,                                   -- results loaded at a time (more load as you scroll)
//!   files = { hidden = false, follow = false, gitignore = true, exclude = { "*.lock" },
//!             cache = true },                          -- show the last walk's files at once
//!   ranking = { frecency = true, learn = true },       -- rank files you use, and picked before for the query
//!   history = true,                                    -- remember queries (<C-Up>/<C-Down> cycle them)
//!   grep = { regex = false, hidden = false, follow = false, gitignore = true, exclude = {},
//!            max_results = 10000, max_filesize = 1048576, debounce_ms = 80 },
//!   preview = { max_lines = 100000, line_numbers = false, media = false, debounce_ms = 40,
//!               media_delay_ms = 3000, media_thumbnail_above = 33554432 },
//!   start_insert = true,
//!   backspace_to_default = true,                       -- <BS> on an empty prompt: back to default_mode
//!   on_reopen = "toggle",                              -- opening it again while open: "toggle" (close) | "keep"
//!   keys = { open = "<CR>", next = { "<Tab>", "<Down>", "<C-j>" }, ... },  -- insert + normal mode
//!   normal_keys = { next = "j", prev = "k", first = "gg", last = "G", close = { "<Esc>", "q" } },
//! })
//! ```

use mlua::{Table, Value};
use wl_utils::opts::{Opts, set};
use wp_ui::widget::Backdrop;

use crate::entry::Mode;

/// Something a key can do in the seek window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Next,
    Prev,
    First,
    Last,
    Open,
    Split,
    VSplit,
    Tab,
    Quickfix,
    Close,
    PreviewDown,
    PreviewUp,
    TogglePreview,
    /// Include hidden (dot) files in files and grep, or leave them out again.
    ToggleHidden,
    Maximize,
    /// Put the previous (older) remembered query in the prompt.
    HistoryPrev,
    /// Put the next (newer) remembered query in the prompt.
    HistoryNext,
    Mode(Mode),
}

impl Action {
    /// The name used in the `keys` table.
    pub fn name(self) -> &'static str {
        match self {
            Action::Next => "next",
            Action::Prev => "prev",
            Action::First => "first",
            Action::Last => "last",
            Action::Open => "open",
            Action::Split => "split",
            Action::VSplit => "vsplit",
            Action::Tab => "tab",
            Action::Quickfix => "quickfix",
            Action::Close => "close",
            Action::PreviewDown => "preview_down",
            Action::PreviewUp => "preview_up",
            Action::TogglePreview => "toggle_preview",
            Action::ToggleHidden => "toggle_hidden",
            Action::Maximize => "maximize",
            Action::HistoryPrev => "history_prev",
            Action::HistoryNext => "history_next",
            Action::Mode(m) => m.name(),
        }
    }

    const ALL: [Action; 27] = [
        Action::Next,
        Action::Prev,
        Action::First,
        Action::Last,
        Action::Open,
        Action::Split,
        Action::VSplit,
        Action::Tab,
        Action::Quickfix,
        Action::Close,
        Action::PreviewDown,
        Action::PreviewUp,
        Action::TogglePreview,
        Action::ToggleHidden,
        Action::Maximize,
        Action::HistoryPrev,
        Action::HistoryNext,
        Action::Mode(Mode::Files),
        Action::Mode(Mode::Grep),
        Action::Mode(Mode::Buffers),
        Action::Mode(Mode::Lines),
        Action::Mode(Mode::Recent),
        Action::Mode(Mode::Commands),
        Action::Mode(Mode::Keymaps),
        Action::Mode(Mode::Help),
        Action::Mode(Mode::Projects),
        Action::Mode(Mode::References),
    ];

    /// Keys bound in both insert and normal mode.
    fn default_keys(self) -> &'static [&'static str] {
        match self {
            Action::Next => &["<Tab>", "<Down>", "<C-j>", "<C-n>"],
            Action::Prev => &["<S-Tab>", "<Up>", "<C-k>"],
            Action::First | Action::Last => &[],
            Action::Open => &["<CR>"],
            Action::Split => &["<C-s>"],
            Action::VSplit => &["<C-v>"],
            Action::Tab => &["<C-t>"],
            Action::Quickfix => &["<C-q>"],
            Action::Close => &["<C-c>"],
            Action::PreviewDown => &["<C-d>"],
            Action::PreviewUp => &["<C-u>"],
            Action::TogglePreview => &["<C-p>"],
            Action::ToggleHidden => &["<C-h>"],
            Action::Maximize => &["<C-z>"],
            Action::HistoryPrev => &["<C-Up>"],
            Action::HistoryNext => &["<C-Down>"],
            Action::Mode(Mode::Files) => &["<C-f>"],
            Action::Mode(Mode::Grep) => &["<C-g>"],
            Action::Mode(Mode::Buffers) => &["<C-b>"],
            Action::Mode(Mode::Lines) => &["<C-l>"],
            Action::Mode(_) => &[],
        }
    }

    /// Extra keys bound in normal mode only (where they don't type text).
    fn default_normal_keys(self) -> &'static [&'static str] {
        match self {
            Action::Next => &["j"],
            Action::Prev => &["k"],
            Action::First => &["gg"],
            Action::Last => &["G"],
            // `<Esc>` in insert mode goes to normal mode; in normal mode it closes.
            Action::Close => &["<Esc>", "q"],
            _ => &[],
        }
    }
}

fn key_table(keys: fn(Action) -> &'static [&'static str]) -> Vec<(Action, Vec<String>)> {
    Action::ALL.iter().map(|a| (*a, keys(*a).iter().map(|k| k.to_string()).collect())).collect()
}

/// What opening seek again does while it is open (same mode, no query).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reopen {
    /// Close it.
    Toggle,
    /// Leave it open (the cursor goes back to its prompt).
    Keep,
}

/// How to walk the project.
#[derive(Clone, Debug)]
pub struct Walk {
    /// Include hidden (dot) files and directories.
    pub hidden: bool,
    /// Follow symbolic links.
    pub follow: bool,
    /// Honour `.gitignore`, `.ignore` and the global git excludes.
    pub gitignore: bool,
    /// Extra glob patterns to leave out (gitignore syntax, e.g. `"*.lock"`, `"target/"`).
    pub exclude: Vec<String>,
}

impl Default for Walk {
    fn default() -> Self {
        Self { hidden: false, follow: false, gitignore: true, exclude: Vec::new() }
    }
}

#[derive(Clone, Debug)]
pub struct Grep {
    pub walk: Walk,
    /// Treat the query as a regular expression (default: a literal string).
    pub regex: bool,
    /// Stop after this many matches.
    pub max_results: usize,
    /// Skip files bigger than this (bytes).
    pub max_filesize: u64,
    /// Wait this long after the last keystroke before searching.
    pub debounce_ms: u64,
}

impl Default for Grep {
    fn default() -> Self {
        Self { walk: Walk::default(), regex: false, max_results: 10_000, max_filesize: 1 << 20, debounce_ms: 80 }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub width: f64,
    pub height: f64,
    /// Width share of the preview column.
    pub preview_ratio: f64,
    /// Below this many editor columns the preview is hidden.
    pub min_width_for_preview: u32,
    /// Show the preview initially.
    pub preview: bool,
    /// How the editor behind seek is faded.
    pub backdrop: Backdrop,
    /// A scroll keeps going to the list or preview it started on until it
    /// pauses this long (touchpad momentum); 0: each step scrolls what is
    /// under the pointer.
    pub scroll_latch_ms: u64,
    /// Enabled modes, in display order.
    pub modes: Vec<Mode>,
    pub default_mode: Mode,
    /// Typing one of these as the first character of the query switches mode.
    pub prefixes: Vec<(Mode, char)>,
    /// Results are loaded into the list this many at a time; the next page
    /// loads as the selection nears the end of what is loaded.
    pub page_size: usize,
    pub files: Walk,
    /// Show the file list cached by the last walk at once (the fresh walk
    /// replaces it when done).
    pub cache_files: bool,
    /// Rank files by how often and recently they were used (any way, not
    /// only through seek).
    pub frecency: bool,
    /// Rank files higher for queries they were opened for before.
    pub learn: bool,
    /// Remember queries that led somewhere, to cycle back to.
    pub history: bool,
    pub grep: Grep,
    /// The most lines a preview loads (it loads a screenful at a time).
    pub preview_max_lines: usize,
    /// While the selection moves faster than this (a held key), the preview
    /// waits for it to settle.
    pub preview_debounce_ms: u64,
    /// Media of 8 MiB or more waits this long on the selection before
    /// decoding (smaller media: 50 ms).
    pub preview_media_delay_ms: u64,
    /// Images bigger than this show a thumbnail instead of being decoded.
    pub preview_media_thumbnail_above: u64,
    /// Line numbers in the preview.
    pub preview_line_numbers: bool,
    /// Preview images, video frames and PDFs (needs a kitty-graphics
    /// terminal: kitty, Ghostty; not inside tmux).
    pub preview_media: bool,
    /// Start in insert mode (otherwise normal mode).
    pub start_insert: bool,
    /// Opening seek again while it is open.
    pub on_reopen: Reopen,
    /// Backspace on an empty prompt returns to the default mode.
    pub backspace_to_default: bool,
    /// Keys bound in insert and normal mode: every lhs for each action.
    pub keys: Vec<(Action, Vec<String>)>,
    /// Keys bound in normal mode only.
    pub normal_keys: Vec<(Action, Vec<String>)>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            width: 0.8,
            height: 0.8,
            preview_ratio: 0.5,
            min_width_for_preview: 100,
            preview: true,
            backdrop: Backdrop::default(),
            scroll_latch_ms: 200,
            modes: Mode::ALL.to_vec(),
            default_mode: Mode::Files,
            prefixes: vec![(Mode::Grep, '>'), (Mode::Buffers, '#'), (Mode::Lines, '/'), (Mode::Commands, ':')],
            page_size: 200,
            files: Walk::default(),
            cache_files: true,
            frecency: true,
            learn: true,
            history: true,
            grep: Grep::default(),
            preview_max_lines: 100_000,
            preview_debounce_ms: 40,
            preview_media_delay_ms: 3000,
            preview_media_thumbnail_above: 32 << 20,
            preview_line_numbers: false,
            preview_media: false,
            start_insert: true,
            on_reopen: Reopen::Toggle,
            backspace_to_default: true,
            keys: key_table(Action::default_keys),
            normal_keys: key_table(Action::default_normal_keys),
        }
    }
}

impl Config {
    /// Apply `require("seek").setup({ .. })`'s table over this.
    pub fn apply(&mut self, t: &Table) {
        if let Some(l) = t.table("layout") {
            set(&mut self.width, l.float("width"));
            set(&mut self.height, l.float("height"));
            set(&mut self.preview_ratio, l.float("preview_ratio"));
            if let Some(n) = l.int("min_width_for_preview") {
                self.min_width_for_preview = n.max(0) as u32;
            }
            set(&mut self.preview, l.bool("preview"));
            if let Some(ms) = l.int("scroll_latch_ms") {
                self.scroll_latch_ms = ms.max(0) as u64;
            }
            if let Some(blend) = l.int("backdrop") {
                self.backdrop = Backdrop { blend: blend.clamp(0, 100) as u8 };
            }
        }
        self.width = self.width.clamp(0.1, 1.0);
        self.height = self.height.clamp(0.1, 1.0);
        self.preview_ratio = self.preview_ratio.clamp(0.1, 0.9);

        if let Some(list) = t.words("modes") {
            let modes: Vec<Mode> = list.iter().filter_map(|s| Mode::parse(s)).collect();
            if !modes.is_empty() {
                self.modes = modes;
            }
        }
        if let Some(m) = t.string("default_mode").and_then(|s| Mode::parse(&s)) {
            self.default_mode = m;
        }
        if !self.modes.contains(&self.default_mode) {
            self.default_mode = self.modes[0];
        }
        if let Some(p) = t.table("prefixes") {
            for mode in Mode::ALL {
                if let Some(s) = p.string(mode.name()) {
                    self.prefixes.retain(|(m, _)| *m != mode);
                    if let Some(ch) = s.chars().next() {
                        self.prefixes.push((mode, ch));
                    }
                }
            }
        }
        // `max_results` is the old name.
        if let Some(n) = t.int("page_size").or_else(|| t.int("max_results")) {
            self.page_size = n.clamp(10, 100_000) as usize;
        }
        if let Some(f) = t.table("files") {
            apply_walk(&f, &mut self.files);
            set(&mut self.cache_files, f.bool("cache"));
        }
        if let Some(r) = t.table("ranking") {
            set(&mut self.frecency, r.bool("frecency"));
            set(&mut self.learn, r.bool("learn"));
        }
        set(&mut self.history, t.bool("history"));
        if let Some(g) = t.table("grep") {
            apply_walk(&g, &mut self.grep.walk);
            set(&mut self.grep.regex, g.bool("regex"));
            if let Some(n) = g.int("max_results") {
                self.grep.max_results = n.clamp(1, 1_000_000) as usize;
            }
            if let Some(n) = g.int("max_filesize") {
                self.grep.max_filesize = n.max(0) as u64;
            }
            if let Some(n) = g.int("debounce_ms") {
                self.grep.debounce_ms = n.clamp(0, 5000) as u64;
            }
        }
        if let Some(p) = t.table("preview") {
            if let Some(n) = p.int("debounce_ms") {
                self.preview_debounce_ms = n.clamp(0, 2000) as u64;
            }
            if let Some(n) = p.int("media_delay_ms") {
                self.preview_media_delay_ms = n.clamp(0, 10_000) as u64;
            }
            if let Some(n) = p.int("media_thumbnail_above") {
                self.preview_media_thumbnail_above = n.max(0) as u64;
            }
            if let Some(n) = p.int("max_lines") {
                self.preview_max_lines = n.max(1) as usize;
            }
            set(&mut self.preview_line_numbers, p.bool("line_numbers"));
            set(&mut self.preview_media, p.bool("media"));
        }
        set(&mut self.start_insert, t.bool("start_insert"));
        set(&mut self.backspace_to_default, t.bool("backspace_to_default"));
        match t.string("on_reopen").as_deref() {
            Some("toggle") => self.on_reopen = Reopen::Toggle,
            Some("keep") => self.on_reopen = Reopen::Keep,
            _ => {},
        }
        if let Some(k) = t.table("keys") {
            apply_keys(&k, &mut self.keys);
        }
        if let Some(k) = t.table("normal_keys") {
            apply_keys(&k, &mut self.normal_keys);
        }
    }

    /// The mode a query prefix selects.
    pub fn prefix_mode(&self, ch: char) -> Option<Mode> {
        self.prefixes.iter().find(|(m, c)| *c == ch && self.modes.contains(m)).map(|(m, _)| *m)
    }
}

fn apply_keys(t: &Table, keys: &mut [(Action, Vec<String>)]) {
    for (action, lhs) in keys {
        match t.get::<Value>(action.name()) {
            // An empty key can't be mapped: `""` unbinds, like `false`.
            Ok(Value::String(s)) => *lhs = Some(s.to_string_lossy()).into_iter().filter(|k| !k.is_empty()).collect(),
            Ok(Value::Table(list)) => {
                *lhs = list.sequence_values::<String>().filter_map(|v| v.ok()).filter(|k| !k.is_empty()).collect();
            },
            // `false` unbinds the action.
            Ok(Value::Boolean(false)) => lhs.clear(),
            _ => {},
        }
    }
}

fn apply_walk(t: &Table, w: &mut Walk) {
    set(&mut w.hidden, t.bool("hidden"));
    set(&mut w.follow, t.bool("follow"));
    set(&mut w.gitignore, t.bool("gitignore"));
    if let Some(list) = t.words("exclude") {
        w.exclude = list;
    }
}
