//! Severity, as `vim.log.levels` has it.

/// A notification's severity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Trace,
    Debug,
    #[default]
    Info,
    Warn,
    Error,
}

impl Level {
    pub const ALL: [Level; 5] = [Level::Trace, Level::Debug, Level::Info, Level::Warn, Level::Error];

    /// From `vim.log.levels` (a number) — unknown numbers are info.
    pub fn from_number(n: i64) -> Level {
        match n {
            0 => Level::Trace,
            1 => Level::Debug,
            3 => Level::Warn,
            4 => Level::Error,
            _ => Level::Info,
        }
    }

    /// From a name (`"warn"`, `"ERROR"`, ...) — unknown names are info.
    pub fn from_name(s: &str) -> Level {
        match s.to_ascii_lowercase().as_str() {
            "trace" => Level::Trace,
            "debug" => Level::Debug,
            "warn" | "warning" => Level::Warn,
            "error" => Level::Error,
            _ => Level::Info,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Trace => "trace",
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    /// The highlight group of the toast's border and title.
    pub fn hl(self) -> &'static str {
        match self {
            Level::Trace => "AbstractNotifierTrace",
            Level::Debug => "AbstractNotifierDebug",
            Level::Info => "AbstractNotifierInfo",
            Level::Warn => "AbstractNotifierWarn",
            Level::Error => "AbstractNotifierError",
        }
    }

    /// What the highlight group links to by default.
    pub fn default_link(self) -> &'static str {
        match self {
            Level::Trace => "Comment",
            Level::Debug => "Debug",
            Level::Info => "DiagnosticInfo",
            Level::Warn => "DiagnosticWarn",
            Level::Error => "DiagnosticError",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_names() {
        assert_eq!(Level::from_number(4), Level::Error);
        assert_eq!(Level::from_number(9), Level::Info);
        assert_eq!(Level::from_name("WARN"), Level::Warn);
        assert_eq!(Level::from_name("nope"), Level::Info);
        assert!(Level::Error > Level::Warn && Level::Debug > Level::Trace);
    }
}
