//! Options: [`Config`], given to [`crate::setup`]; from Lua,
//! `require("explorer").setup({ .. })` applies a table over the current one
//! (see the README for every field).

use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mlua::{Table, Value};
use wl_utils::opts::{Opts, set};

/// What the tree shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// The files under the root.
    Filesystem,
    /// The open buffers, by directory.
    Buffers,
    /// The files git reports as changed, by directory.
    GitStatus,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::Filesystem, Source::Buffers, Source::GitStatus];

    pub fn name(self) -> &'static str {
        match self {
            Source::Filesystem => "filesystem",
            Source::Buffers => "buffers",
            Source::GitStatus => "git_status",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Source::ALL.into_iter().find(|src| src.name() == s)
    }
}

/// Which side of the editor the sidebar is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Something the explorer can do, bound to keys in its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// A file: open it; a directory: expand or collapse it.
    Open,
    OpenSplit,
    OpenVSplit,
    OpenTab,
    /// A directory: expand it (or go to its first child); a file: open it.
    Expand,
    /// Collapse the directory (or the one the cursor is in).
    Collapse,
    ToggleNode,
    CloseAllNodes,
    ExpandAllNodes,
    TogglePreview,
    Add,
    AddDirectory,
    /// The directory as text: its names are the lines of a buffer.
    Edit,
    Delete,
    Rename,
    Copy,
    Move,
    CopyToClipboard,
    CutToClipboard,
    Paste,
    YankPath,
    ToggleHidden,
    Filter,
    ClearFilter,
    Refresh,
    NavigateUp,
    SetRoot,
    /// The root back to the project of the file you are in (else of the
    /// root), the tree opened to that file.
    ProjectRoot,
    ShowInfo,
    PrevGitChange,
    NextGitChange,
    PrevSource,
    NextSource,
    /// Review what changed: a tab with the git source and each file's diff
    /// against HEAD.
    Review,
    Help,
    Close,
}

impl Action {
    pub const ALL: [Action; 36] = [
        Action::Open,
        Action::OpenSplit,
        Action::OpenVSplit,
        Action::OpenTab,
        Action::Expand,
        Action::Collapse,
        Action::ToggleNode,
        Action::CloseAllNodes,
        Action::ExpandAllNodes,
        Action::TogglePreview,
        Action::Add,
        Action::AddDirectory,
        Action::Edit,
        Action::Delete,
        Action::Rename,
        Action::Copy,
        Action::Move,
        Action::CopyToClipboard,
        Action::CutToClipboard,
        Action::Paste,
        Action::YankPath,
        Action::ToggleHidden,
        Action::Filter,
        Action::ClearFilter,
        Action::Refresh,
        Action::NavigateUp,
        Action::SetRoot,
        Action::ProjectRoot,
        Action::ShowInfo,
        Action::PrevGitChange,
        Action::NextGitChange,
        Action::PrevSource,
        Action::NextSource,
        Action::Review,
        Action::Help,
        Action::Close,
    ];

