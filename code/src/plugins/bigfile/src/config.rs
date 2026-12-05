//! Options.

/// When a file is big, and whether to say so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Files bigger than this (bytes) are big.
    pub size: u64,
    /// Files whose lines are longer than this on average (bytes) are big.
    pub line_length: u64,
    /// Show a notification when a big file is opened.
    pub notify: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { size: 5 * 1024 * 1024, line_length: 1000, notify: true }
    }
}
