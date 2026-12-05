//! Options.

/// The guides at each indentation level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndentGuides {
    pub enabled: bool,
    /// The guide (one cell).
    pub char: String,
    /// Extmark priority: under the scope's.
    pub priority: u32,
    /// Only the guides inside the current scope.
    pub only_scope: bool,
    /// Only in the current window.
    pub only_current: bool,
}

impl Default for IndentGuides {
    fn default() -> Self {
        Self { enabled: true, char: "│".into(), priority: 1, only_scope: false, only_current: false }
    }
}

/// The current scope's guide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeGuide {
    pub enabled: bool,
    pub char: String,
    pub priority: u32,
    /// Underline the scope's first line (from the guide to the line's end).
    pub underline: bool,
    /// Only in the current window.
    pub only_current: bool,
}

impl Default for ScopeGuide {
    fn default() -> Self {
        Self { enabled: true, char: "│".into(), priority: 200, underline: true, only_current: false }
    }
}

/// Where a new scope's guide grows from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnimateStyle {
    /// Out from the cursor, both ways.
    #[default]
    Out,
    /// Up from the cursor.
    Up,
    /// Down from the cursor.
    Down,
    /// Up or down: towards the scope's end farther from the cursor.
    UpDown,
}

/// Drawing a new scope's guide a few lines at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Animation {
    pub enabled: bool,
    pub style: AnimateStyle,
    /// Milliseconds per line...
    pub step_ms: u64,
    /// ...but never longer than this in all.
    pub total_ms: u64,
}

impl Default for Animation {
    fn default() -> Self {
        Self { enabled: true, style: AnimateStyle::Out, step_ms: 20, total_ms: 300 }
    }
}

/// Indent guides and the current scope. Drawn with `AbstractIndent` and
/// `AbstractIndentScope`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuidesConfig {
    pub indent: IndentGuides,
    pub scope: ScopeGuide,
    pub animate: Animation,
    /// Find the scope with treesitter when the buffer has a parser (with
    /// indentation otherwise).
    pub treesitter: bool,
    /// Wait this long after the cursor stops before finding the scope (ms).
    pub debounce_ms: u64,
}

impl Default for GuidesConfig {
    fn default() -> Self {
        Self {
            indent: IndentGuides::default(),
            scope: ScopeGuide::default(),
            animate: Animation::default(),
            treesitter: true,
            debounce_ms: 30,
        }
    }
}