    /// The name used in the `keys` table.
    pub fn name(self) -> &'static str {
        match self {
            Action::Open => "open",
            Action::OpenSplit => "open_split",
            Action::OpenVSplit => "open_vsplit",
            Action::OpenTab => "open_tab",
            Action::Expand => "expand",
            Action::Collapse => "collapse",
            Action::ToggleNode => "toggle_node",
            Action::CloseAllNodes => "close_all_nodes",
            Action::ExpandAllNodes => "expand_all_nodes",
            Action::TogglePreview => "toggle_preview",
            Action::Add => "add",
            Action::AddDirectory => "add_directory",
            Action::Edit => "edit",
            Action::Delete => "delete",
            Action::Rename => "rename",
            Action::Copy => "copy",
            Action::Move => "move",
            Action::CopyToClipboard => "copy_to_clipboard",
            Action::CutToClipboard => "cut_to_clipboard",
            Action::Paste => "paste_from_clipboard",
            Action::YankPath => "yank_path",
            Action::ToggleHidden => "toggle_hidden",
            Action::Filter => "filter",
            Action::ClearFilter => "clear_filter",
            Action::Refresh => "refresh",
            Action::NavigateUp => "navigate_up",
            Action::SetRoot => "set_root",
            Action::ProjectRoot => "project_root",
            Action::ShowInfo => "show_info",
            Action::PrevGitChange => "prev_git_change",
            Action::NextGitChange => "next_git_change",
            Action::PrevSource => "prev_source",
            Action::NextSource => "next_source",
            Action::Help => "help",
            Action::Review => "review",
            Action::Close => "close",
        }
    }

    /// What it does, for the help window.
    pub fn describe(self) -> &'static str {
        match self {
            Action::Open => "open file / toggle directory",
            Action::OpenSplit => "open in a split",
            Action::OpenVSplit => "open in a vertical split",
            Action::OpenTab => "open in a tab",
            Action::Expand => "expand directory / open file",
            Action::Collapse => "collapse (or go to parent)",
            Action::ToggleNode => "expand / collapse directory",
            Action::CloseAllNodes => "collapse everything",
            Action::ExpandAllNodes => "expand everything below",
            Action::TogglePreview => "preview the file",
            Action::Add => "add a file (end with / for a directory)",
            Action::AddDirectory => "add a directory",
            Action::Edit => "edit the directory as text (rename, move, delete many)",
            Action::Delete => "delete",
            Action::Rename => "rename",
            Action::Copy => "copy to…",
            Action::Move => "move to…",
            Action::CopyToClipboard => "copy to the explorer's clipboard",
            Action::CutToClipboard => "cut to the explorer's clipboard",
            Action::Paste => "paste the clipboard here",
            Action::YankPath => "yank name / relative / absolute path",
            Action::ToggleHidden => "show / hide hidden files",
            Action::Filter => "filter (fuzzy)",
            Action::ClearFilter => "clear the filter",
            Action::Refresh => "refresh",
            Action::NavigateUp => "root: parent directory",
            Action::SetRoot => "root: this directory",
            Action::ProjectRoot => "root: the project (of the file you are in)",
            Action::ShowInfo => "file info",
            Action::PrevGitChange => "previous git change",
            Action::NextGitChange => "next git change",
            Action::PrevSource => "previous source",
            Action::NextSource => "next source",
            Action::Help => "this help",
            Action::Review => "review the changes (diff against HEAD)",
            Action::Close => "close the explorer (the review, in its tab)",
        }
    }

    fn default_keys(self) -> &'static [&'static str] {
        match self {
            Action::Open => &["<CR>", "o", "<2-LeftMouse>"],
            Action::OpenSplit => &["S"],
            Action::OpenVSplit => &["s"],
            Action::OpenTab => &["t"],
            Action::Expand => &[],
            Action::Collapse => &[],
            Action::ToggleNode => &["<Space>"],
            Action::CloseAllNodes => &["z"],
            Action::ExpandAllNodes => &["Z"],
            Action::TogglePreview => &["P"],
            Action::Add => &["a"],
            Action::AddDirectory => &["A"],
            Action::Edit => &["e"],
            Action::Delete => &["d"],
            Action::Rename => &["r"],
            Action::Copy => &["c"],
            Action::Move => &["m"],
            Action::CopyToClipboard => &["y"],
            Action::CutToClipboard => &["x"],
            Action::Paste => &["p"],
            Action::YankPath => &["Y"],
            Action::ToggleHidden => &["H"],
            Action::Filter => &["/"],
            Action::ClearFilter => &["<C-x>"],
            Action::Refresh => &["R"],
            Action::NavigateUp => &["<BS>"],
            Action::SetRoot => &["."],
            Action::ProjectRoot => &["gp"],
            Action::ShowInfo => &["i"],
            Action::PrevGitChange => &["[g"],
            Action::NextGitChange => &["]g"],
            Action::PrevSource => &["<"],
            Action::NextSource => &[">"],
            Action::Help => &["?"],
            Action::Review => &["gd"],
            Action::Close => &["q"],
        }
    }
}

/// How nesting is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Indent {
    /// Cells per level.
    pub size: usize,
    /// Cells before everything (the root and the first level too).
    pub padding: usize,
    /// Draw guide lines (`marker`) down the levels.
    pub markers: bool,
    pub marker: String,
    /// The guide on a level's last item.
    pub last_marker: String,
}

