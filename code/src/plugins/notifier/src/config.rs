//! Options.

use crate::level::Level;

/// The icon shown in each level's title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icons {
    pub error: String,
    pub warn: String,
    pub info: String,
    pub debug: String,
    pub trace: String,
}

impl Default for Icons {
    fn default() -> Self {
        Self {
            error: "\u{f057} ".into(),
            warn: "\u{f071} ".into(),
            info: "\u{f05a} ".into(),
            debug: "\u{f188} ".into(),
            trace: "\u{eda6} ".into(),
        }
    }
}

impl Icons {
    pub fn get(&self, level: Level) -> &str {
        match level {
            Level::Error => &self.error,
            Level::Warn => &self.warn,
            Level::Info => &self.info,
            Level::Debug => &self.debug,
            Level::Trace => &self.trace,
        }
    }
}

/// How notifications look and how long they stay.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// How long a toast stays (ms), unless the notification says otherwise.
    pub timeout_ms: u64,
    /// The least width of a toast's text (cells).
    pub min_width: u16,
    /// The most a toast takes of the editor's width (0–1).
    pub max_width: f64,
    /// The most a toast takes of the editor's height (0–1); longer messages
    /// are cut, the bottom border saying how many lines are left out.
    pub max_height: f64,
    /// Cells of space left and right of the text.
    pub padding: u16,
    /// Notifications below this level are only kept in the history.
    pub level: Level,
    pub icons: Icons,
    /// Keep toasts past their timeout while the command line is in use.
    pub keep_in_cmdline: bool,
    /// The time shown in the history (`strftime`).
    pub date_format: String,
    /// The bottom border when lines are left out (`{}`: how many); `None`
    /// for nothing.
    pub more_format: Option<String>,
    /// Highlight messages as markdown (`code`, **bold**); the markup itself
    /// stays visible (nothing of a message is hidden).
    pub markdown: bool,
    /// Notifications kept in the history at most (the oldest go first).
    pub history_size: usize,
    /// Show what the language servers are busy with (indexing, checking).
    pub lsp_progress: bool,
    /// What they do in less time than this (ms) isn't shown.
    pub lsp_progress_delay_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            timeout_ms: 3000,
            min_width: 40,
            max_width: 0.4,
            max_height: 0.6,
            padding: 1,
            level: Level::Trace,
            icons: Icons::default(),
            keep_in_cmdline: true,
            date_format: "%R".into(),
            more_format: Some(" ↓ {} lines ".into()),
            markdown: true,
            history_size: 1000,
            lsp_progress: true,
            lsp_progress_delay_ms: 300,
        }
    }
}