impl Default for Indent {
    fn default() -> Self {
        Self { size: 2, padding: 1, markers: true, marker: "│".into(), last_marker: "└".into() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icons {
    pub folder_closed: String,
    pub folder_open: String,
    pub folder_empty: String,
    /// A file without an icon from the icon plugin.
    pub default_file: String,
    /// Each file type's own icon for files.
    pub file_icons: bool,
}

impl Default for Icons {
    fn default() -> Self {
        Self {
            folder_closed: "\u{e5ff}".into(),
            folder_open: "\u{e5fe}".into(),
            folder_empty: "\u{f070c}".into(),
            default_file: "*".into(),
            file_icons: true,
        }
    }
}

/// Git status symbols: the kind of change, then whether it is staged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitSymbols {
    pub added: String,
    pub modified: String,
    pub deleted: String,
    pub renamed: String,
    pub untracked: String,
    pub ignored: String,
    pub unstaged: String,
    pub staged: String,
    pub conflict: String,
}

impl Default for GitSymbols {
    fn default() -> Self {
        Self {
            added: "✚".into(),
            modified: String::new(),
            deleted: "✖".into(),
            renamed: "\u{f0055}".into(),
            untracked: "\u{f128}".into(),
            ignored: "\u{f474}".into(),
            unstaged: "\u{f0131}".into(),
            staged: "\u{f046}".into(),
            conflict: "\u{e727}".into(),
        }
    }
}

/// How one of the explorer's highlight groups looks: the text colour of the
/// first group in `from` that has one, else `fg`; bold and
/// italic added. Never a background: the tree keeps the window's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub from: Vec<String>,
    /// `0xRRGGBB`.
    pub fg: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

impl Style {
    fn from(groups: &[&str], fg: Option<u32>) -> Self {
        Self { from: groups.iter().map(|g| g.to_string()).collect(), fg, ..Default::default() }
    }

    fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    /// Apply `{ from = { .. }, fg = "#rrggbb", bold = true, italic = true }`.
    fn apply(&mut self, t: &Table) {
        set(&mut self.from, t.words("from"));
        if let Some(fg) = t.string("fg") {
            self.fg = u32::from_str_radix(fg.trim_start_matches('#'), 16).ok();
        }
        set(&mut self.bold, t.bool("bold"));
        set(&mut self.italic, t.bool("italic"));
        set(&mut self.underline, t.bool("underline"));
    }
}

/// Every highlight group's look. The defaults take the git colours from the
/// git signs' groups (`GitSigns*`, `GitGutter*`, `Added`/`Changed`/
/// `Removed`), the folders' from `Directory`, the diagnostics' from
/// `Diagnostic*`; else a fixed colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Highlights {
    pub root: Style,
    pub directory: Style,
    pub directory_icon: Style,
    pub file: Style,
    pub file_icon: Style,
    pub symlink: Style,
    pub hidden: Style,
    pub indent: Style,
    pub modified: Style,
    pub matched: Style,
    pub filter_border: Style,
    pub source: Style,
    pub source_active: Style,
    pub git_added: Style,
    pub git_modified: Style,
    pub git_deleted: Style,
    pub git_renamed: Style,
    pub git_untracked: Style,
    pub git_ignored: Style,
    pub git_conflict: Style,
    pub git_staged: Style,
    pub git_unstaged: Style,
    pub diagnostic_error: Style,
    pub diagnostic_warn: Style,
    pub diagnostic_info: Style,
    pub diagnostic_hint: Style,
}

impl Default for Highlights {
    fn default() -> Self {
        let added = || Style::from(&["GitGutterAdd", "GitSignsAdd", "Added"], Some(0x5faf5f));
        let changed = || Style::from(&["GitGutterChange", "GitSignsChange", "Changed"], Some(0xd7af5f));
        let dotfile = || Style::from(&[], Some(0x626262));
        let conflict = || Style::from(&[], Some(0xff8700)).bold().italic();
        Self {
            root: Style::from(&[], None).bold().italic(),
            directory: Style::from(&["Directory"], None),
            directory_icon: Style::from(&["Directory"], Some(0x73cef4)),
            file: Style::from(&[], None),
            file_icon: Style::from(&["Directory"], Some(0x73cef4)),
            symlink: Style::from(&[], None),
            hidden: dotfile(),
            indent: Style::from(&[], Some(0x505050)),
            modified: Style::from(&[], Some(0xd7d787)),
            // Seek's match colour, so a filter looks the same in both.
            matched: Style::from(&["AbNuiMatch", "Special"], None).bold(),
            filter_border: Style::from(&["FloatBorder"], Some(0x444444)),
            source: Style::from(&[], Some(0x777777)),
            // The current source stands out: the folders' colour, bold.
            source_active: Style::from(&["Directory"], None).bold(),
            git_added: added(),
            git_modified: changed(),
            git_deleted: Style::from(&["GitGutterDelete", "GitSignsDelete", "Removed"], Some(0xff5900)),
            git_renamed: changed(),
            git_untracked: Style::from(&[], Some(0xff8700)).italic(),
            git_ignored: dotfile(),
            git_conflict: conflict(),
            git_staged: added(),
            git_unstaged: conflict(),
            diagnostic_error: Style::from(&["DiagnosticSignError", "DiagnosticError"], None),
            diagnostic_warn: Style::from(&["DiagnosticSignWarn", "DiagnosticWarn"], None),
            diagnostic_info: Style::from(&["DiagnosticSignInfo", "DiagnosticInfo"], None),
            diagnostic_hint: Style::from(&["DiagnosticSignHint", "DiagnosticHint"], None),
        }
    }
}

impl Highlights {
    /// Each field's name (as in the `highlights` table) and style.
    pub fn named(&self) -> [(&'static str, &Style); 26] {
        [
            ("root", &self.root),
            ("directory", &self.directory),
            ("directory_icon", &self.directory_icon),
            ("file", &self.file),
            ("file_icon", &self.file_icon),
            ("symlink", &self.symlink),
            ("hidden", &self.hidden),
            ("indent", &self.indent),
            ("modified", &self.modified),
            ("matched", &self.matched),
            ("filter_border", &self.filter_border),
            ("source", &self.source),
            ("source_active", &self.source_active),
            ("git_added", &self.git_added),
            ("git_modified", &self.git_modified),
            ("git_deleted", &self.git_deleted),
            ("git_renamed", &self.git_renamed),
            ("git_untracked", &self.git_untracked),
            ("git_ignored", &self.git_ignored),
            ("git_conflict", &self.git_conflict),
            ("git_staged", &self.git_staged),
            ("git_unstaged", &self.git_unstaged),
            ("diagnostic_error", &self.diagnostic_error),
            ("diagnostic_warn", &self.diagnostic_warn),
            ("diagnostic_info", &self.diagnostic_info),
            ("diagnostic_hint", &self.diagnostic_hint),
        ]
    }

    fn apply(&mut self, t: &Table) {
        for (key, style) in [
            ("root", &mut self.root),
            ("directory", &mut self.directory),
            ("directory_icon", &mut self.directory_icon),
            ("file", &mut self.file),
            ("file_icon", &mut self.file_icon),
            ("symlink", &mut self.symlink),
            ("hidden", &mut self.hidden),
            ("indent", &mut self.indent),
            ("modified", &mut self.modified),
            ("matched", &mut self.matched),
            ("filter_border", &mut self.filter_border),
            ("source", &mut self.source),
            ("source_active", &mut self.source_active),
            ("git_added", &mut self.git_added),
            ("git_modified", &mut self.git_modified),
            ("git_deleted", &mut self.git_deleted),
            ("git_renamed", &mut self.git_renamed),
            ("git_untracked", &mut self.git_untracked),
            ("git_ignored", &mut self.git_ignored),
            ("git_conflict", &mut self.git_conflict),
            ("git_staged", &mut self.git_staged),
            ("git_unstaged", &mut self.git_unstaged),
            ("diagnostic_error", &mut self.diagnostic_error),
            ("diagnostic_warn", &mut self.diagnostic_warn),
            ("diagnostic_info", &mut self.diagnostic_info),
            ("diagnostic_hint", &mut self.diagnostic_hint),
        ] {
            if let Some(st) = t.table(key) {
                style.apply(&st);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticSymbols {
    pub error: String,
    pub warn: String,
    pub info: String,
    pub hint: String,
}

impl Default for DiagnosticSymbols {
    fn default() -> Self {
        Self {
            error: "\u{f057} ".into(),
            warn: "\u{f071} ".into(),
            info: "\u{f05a} ".into(),
            hint: "\u{f0335} ".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceLabels {
    pub filesystem: String,
    pub buffers: String,
    pub git_status: String,
}

impl Default for SourceLabels {
    fn default() -> Self {
        Self {
            filesystem: "\u{f0253} Files".into(),
            buffers: "\u{f0219} Buffers".into(),
            git_status: "\u{f02a2} Git".into(),
        }
    }
}

impl SourceLabels {
    pub fn of(&self, source: Source) -> &str {
        match source {
            Source::Filesystem => &self.filesystem,
            Source::Buffers => &self.buffers,
            Source::GitStatus => &self.git_status,
        }
    }
}

/// Finds the project a path belongs to (its root), for the filter: given by
/// whoever sets the explorer up (Abstract: abstract-root).
#[derive(Clone)]
pub struct Project(ProjectFn);

/// A path to the root of the project it is in.
type ProjectFn = Rc<dyn Fn(&Path) -> Option<PathBuf>>;

impl Project {
    pub fn new(f: impl Fn(&Path) -> Option<PathBuf> + 'static) -> Self {
        Self(Rc::new(f))
    }

    pub fn root_of(&self, path: &Path) -> Option<PathBuf> {
        (self.0)(path)
    }
}

impl fmt::Debug for Project {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Project(..)")
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub side: Side,
    /// Width of the sidebar, in cells.
    pub width: u16,
    /// What the explorer shows first.
    pub default_source: Source,
    /// The sources `<` / `>` cycle through, in order.
    pub sources: Vec<Source>,
    /// A line at the top of the window naming the sources (the current one
    /// highlighted).
    pub source_selector: bool,
    /// How the source selector names each source.
    pub source_labels: SourceLabels,
    /// The root directory as the first row.
    pub show_root: bool,
    /// A filter bar as the window's first line: a click (or `<CR>` on it,
    /// or the `filter` key) starts filtering, typed in place.
    pub filter_bar: bool,
    /// What the bar shows while there is no filter.
    pub filter_placeholder: String,
    /// Columns left free on each side of the filter bar's box (0: it spans
    /// the window).
    pub filter_margin: usize,
    /// Find the current file in the tree (expanding its directories) as you
    /// move between files.
    pub follow_current_file: bool,
    /// When a file is revealed (followed, `:AbstractExplorer reveal`) or
    /// opened, scroll the tree sideways so the names in view end before
    /// their marks, as far as the file's own icon stays in view: deep in
    /// the tree, the names show instead of the indent.
    pub fit_names: bool,
    /// The root follows Neovim's working directory.
    pub follow_cwd: bool,
    /// Opening a directory (`nvim .`, `:edit dir/`) opens the explorer there
    /// instead of netrw (which is turned off).
    pub hijack_netrw: bool,
    /// Close the explorer when a file is opened from it.
    pub close_on_open: bool,
    /// Quit when the explorer is the last window left.
    pub close_if_last_window: bool,
    /// Show dot files, git-ignored files and `hide_by_name` from the start.
    pub show_hidden: bool,
    /// Hidden however `show_hidden` is set.
    pub never_show: Vec<String>,
    /// Hidden until `show_hidden` (besides dot files and git-ignored files).
    pub hide_by_name: Vec<String>,
    /// Directories before files.
    pub dirs_first: bool,
    /// The buffers source also lists buffers that aren't loaded.
    pub show_unloaded: bool,
    /// The buffers source as a tree of their directories (else a flat list of
    /// the files).
    pub buffers_tree: bool,
    /// Most matches the filter shows.
    pub filter_limit: usize,
    /// How far the tree scrolls past its content, as a share of the window
    /// (percent): past its last line, and past its longest row sideways.
    pub scroll_past: u8,
    /// A scroll keeps its window until the wheel pauses this long (ms): a
    /// touchpad's glide goes on scrolling the tree (or the file) it started
    /// on when the pointer moves to the other. 0: each wheel step scrolls
    /// what is under the pointer.
    pub scroll_latch_ms: u64,
    /// Blank columns after the marks (git, diagnostics, modified), at the
    /// window's right edge: room for icons drawn wider than their cell,
    /// which the edge would cut.
    pub marks_padding: usize,
    /// How the filter finds a project: it searches the root when the root is
    /// in a project, else the project of the file you are in (when below the
    /// root), else the root. `None`: always the root.
    pub project: Option<Project>,
    pub indent: Indent,
    pub icons: Icons,
    pub modified_symbol: String,
    pub git: bool,
    pub git_symbols: GitSymbols,
    /// Names drawn in their git status's colour (an empty symbol still
    /// shows the change this way).
    pub git_color_names: bool,
    /// The git source shows each file's lines added and removed since HEAD
    /// (`+9 -1`) before its status.
    pub git_stats: bool,
    /// How each highlight group looks.
    pub highlights: Highlights,
    pub diagnostics: bool,
    pub diagnostic_symbols: DiagnosticSymbols,
    /// Keys in the explorer's window (normal mode): every lhs for each action.
    pub keys: Vec<(Action, Vec<String>)>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            side: Side::Left,
            width: 30,
            default_source: Source::Filesystem,
            sources: Source::ALL.to_vec(),
            source_selector: true,
            source_labels: SourceLabels::default(),
            show_root: true,
            filter_bar: true,
            filter_placeholder: "\u{f002}  Filter…".into(),
            filter_margin: 0,
            follow_current_file: true,
            fit_names: true,
            follow_cwd: true,
            hijack_netrw: true,
            close_on_open: false,
            close_if_last_window: true,
            show_hidden: false,
            never_show: vec![".git".into(), ".DS_Store".into()],
            hide_by_name: Vec::new(),
            dirs_first: true,
            show_unloaded: true,
            buffers_tree: true,
            filter_limit: 300,
            scroll_past: 10,
            scroll_latch_ms: 200,
            marks_padding: 1,
            project: None,
            indent: Indent::default(),
            icons: Icons::default(),
            modified_symbol: "\u{f444}".into(),
            git: true,
            git_symbols: GitSymbols::default(),
            git_color_names: true,
            git_stats: true,
            highlights: Highlights::default(),
            diagnostics: true,
            diagnostic_symbols: DiagnosticSymbols::default(),
            keys: Action::ALL.iter().map(|a| (*a, a.default_keys().iter().map(|k| k.to_string()).collect())).collect(),
        }
    }
}

impl Config {
    /// Apply `require("explorer").setup({ .. })`'s table over this.
    pub fn apply(&mut self, t: &Table) {
        if let Some(side) = t.string("side") {
            match side.as_str() {
                "left" => self.side = Side::Left,
                "right" => self.side = Side::Right,
                _ => {},
            }
        }
        if let Some(w) = t.int("width") {
            self.width = w.clamp(10, 500) as u16;
        }
        set(&mut self.default_source, t.string("default_source").and_then(|s| Source::parse(&s)));
        if let Some(list) = t.words("sources") {
            let sources: Vec<Source> = list.iter().filter_map(|s| Source::parse(s)).collect();
            if !sources.is_empty() {
                self.sources = sources;
            }
        }
        for (key, slot) in [
            ("source_selector", &mut self.source_selector),
            ("show_root", &mut self.show_root),
            ("filter_bar", &mut self.filter_bar),
            ("follow_current_file", &mut self.follow_current_file),
            ("fit_names", &mut self.fit_names),
            ("follow_cwd", &mut self.follow_cwd),
            ("hijack_netrw", &mut self.hijack_netrw),
            ("close_on_open", &mut self.close_on_open),
            ("close_if_last_window", &mut self.close_if_last_window),
            ("show_hidden", &mut self.show_hidden),
            ("dirs_first", &mut self.dirs_first),
            ("show_unloaded", &mut self.show_unloaded),
            ("buffers_tree", &mut self.buffers_tree),
            ("git", &mut self.git),
            ("git_color_names", &mut self.git_color_names),
            ("git_stats", &mut self.git_stats),
            ("diagnostics", &mut self.diagnostics),
        ] {
            set(slot, t.bool(key));
        }
        if let Some(l) = t.table("source_labels") {
            let s = &mut self.source_labels;
            for (key, slot) in
                [("filesystem", &mut s.filesystem), ("buffers", &mut s.buffers), ("git_status", &mut s.git_status)]
            {
                set(slot, l.string(key));
            }
        }
        set(&mut self.filter_placeholder, t.string("filter_placeholder"));
        set(&mut self.never_show, t.words("never_show"));
        set(&mut self.hide_by_name, t.words("hide_by_name"));
        if let Some(n) = t.int("marks_padding") {
            self.marks_padding = n.clamp(0, 8) as usize;
        }
        if let Some(n) = t.int("scroll_latch_ms") {
            self.scroll_latch_ms = n.max(0) as u64;
        }
        if let Some(n) = t.int("scroll_past") {
            self.scroll_past = n.clamp(0, 100) as u8;
        }
        if let Some(n) = t.int("filter_margin") {
            self.filter_margin = n.clamp(0, 20) as usize;
        }
        if let Some(n) = t.int("filter_limit") {
            self.filter_limit = n.max(1) as usize;
        }
        set(&mut self.modified_symbol, t.string("modified_symbol"));
        if let Some(i) = t.table("indent") {
            if let Some(n) = i.int("size") {
                self.indent.size = n.clamp(0, 8) as usize;
            }
            if let Some(n) = i.int("padding") {
                self.indent.padding = n.clamp(0, 8) as usize;
            }
            set(&mut self.indent.markers, i.bool("markers"));
            set(&mut self.indent.marker, i.string("marker"));
            set(&mut self.indent.last_marker, i.string("last_marker"));
        }
        if let Some(i) = t.table("icons") {
            let icons = &mut self.icons;
            for (key, slot) in [
                ("folder_closed", &mut icons.folder_closed),
                ("folder_open", &mut icons.folder_open),
                ("folder_empty", &mut icons.folder_empty),
                ("default_file", &mut icons.default_file),
            ] {
                set(slot, i.string(key));
            }
            set(&mut icons.file_icons, i.bool("file_icons"));
        }
        if let Some(g) = t.table("git_symbols") {
            let s = &mut self.git_symbols;
            for (key, slot) in [
                ("added", &mut s.added),
                ("modified", &mut s.modified),
                ("deleted", &mut s.deleted),
                ("renamed", &mut s.renamed),
                ("untracked", &mut s.untracked),
                ("ignored", &mut s.ignored),
                ("unstaged", &mut s.unstaged),
                ("staged", &mut s.staged),
                ("conflict", &mut s.conflict),
            ] {
                set(slot, g.string(key));
            }
        }
        if let Some(h) = t.table("highlights") {
            self.highlights.apply(&h);
        }
        if let Some(d) = t.table("diagnostic_symbols") {
            let s = &mut self.diagnostic_symbols;
            for (key, slot) in
                [("error", &mut s.error), ("warn", &mut s.warn), ("info", &mut s.info), ("hint", &mut s.hint)]
            {
                set(slot, d.string(key));
            }
        }
        if let Some(k) = t.table("keys") {
            for (action, lhs) in &mut self.keys {
                match k.get::<Value>(action.name()) {
                    // An empty key can't be mapped: `""` unbinds, like `false`.
                    Ok(Value::String(s)) => {
                        *lhs = Some(s.to_string_lossy()).into_iter().filter(|k| !k.is_empty()).collect();
                    },
                    Ok(Value::Table(list)) => {
                        *lhs =
                            list.sequence_values::<String>().filter_map(|v| v.ok()).filter(|k| !k.is_empty()).collect();
                    },
                    Ok(Value::Boolean(false)) => lhs.clear(),
                    _ => {},
                }
            }
        }
    }

    /// The keys bound to `action`.
    pub fn keys_of(&self, action: Action) -> &[String] {
        self.keys.iter().find(|(a, _)| *a == action).map(|(_, k)| k.as_slice()).unwrap_or(&[])
    }
}
