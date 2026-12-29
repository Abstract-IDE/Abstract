//! The explorer: its state, its window (an ab-nui [`Popup`] in a split),
//! drawing the tree, keeping it current (git, diagnostics, modified
//! buffers, the current file) and the preview.
//!
//! State lives in a thread-local; nothing borrows it across a call that may
//! come back here (opening a file, closing a window, Lua).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};

use wl_nvim::{Buffer, Buftype, TabPage, Window, vimscript};
use wp_seek::fuzzy::{Pattern, Scratch};
use wp_ui::geometry::{Dim, Position, Size};
use wp_ui::nvim::{self, Border, KeymapOpts, SplitConfig, SplitDir, Timer, WindowOptions};
use wp_ui::text::Line;
use wp_ui::view::{CodeView, Level, NotifyOptions, Surface, notify};
use wp_ui::widget::popup::Host;
use wp_ui::widget::{Popup, PopupOptions};
use wp_ui::{Error, Result, lua};

use crate::config::{Action, Config, Side, Source};
use crate::fs::{self, Entry};
use crate::git::{self, Repo};
use crate::model::{self, Child, Row};
use crate::render::{self, Marks, Severity};

pub const FILETYPE: &str = "abstract_explorer";

/// The row shown on buffer line `line` (1-based), if any.
pub fn line_to_row(line: usize) -> Option<usize> {
    line.checked_sub(1)
}

/// The buffer line (1-based) row `i` is on.
pub fn row_to_line(i: usize) -> usize {
    i + 1
}

/// The filter bar's box: its top border, the query, its bottom border.
const FILTER_BOX_ROWS: usize = 3;

/// The separators around the header, blank but for the vertical border.
const HEADER_FILLCHARS: &str = "horiz: ,horizup:│,horizdown: ,vertleft:│,vertright:│,verthoriz:│,eob: ";

/// Rows the header's winbar (the sources) takes.
fn header_winbar() -> usize {
    with_state(|s| usize::from(s.config.source_selector)).unwrap_or(0)
}

/// The header window's filetype (the filter bar's box).
pub const HEADER_FILETYPE: &str = "abstract_explorer_header";

/// The global Lua function a click on a source's label calls (with the
/// source's position in `sources`).
pub const SOURCE_CLICK: &str = "AbstractExplorerSourceClick";

/// Show the source at `index` in the configured sources.
pub fn show_source_at(index: usize) -> Result<()> {
    let found = with_state(|s| {
        let src = s.config.sources.get(index).copied()?;
        s.source = src;
        Some(())
    })
    .flatten();
    match found {
        Some(()) => render(),
        None => Ok(()),
    }
}

/// A copy or cut waiting to be pasted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clip {
    Copy,
    Cut,
}

/// The fuzzy filter over the files below the root.
pub(crate) struct Filter {
    pub query: String,
    /// What it searches (see `filter_scope`), and every file below it
    /// (relative paths), walked once.
    files: Option<(PathBuf, Rc<Vec<PathBuf>>)>,
}

struct Preview {
    surface: Surface,
    view: CodeView,
    path: Option<PathBuf>,
}

pub(crate) struct State {
    pub config: Config,
    pub root: PathBuf,
    pub source: Source,
    /// Open directories (filesystem).
    pub expanded: HashSet<PathBuf>,
    /// Closed directories of the other sources (open by default).
    pub collapsed: HashMap<Source, HashSet<PathBuf>>,
    /// Sorted listings, until the next refresh.
    cache: HashMap<PathBuf, Vec<Entry>>,
    pub show_hidden: bool,
    pub filter: Option<Filter>,
    /// The rows as drawn: row `i` is line `i + 1`.
    pub rows: Vec<Row>,
    pub gits: Gits,
    /// Worst diagnostic per file, and per directory below the root.
    diagnostics: HashMap<PathBuf, Severity>,
    modified: HashSet<PathBuf>,
    pub clipboard: Vec<(PathBuf, Clip)>,
    /// The window files open in (the last one used that isn't ours).
    pub last_win: Option<Window>,
    popup: Option<Popup>,
    /// The tab it was opened in, until it is closed: there is one explorer,
    /// and it moves to the tab it is opened from.
    tab: Option<TabPage>,
    /// The window above the tree, with the filter bar (and the sources).
    header: Option<Popup>,
    /// The window under the tree, in the review: its keys.
    footer: Option<Popup>,
    /// Put the cursor on this path at the next draw.
    pending_select: Option<PathBuf>,
    /// The selected row's path: what `<CR>` opens. Keys and clicks in the
    /// tree move it; scrolling doesn't.
    pub selected: Option<PathBuf>,
    /// Where a scroll left the cursor: the cursor arriving there (the
    /// scroll's own move, or entering the tree after it) isn't a selection.
    parked: Option<(usize, usize)>,
    /// The last key typed was a click (`<LeftMouse>`): what tells a click
    /// from arriving by keys, where the mouse was is no help (it stays
    /// wherever it was last).
    clicking: bool,
    /// The widest row drawn (cells), for the sideways scroll limit.
    widest: usize,
    /// Per row drawn: where its icon starts, where its text ends, and the
    /// width of its marks (cells).
    extents: Vec<(usize, usize, usize)>,
    /// The scroll going on: when the wheel last moved, and the window it
    /// scrolls (see `scroll_latch_ms`).
    scrolling: Option<(std::time::Instant, Window)>,
    /// Over the row under the header: the box's bottom border.
    cover: Option<Popup>,
    preview: Option<Preview>,
    refresh_queued: bool,
}

/// Git status for the tree: per repository, as many as it holds.
#[derive(Default)]
pub(crate) struct Gits {
    /// By repository root.
    repos: HashMap<PathBuf, Repo>,
    /// The repository root each directory is in (`None`: none), as found.
    owner: HashMap<PathBuf, Option<PathBuf>>,
    jobs: HashMap<PathBuf, (Receiver<Option<Repo>>, Timer)>,
    /// Repositories to read (started after drawing).
    wanted: HashSet<PathBuf>,
}

impl Gits {
    /// The root of the repository `dir` is in.
    fn root_of(&mut self, dir: &Path) -> Option<PathBuf> {
        let mut seen = Vec::new();
        let mut at = Some(dir);
        let found = loop {
            let Some(d) = at else { break None };
            if let Some(hit) = self.owner.get(d) {
                break hit.clone();
            }
            seen.push(d.to_path_buf());
            if d.join(".git").exists() {
                break Some(d.to_path_buf());
            }
            at = d.parent();
        };
        for d in seen {
            self.owner.insert(d, found.clone());
        }
        found
    }

    /// The repository `dir` is in, once read (asked for when it isn't).
    fn repo_in(&mut self, dir: &Path) -> Option<&Repo> {
        let root = self.root_of(dir)?;
        if !self.repos.contains_key(&root) && !self.jobs.contains_key(&root) {
            self.wanted.insert(root.clone());
        }
        self.repos.get(&root)
    }

    /// `path`'s status (in its directory's repository).
    pub fn status(&mut self, path: &Path) -> Option<git::Status> {
        self.repo_in(path.parent()?)?.status(path)
    }

    /// The most important change below directory `dir` (in its own repository).
    pub fn below(&mut self, dir: &Path) -> Option<git::Change> {
        self.repo_in(dir)?.below(dir)
    }

    /// Lines added and removed in `path` since HEAD.
    pub fn stats(&mut self, path: &Path) -> Option<(u32, u32)> {
        self.repo_in(path.parent()?)?.stats(path)
    }

    pub fn is_ignored(&mut self, path: &Path) -> bool {
        path.parent().and_then(|d| self.repo_in(d)).is_some_and(|r| r.is_ignored(path))
    }

    /// The repository holding `root`, else every one read below it: their
    /// changed files, and the directory to show them from.
    fn changes(&mut self, root: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
        if let Some(repo) = self.repo_in(root) {
            return Some((repo.root.clone(), repo.changed().map(|(p, _)| p.clone()).collect()));
        }
        let below: Vec<&Repo> = self.repos.values().filter(|r| r.root.starts_with(root)).collect();
        (!below.is_empty())
            .then(|| (root.to_path_buf(), below.iter().flat_map(|r| r.changed().map(|(p, _)| p.clone())).collect()))
    }
}

impl Filter {
    pub fn new(query: &str) -> Self {
        Self { query: query.to_string(), files: None }
    }
}

impl State {
    pub fn set_pending_select(&mut self, path: PathBuf) {
        self.pending_select = Some(path);
    }

    /// Open every directory between the root and `path`.
    pub fn open_to(&mut self, path: &Path) {
        open_to(self, path);
    }

    /// The children of `dir` the tree shows.
    pub fn visible_children(&mut self, dir: &Path) -> Vec<Child> {
        children(self, dir)
    }
}

thread_local! {
    // `ManuallyDrop`: nothing to tear down at thread exit (after Lua is gone).
    static STATE: ManuallyDrop<RefCell<Option<State>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

pub(crate) fn init_state(config: Config) {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        match s.as_mut() {
            Some(state) => state.config = config,
            None => {
                *s = Some(State {
                    source: config.default_source,
                    show_hidden: config.show_hidden,
                    config,
                    root: cwd,
                    expanded: HashSet::new(),
                    collapsed: HashMap::new(),
                    cache: HashMap::new(),
                    filter: None,
                    rows: Vec::new(),
                    gits: Gits::default(),
                    diagnostics: HashMap::new(),
                    modified: HashSet::new(),
                    clipboard: Vec::new(),
                    last_win: None,
                    popup: None,
                    tab: None,
                    header: None,
                    footer: None,
                    pending_select: None,
                    selected: None,
                    parked: None,
                    clicking: false,
                    widest: 0,
                    extents: Vec::new(),
                    scrolling: None,
                    cover: None,
                    preview: None,
                    refresh_queued: false,
                })
            },
        }
    });
}

// ============================================================================
// The window
// ============================================================================

fn popup() -> Option<Popup> {
    with_state(|s| s.popup.clone()).flatten()
}

/// The explorer's window, while it is open.
pub fn window() -> Option<Window> {
    popup().filter(Popup::is_open).and_then(|p| p.window())
}

pub fn is_visible() -> bool {
    window().is_some()
}

/// Whether it is open in the current tab (not only in another one).
pub fn is_here() -> bool {
    window().and_then(|w| w.tabpage().ok()) == Some(TabPage::current())
}

/// The explorer's buffer (once it was opened).
pub fn buffer() -> Option<Buffer> {
    popup().map(|p| p.buffer())
}

/// Make the window's popup (once): its buffer, options and keys.
fn ensure_popup() -> Result<Popup> {
    if let Some(p) = popup() {
        return Ok(p);
    }
    let config = with_state(|s| s.config.clone()).ok_or_else(|| Error::invalid("setup() was not called"))?;
    let dir = match config.side {
        Side::Left => SplitDir::Left,
        Side::Right => SplitDir::Right,
    };
    let split = SplitConfig {
        dir,
        // At the edge of the editor, not beside the current window.
        win: Some(Window::from_id(-1)),
        size: Some(config.width as u32),
        enter: true,
        minimal: false,
    };
    let options = WindowOptions {
        number: Some(false),
        relativenumber: Some(false),
        // The selection is drawn by the explorer, not the cursor line.
        cursorline: Some(false),
        cursorcolumn: Some(false),
        wrap: Some(false),
        list: Some(false),
        spell: Some(false),
        foldenable: Some(false),
        signcolumn: Some("no"),
        foldcolumn: Some("0"),
        statuscolumn: Some(""),
        colorcolumn: Some(""),
        winfixwidth: Some(true),
        // The cursor goes where a scroll leaves the view, past short rows
        // too: Neovim keeps a view only with the cursor in it.
        virtualedit: Some("all"),
        ..Default::default()
    };
    let popup = Popup::new(PopupOptions { host: Host::Split(split), window: options, ..Default::default() })?;
    let buf = popup.buffer();
    buf.set_option("filetype", FILETYPE)?;
    buf.set_option("modifiable", false)?;
    for (action, keys) in &config.keys {
        for lhs in keys {
            let action = *action;
            let opts = KeymapOpts { desc: Some(action.describe()), ..Default::default() };
            nvim::buf_keymap(popup.buffer(), "n", lhs, opts, move || crate::actions::run(action))?;
        }
    }
    let group = nvim::augroup("AbstractExplorerBuffer")?;
    nvim::buf_autocmd(&["CursorMoved"], buf, Some(group), || {
        select_cursor_row();
        let _ = update_preview();
    })?;
    // `<amatch>` is the window that scrolled. The tree: kept within its
    // limits. The header (the wheel over it, or over the box's bottom row,
    // which is its status line's): put back, it shows all it has.
    nvim::autocmd(&["WinScrolled"], None, Some(group), |args| {
        if window().is_some_and(|w| w.id().to_string() == args.matched) {
            clamp_scroll();
        } else if let Some(hw) = header_window().filter(|w| w.id().to_string() == args.matched) {
            let _ =
                hw.call(|| vimscript::command("call winrestview({'topline': 1, 'leftcol': 0, 'lnum': 1, 'col': 0})"));
        }
    })?;
    nvim::buf_autocmd(&["WinLeave"], buf, Some(group), close_preview)?;
    watch_keys()?;
    with_state(|s| s.popup = Some(popup.clone()));
    Ok(popup)
}

/// Open the explorer (at `root`, else where it was), the cursor in it when
/// `focus`.
pub fn open(root: Option<PathBuf>, focus: bool) -> Result<()> {
    if let Some(root) = root {
        set_root(root);
    }
    let popup = ensure_popup()?;
    let came_from = Window::current();
    // Open in another tab: it moves here.
    if popup.is_open() && !is_here() {
        close();
    }
    if !popup.is_open() {
        popup.open()?;
        with_state(|s| s.tab = Some(TabPage::current()));
        // Its columns come from both sides of a diff, not the one beside it.
        crate::review::balance();
        // After opening: while it opened, the new window showed the current
        // buffer, and was taken for the window files go to.
        with_state(|s| s.last_win = None);
        remember_window(came_from);
        refresh();
        // Where you are, in the tree.
        if let Ok(buf) = came_from.buffer() {
            follow(buf);
        }
    }
    if let Some(tree) = popup.window() {
        // The review's tree is just the changes, its keys under it.
        if crate::review::is_here() {
            open_footer(tree)?;
        } else {
            open_header(tree)?;
        }
        render()?;
    }
    if focus {
        if let Some(w) = popup.window() {
            w.focus()?;
        }
    } else if came_from.is_valid() {
        came_from.focus()?;
    }
    Ok(())
}

pub fn close() {
    with_state(|s| s.tab = None);
    close_preview();
    if let Some(h) = with_state(|s| s.header.take()).flatten() {
        h.close();
    }
    if let Some(f) = with_state(|s| s.footer.take()).flatten() {
        f.close();
    }
    if let Some(c) = with_state(|s| s.cover.take()).flatten() {
        c.close();
    }
    if let Some(p) = popup() {
        p.hide();
    }
}

/// The header window above the tree `tree` (once open): the filter bar's box,
/// and the sources above it. It doesn't scroll with the tree; entering it (a
/// click) starts filtering.
fn open_header(tree: Window) -> Result<()> {
    let on = with_state(|s| s.config.filter_bar).unwrap_or(false);
    if !on || with_state(|s| s.header.as_ref().is_some_and(Popup::is_open)).unwrap_or(false) {
        return Ok(());
    }
    let options = WindowOptions {
        number: Some(false),
        relativenumber: Some(false),
        cursorline: Some(false),
        wrap: Some(false),
        list: Some(false),
        spell: Some(false),
        signcolumn: Some("no"),
        foldcolumn: Some("0"),
        statuscolumn: Some(""),
        colorcolumn: Some(""),
        winfixwidth: Some(true),
        winfixheight: Some(true),
        ..Default::default()
    };
    // The box's rows, and the sources' winbar over them (a window's height
    // counts its winbar).
    let height = (FILTER_BOX_ROWS - 1 + header_winbar()) as u32;
    let split = SplitConfig { dir: SplitDir::Above, win: Some(tree), size: Some(height), enter: false, minimal: false };
    let header = Popup::new(PopupOptions { host: Host::Split(split), window: options, ..Default::default() })?;
    let buf = header.buffer();
    buf.set_option("filetype", HEADER_FILETYPE)?;
    buf.set_option("modifiable", false)?;
    header.open()?;
    if let Some(hw) = header.window() {
        // The row under the header is a split's: its status line (with
        // `laststatus` below 3) or a separator (3). Neither should show: a
        // blank row in the editor's background, the vertical border kept
        // (the junction is drawn with the tree's characters, so it gets them
        // too).
        hw.set_local_option("statusline", "%#Normal#%=")?;
        hw.set_local_option("fillchars", HEADER_FILLCHARS)?;
        tree.set_local_option("fillchars", HEADER_FILLCHARS)?;
    }
    // A click on it starts filtering; arriving any other way (a window
    // closed, `<C-w>k`), the cursor goes on to the tree.
    nvim::buf_autocmd(&["WinEnter"], buf, None, || {
        let header = Window::current();
        let clicked = with_state(|s| s.clicking).unwrap_or(false) && mouse_window() == Some(header);
        let _ = nvim::schedule(move || {
            if let Some(w) = window() {
                let _ = w.focus();
            }
            if clicked {
                crate::actions::run(Action::Filter);
            }
        });
    })?;
    // The tree no longer carries the sources: the header does.
    tree.set_local_option("winbar", "")?;
    with_state(|s| s.header = Some(header));
    Ok(())
}

/// The window under the tree `tree` (in the review): one line with the keys
/// that matter there. It stays one line tall, at the bottom, whatever
/// resizes the windows; entering it puts the cursor in the tree.
fn open_footer(tree: Window) -> Result<()> {
    if with_state(|s| s.footer.as_ref().is_some_and(Popup::is_open)).unwrap_or(false) {
        return Ok(());
    }
    let options = WindowOptions {
        number: Some(false),
        relativenumber: Some(false),
        cursorline: Some(false),
        wrap: Some(false),
        list: Some(false),
        spell: Some(false),
        signcolumn: Some("no"),
        foldcolumn: Some("0"),
        statuscolumn: Some(""),
        colorcolumn: Some(""),
        winfixwidth: Some(true),
        winfixheight: Some(true),
        ..Default::default()
    };
    let split = SplitConfig { dir: SplitDir::Below, win: Some(tree), size: Some(1), enter: false, minimal: false };
    let footer = Popup::new(PopupOptions { host: Host::Split(split), window: options, ..Default::default() })?;
    let buf = footer.buffer();
    buf.set_option("filetype", FOOTER_FILETYPE)?;
    buf.set_option("modifiable", false)?;
    footer.open()?;
    let line = with_state(|s| footer_line(&s.config)).unwrap_or_else(Line::empty);
    footer.set_content(&[line])?;
    // No status line or separator between the tree and its keys: a blank
    // row in the editor's background, the vertical border kept.
    tree.set_local_option("statusline", "%#Normal#%=")?;
    tree.set_local_option("fillchars", HEADER_FILLCHARS)?;
    if let Some(fw) = footer.window() {
        fw.set_local_option("fillchars", HEADER_FILLCHARS)?;
        fw.set_local_option("winbar", "")?;
    }
    nvim::buf_autocmd(&["WinEnter"], buf, None, || {
        let _ = nvim::schedule(|| {
            if let Some(w) = window() {
                let _ = w.focus();
            }
        });
    })?;
    tree.set_local_option("winbar", "")?;
    with_state(|s| s.footer = Some(footer));
    Ok(())
}

/// The footer's line: the first key of each action that matters in the
/// review, and what it does there.
fn footer_line(config: &Config) -> Line {
    use wp_ui::text::Span;
    let mut line = Line::empty();
    for (action, what) in [(Action::Help, "help"), (Action::Open, "diff"), (Action::Close, "close")] {
        let Some(key) = config.keys_of(action).first().map(|k| k.to_string()) else { continue };
        line.spans.push(Span::hl(format!(" {key}"), crate::hl::ROOT));
        line.spans.push(Span::hl(format!(" {what} "), crate::hl::HIDDEN));
    }
    line
}

/// The footer window's filetype.
pub const FOOTER_FILETYPE: &str = "abstract_explorer_footer";

/// The header window, while open.
pub fn header_window() -> Option<Window> {
    with_state(|s| s.header.clone()).flatten().filter(Popup::is_open).and_then(|h| h.window())
}

/// After a window closed: when the explorer's tab went with it (`:tabclose`,
/// a diff view's tab quit), it opens again in the tab you are in; when only
/// its window did (`:q` in it), it is closed.
pub fn after_window_closed() {
    let Some(tab) = with_state(|s| s.tab).flatten() else { return };
    if window().is_some() {
        return;
    }
    // The header and the cover go too.
    close();
    if !tab.is_valid() {
        report(open(None, false));
    }
}

/// Whether `buf` is one of the explorer's (the tree's or the header's).
pub fn is_ours(buf: Buffer) -> bool {
    with_state(|s| {
        s.popup.as_ref().is_some_and(|p| p.buffer() == buf)
            || s.header.as_ref().is_some_and(|h| h.buffer() == buf)
            || s.footer.as_ref().is_some_and(|f| f.buffer() == buf)
    })
    .unwrap_or(false)
}

/// Close it here; open it (moved from another tab) anywhere else.
pub fn toggle() -> Result<()> {
    if is_here() {
        close();
        Ok(())
    } else {
        open(None, true)
    }
}

/// Show `path` in the tree (its directories opened), the explorer opened
/// and the cursor on it.
pub fn reveal(path: &Path) -> Result<()> {
    let outside = with_state(|s| !path.starts_with(&s.root)).unwrap_or(false);
    if outside && let Some(dir) = path.parent() {
        set_root(dir.to_path_buf());
    }
    with_state(|s| {
        s.source = Source::Filesystem;
        open_to(s, path);
        s.pending_select = Some(path.to_path_buf());
    });
    open(None, true)?;
    render()
}

/// Open every directory between the root and `path`.
fn open_to(s: &mut State, path: &Path) {
    let mut dir = path.parent();
    while let Some(d) = dir {
        if !d.starts_with(&s.root) || d == s.root {
            break;
        }
        s.expanded.insert(d.to_path_buf());
        if let Some(c) = s.collapsed.get_mut(&s.source) {
            c.remove(d);
        }
        dir = d.parent();
    }
}

/// A new root: the filter goes, the listings are read again.
pub fn set_root(root: PathBuf) {
    let root = root.canonicalize().unwrap_or(root);
    with_state(|s| {
        if s.root != root {
            s.root = root;
            s.filter = None;
            s.cache.clear();
        }
    });
}

/// The window files are opened in: the one the user was in last.
pub fn remember_window(win: Window) {
    // (Our window counts while it opens too, before the popup knows it.)
    let ours = win.is_float() || win.buffer().ok().is_some_and(is_ours);
    if !ours && win.is_valid() {
        with_state(|s| s.last_win = Some(win));
    }
}

// ============================================================================
// Drawing
// ============================================================================

/// The children of `dir` to show: sorted, hidden ones only when shown.
fn children(s: &mut State, dir: &Path) -> Vec<Child> {
    let dirs_first = s.config.dirs_first;
    let entries = s
        .cache
        .entry(dir.to_path_buf())
        .or_insert_with(|| {
            let mut v = fs::list(dir);
            fs::sort(&mut v, dirs_first);
            v
        })
        .clone();
    entries
        .into_iter()
        .filter(|e| !s.config.never_show.contains(&e.name))
        .filter_map(|e| {
            let hidden =
                e.name.starts_with('.') || s.config.hide_by_name.contains(&e.name) || s.gits.is_ignored(&e.path);
            (s.show_hidden || !hidden).then_some((e, hidden))
        })
        .collect()
}

/// The rows of the current source.
fn rows(s: &mut State) -> Vec<Row> {
    let (root, show_root, dirs_first) = (s.root.clone(), s.config.show_root, s.config.dirs_first);
    let collapsed = s.collapsed.get(&s.source).cloned().unwrap_or_default();
    match s.source {
        Source::Filesystem => match filter_matches(s) {
            Some(paths) => model::from_paths(&root, show_root, &paths, &HashSet::new(), dirs_first),
            None => {
                let expanded = s.expanded.clone();
                model::filesystem(&root, show_root, &expanded, &mut |d| children(s, d))
            },
        },
        Source::Buffers => {
            let show_unloaded = s.config.show_unloaded;
            let paths: Vec<PathBuf> = Buffer::list()
                .into_iter()
                .filter(|b| b.option::<bool>("buflisted").unwrap_or(false))
                .filter(|b| b.buftype().is_ok_and(|t| t == Buftype::Normal))
                .filter(|b| show_unloaded || b.is_loaded())
                .filter_map(|b| b.name().ok().filter(|n| !n.is_empty()).map(PathBuf::from))
                .collect();
            if s.config.buffers_tree {
                model::from_paths(&root, show_root, &paths, &collapsed, dirs_first)
            } else {
                model::flat(&root, &paths)
            }
        },
        // The changes of the repository the root is in (from its root), or of
        // those below the root.
        Source::GitStatus => match s.gits.changes(&root) {
            Some((base, paths)) => model::from_paths(&base, show_root, &paths, &collapsed, dirs_first),
            None => Vec::new(),
        },
    }
}

/// The filter's matches (best first, at most `filter_limit`), while one is on.
fn filter_matches(s: &mut State) -> Option<Vec<PathBuf>> {
    let query = s.filter.as_ref()?.query.clone();
    if query.trim().is_empty() {
        return None;
    }
    let (scope, files) = match s.filter.as_ref().and_then(|f| f.files.clone()) {
        Some(f) => f,
        None => {
            let scope = filter_scope(s);
            let f = Rc::new(walk(&scope, s.show_hidden, &s.config.never_show));
            if let Some(filter) = s.filter.as_mut() {
                filter.files = Some((scope.clone(), f.clone()));
            }
            (scope, f)
        },
    };
    let pattern = Pattern::parse(&query);
    let mut scratch = Scratch::default();
    let mut scored: Vec<(i64, &PathBuf)> = files
        .iter()
        .filter_map(|p| pattern.score(&p.to_string_lossy(), &mut scratch).map(|sc| (sc, p)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.truncate(s.config.filter_limit);
    Some(scored.into_iter().map(|(_, p)| scope.join(p)).collect())
}

/// What the filter searches: the root when it is in a project; else the
/// project of the file you are in, when it is below the root; else the root.
fn filter_scope(s: &State) -> PathBuf {
    let Some(project) = &s.config.project else { return s.root.clone() };
    if project.root_of(&s.root).is_some() {
        return s.root.clone();
    }
    let file = s.last_win.and_then(|w| w.buffer().ok()).and_then(|b| b.name().ok()).filter(|n| !n.is_empty());
    file.map(PathBuf::from)
        .filter(|f| f.starts_with(&s.root))
        .and_then(|f| project.root_of(&f))
        .filter(|p| p.starts_with(&s.root))
        .unwrap_or_else(|| s.root.clone())
}

/// Every file below `root` (relative), as the filter searches them.
fn walk(root: &Path, hidden: bool, never: &[String]) -> Vec<PathBuf> {
    let never: Vec<String> = never.to_vec();
    ignore::WalkBuilder::new(root)
        .hidden(!hidden)
        .git_ignore(!hidden)
        .filter_entry(move |e| !never.iter().any(|n| e.file_name() == n.as_str()))
        .build()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|e| e.path().strip_prefix(root).ok().map(Path::to_path_buf))
        .take(200_000)
        .collect()
}

/// Draw the tree as it is now.
pub fn render() -> Result<()> {
    let Some(popup) = popup().filter(Popup::is_open) else { return Ok(()) };
    let Some(win) = popup.window() else { return Ok(()) };
    let width = win.width().unwrap_or(30) as u16;
    let drawn = with_state(|s| {
        let rows = rows(s);
        let filter = s.filter.as_ref().map(|f| f.query.clone()).filter(|q| !q.trim().is_empty());
        let pattern = filter.as_deref().map(Pattern::parse);
        let marks: Vec<Marks> = rows.iter().map(|row| marks(s, row, pattern.as_ref())).collect();
        let (lines, rights): (Vec<Line>, Vec<Line>) = rows
            .iter()
            .zip(&marks)
            .map(|(row, m)| render::line(row, m, &s.config, width, &|name| wp_ui::icons::file(name)))
            .unzip();
        let empty = rows.is_empty().then(|| match s.source {
            Source::Filesystem if filter.is_some() => "  no matches",
            Source::Filesystem => "  (empty)",
            Source::Buffers => "  no buffers",
            Source::GitStatus if s.gits.root_of(&s.root).is_none() => "  no git repository here",
            Source::GitStatus => "  no changes",
        });
        s.extents = rows
            .iter()
            .zip(lines.iter().zip(&rights))
            .map(|(row, (l, r))| (render::icon_column(row, &s.config), l.width() as usize, r.width() as usize))
            .collect();
        let select = s.pending_select.take().and_then(|p| rows.iter().position(|r| r.path == p));
        if let Some(i) = select {
            s.selected = Some(rows[i].path.clone());
        }
        let bar = s.config.filter_bar.then(|| filter_bar(s, filter.as_deref(), width));
        let winbar = s.config.source_selector.then(|| winbar(s, filter.as_deref()));
        s.rows = rows;
        let wanted: Vec<PathBuf> = s.gits.wanted.drain().collect();
        (lines, rights, empty, select, winbar, wanted, bar)
    });
    let Some((mut lines, rights, empty, select, winbar, wanted, bar)) = drawn else { return Ok(()) };
    // Repositories met while drawing: read them (drawn again when read).
    for root in wanted {
        start_git(root);
    }
    if let Some(msg) = empty {
        lines = vec![Line::from_spans([wp_ui::text::Span::hl(msg, crate::hl::HIDDEN)])];
    }
    popup.set_content(&lines)?;
    // With its marks: they cover the end of a row that reaches them.
    let widest = lines
        .iter()
        .enumerate()
        .map(|(i, l)| l.width() as usize + rights.get(i).map_or(0, |r| r.width() as usize))
        .max()
        .unwrap_or(0);
    with_state(|s| s.widest = widest);
    // The marks, at the window's right edge whatever its scroll.
    let buf = popup.buffer();
    let ns = wp_ui::nvim::Namespace::create("AbstractExplorerMarks");
    buf.clear_namespace(ns, ..)?;
    for (i, right) in rights.iter().enumerate().filter(|(_, r)| !r.spans.is_empty()) {
        let mark = wl_nvim::Extmark {
            virt_text: wp_ui::nvim::chunks(right),
            virt_text_pos: wl_nvim::VirtTextPos::RightAlign,
            hl_mode: Some(wl_nvim::HlMode::Combine),
            ..Default::default()
        };
        let _ = buf.set_extmark(ns, i, 0, &mark);
    }
    // The header: the filter bar, and the sources over it (else over the tree).
    let header = with_state(|s| s.header.clone()).flatten().filter(Popup::is_open);
    if let (Some(h), Some(mut bar)) = (&header, bar) {
        // The box's bottom border goes over the row under the header (the
        // split's separator), so the tree starts right below the box.
        let bottom = bar.pop();
        h.set_content(&bar)?;
        // Just the box (and the sources), whatever resized the windows.
        let height = (bar.len() + header_winbar()) as u32;
        if let Some(hw) = h.window() {
            if hw.height().is_ok_and(|n| n != height) {
                hw.set_height(height)?;
            }
            if let Some(bottom) = bottom {
                place_cover(hw, &bottom)?;
            }
        }
    }
    // The review's tree has no sources over it.
    if let Some(bar) = winbar.filter(|_| !crate::review::is_here()) {
        match header.as_ref().and_then(|h| h.window()) {
            Some(hw) => hw.set_local_option("winbar", bar)?,
            None => win.set_local_option("winbar", bar)?,
        }
    }
    if let Some(i) = select {
        // Centred when it was out of view; else the view stays.
        let line = row_to_line(i);
        let (top, h) = (view_of(win).map_or(1, |v| v.0), win.height().unwrap_or(1) as usize);
        win.set_cursor(line, 0)?;
        if !(top..top + h).contains(&line) {
            let _ = win.call(|| vimscript::command("normal! zz"));
        }
    }
    draw_selection();
    if select.is_some() {
        fit_names();
    }
    Ok(())
}

/// Highlight the selected row.
fn draw_selection() {
    let Some(popup) = popup() else { return };
    let buf = popup.buffer();
    let ns = wp_ui::nvim::Namespace::create("AbstractExplorerSelection");
    let _ = buf.clear_namespace(ns, ..);
    let at = with_state(|s| s.selected.as_ref().and_then(|p| s.rows.iter().position(|r| r.path == *p))).flatten();
    if let Some(i) = at {
        let mark = wl_nvim::Extmark {
            line_hl_group: Some(crate::hl::SELECTED.to_string()),
            priority: Some(10),
            ..Default::default()
        };
        let _ = buf.set_extmark(ns, i, 0, &mark);
    }
}

/// The cursor moved in the tree: by a key or a click, its row is selected;
/// by scrolling, nothing is.
fn select_cursor_row() {
    let Some(win) = window() else { return };
    let cursor = win.cursor().ok();
    let parked = with_state(|s| s.parked.take()).flatten();
    if parked.is_some() && parked == cursor {
        return;
    }
    select_at_cursor();
}

/// What the explorer does with typed keys, seen as they come (every
/// window, every mode):
/// - the wheel over the tree scrolls it, in one move within its limits;
///   Neovim doesn't scroll it first (the key is dropped), so it never shows
///   past them to be put back: nothing flickers. Over the header (and the
///   box's bottom row), the wheel does nothing: it shows all it has;
/// - a click in the tree selects its row, even where a scroll parked the
///   cursor (no cursor move to see then); whether the last key was a click
///   also tells the header a click from arriving by keys.
fn watch_keys() -> Result<()> {
    let l = lua::lua()?;
    // Returns whether to drop the key.
    let handle = l.create_function(|_, kind: mlua::String| Ok(on_key(&kind.to_str()?)))?;
    let watch: mlua::Function = l
        .load(
            r#"
            local handle = ...
            local kinds = {}
            for _, k in ipairs({ "LeftMouse", "ScrollWheelDown", "ScrollWheelUp", "ScrollWheelLeft",
                                 "ScrollWheelRight", "S-ScrollWheelDown", "S-ScrollWheelUp" }) do
              kinds[vim.keycode("<" .. k .. ">")] = k
            end
            vim.on_key(function(key, typed)
              if handle(kinds[key] or kinds[typed] or "") then return "" end
            end, vim.api.nvim_create_namespace("AbstractExplorerKeys"))
            "#,
        )
        .into_function()?;
    watch.call::<()>(handle)?;
    Ok(())
}

/// A typed key (its name, for the ones the explorer looks at; else empty).
/// Whether to drop it.
fn on_key(kind: &str) -> bool {
    let click = kind == "LeftMouse";
    let Some(tree) = with_state(|s| {
        s.clicking = click;
        s.popup.clone()
    })
    .flatten()
    .filter(Popup::is_open)
    .and_then(|p| p.window()) else {
        return false;
    };
    if click {
        let _ = nvim::schedule(move || {
            if Window::current() == tree && mouse_window() == Some(tree) {
                with_state(|s| s.parked = None);
                select_at_cursor();
            }
        });
        return false;
    }
    let (rows, cols): (i64, i64) = match kind {
        "ScrollWheelDown" => (1, 0),
        "ScrollWheelUp" => (-1, 0),
        "ScrollWheelRight" => (0, 1),
        "ScrollWheelLeft" => (0, -1),
        // A page, as Neovim scrolls with Shift.
        "S-ScrollWheelDown" => (i64::MAX, 0),
        "S-ScrollWheelUp" => (i64::MIN, 0),
        _ => return false,
    };
    let under = mouse_window();
    let header = header_window();
    let cover = with_state(|s| s.cover.as_ref().and_then(Popup::window)).flatten();
    let ours = |w: Option<Window>| w.is_some() && (w == Some(tree) || w == header || w == cover);
    // A scroll going on keeps its window, wherever the pointer went.
    let now = std::time::Instant::now();
    let latched = with_state(|s| match s.scrolling {
        Some((last, win)) if now.duration_since(last).as_millis() <= u128::from(s.config.scroll_latch_ms) => Some(win),
        _ => None,
    })
    .flatten()
    .filter(|w| w.is_valid());
    let target = latched.or(under);
    if let Some(win) = target {
        with_state(|s| s.scrolling = Some((now, win)));
    }
    let (ver, hor) = wheel_steps();
    let steps = |win: Window| {
        let page = win.height().unwrap_or(1) as i64;
        let rows = match rows {
            i64::MAX => page,
            i64::MIN => -page,
            n => n * ver,
        };
        (rows, cols * hor)
    };
    match target {
        // The tree: in one move within its limits. (Window changes wait
        // until Neovim is done with the key.)
        Some(win) if win == tree => {
            let (rows, cols) = steps(win);
            let _ = nvim::schedule(move || scroll_by(win, rows, cols));
            true
        },
        // The header shows all it has.
        Some(win) if ours(Some(win)) => true,
        // Another window's scroll, the pointer now over the explorer: that
        // window goes on scrolling.
        Some(win) if ours(under) => {
            let (rows, cols) = steps(win);
            let _ = nvim::schedule(move || scroll_other(win, rows, cols));
            true
        },
        // Elsewhere: Neovim's.
        _ => false,
    }
}

/// Scroll `win` (not the tree) `rows` down and `cols` right, as the wheel
/// does.
fn scroll_other(win: Window, rows: i64, cols: i64) {
    let mut keys = String::new();
    if rows != 0 {
        keys.push_str(&format!("{}{}", rows.abs(), if rows > 0 { '\x05' } else { '\x19' }));
    }
    if cols != 0 {
        keys.push_str(&format!("{}{}", cols.abs(), if cols > 0 { "zl" } else { "zh" }));
    }
    if !keys.is_empty() {
        let _ = win.call(move || vimscript::command(&format!("normal! {keys}")));
    }
}

/// Select the row under the tree's cursor.
fn select_at_cursor() {
    let Some(row) = crate::actions::cursor_row() else { return };
    with_state(|s| s.selected = Some(row.path));
    draw_selection();
}

/// The window under the mouse pointer.
fn mouse_window() -> Option<Window> {
    let pos: wl_nvim::Dict = vimscript::call("getmousepos", ()).ok()?;
    let id = pos.get_as::<i64>("winid").unwrap_or(0);
    (id > 0).then(|| Window::from_id(id))
}

/// Scroll the tree `rows` down and `cols` right (negative: up, left), as
/// far as its limits allow, in one move: nothing to undo, so nothing
/// flickers. The selection stays.
fn scroll_by(win: Window, rows: i64, cols: i64) {
    let Some((top, left)) = view_of(win) else { return };
    let (max_top, max_left) = scroll_limits(win);
    let to_top = (top as i64 + rows).clamp(1, max_top.max(1) as i64) as usize;
    let to_left = (left as i64 + cols).clamp(0, max_left as i64) as usize;
    if (to_top, to_left) != (top, left) {
        set_view(win, to_top, to_left);
    }
}

/// Lines and columns one wheel step scrolls (`mousescroll`, default
/// `ver:3,hor:6`).
fn wheel_steps() -> (i64, i64) {
    let (mut ver, mut hor) = (3, 6);
    if let Ok(opt) = wl_nvim::option::get::<String>("mousescroll") {
        for part in opt.split(',') {
            match part.split_once(':') {
                Some(("ver", n)) => ver = n.parse().unwrap_or(ver),
                Some(("hor", n)) => hor = n.parse().unwrap_or(hor),
                _ => {},
            }
        }
    }
    (ver, hor)
}

/// `win`'s first line and column in view.
fn view_of(win: Window) -> Option<(usize, usize)> {
    let view = std::rc::Rc::new(std::cell::Cell::new(None));
    let got = view.clone();
    win.call(move || {
        let v: wl_nvim::Dict = vimscript::call("winsaveview", ())?;
        let int = |k: &str| v.get_as::<i64>(k).unwrap_or(0).max(0) as usize;
        got.set(Some((int("topline").max(1), int("leftcol"))));
        Ok(())
    })
    .ok()?;
    view.get()
}

/// The editor cell (0-based row, column) of the selected row's icon — the
/// cursor's row when that is out of view. `None` without a window.
pub fn selected_cell() -> Option<(u32, u32)> {
    let win = window()?;
    let (top, left) = view_of(win)?;
    let bar = usize::from(win.option::<String>("winbar").is_ok_and(|b| !b.is_empty()));
    let rows = (win.height().ok()? as usize).saturating_sub(bar).max(1);
    let in_view = |line: &usize| (top..top + rows).contains(line);
    let selected = with_state(|s| {
        let p = s.selected.as_ref()?;
        s.rows.iter().position(|r| r.path == *p).map(row_to_line)
    })
    .flatten();
    let line = selected
        .filter(in_view)
        .or_else(|| win.cursor().ok().map(|(l, _)| l))
        .filter(in_view)
        .unwrap_or(top);
    let icon = with_state(|s| s.extents.get(line_to_row(line)?).map(|&(icon, ..)| icon)).flatten().unwrap_or(0);
    let (row, col) = win.position().ok()?;
    Some(((row + bar + line - top) as u32, (col + icon.saturating_sub(left)) as u32))
}

/// Show the tree from line `top` and column `left`. Neovim keeps a view
/// only with the cursor in it, so the cursor goes in first: on the
/// selected row when that is in view, else the nearest row that is (within
/// `scrolloff`), in a column in view (`sidescrolloff`; past a short row's
/// end, with `virtualedit=all`). Where it went is parked: not a selection.
fn set_view(win: Window, top: usize, left: usize) {
    let (h, w) = (win.height().unwrap_or(1) as usize, win.width().unwrap_or(1) as usize);
    let lines = popup().and_then(|p| p.buffer().line_count().ok()).unwrap_or(1).max(1);
    let selected = with_state(|s| s.selected.as_ref().and_then(|p| s.rows.iter().position(|r| r.path == *p)))
        .flatten()
        .map(row_to_line);
    let parked = std::rc::Rc::new(std::cell::Cell::new(None));
    let got = parked.clone();
    let _ = win.call(move || {
        let opt = |name: &str| -> usize {
            vimscript::call::<i64>("eval", (format!("&{name}"),)).unwrap_or(0).max(0) as usize
        };
        let so = opt("scrolloff").min(h.saturating_sub(1) / 2);
        let sso = opt("sidescrolloff").min(w.saturating_sub(1) / 2);
        // The lines the cursor may be on in this view.
        let first = if top <= 1 { 1 } else { top + so };
        let last = if top + h > lines { lines } else { top + h - 1 - so };
        let (first, last) = (first.min(lines), last.max(first.min(lines)));
        let (lnum, _) = win.cursor().unwrap_or((1, 0));
        let lnum = match selected {
            Some(sel) if (first..=last).contains(&sel) => sel,
            _ => lnum.clamp(first, last),
        };
        // The screen columns it may be on.
        let vcol = vimscript::call::<i64>("virtcol", (".",)).unwrap_or(1).max(1) as usize;
        let lo = if left == 0 { 1 } else { left + 1 + sso };
        let hi = (left + w).saturating_sub(sso).max(lo);
        let vcol = vcol.clamp(lo, hi);
        vimscript::command(&format!("call cursor({lnum}, 1)"))?;
        vimscript::command(&format!("normal! {vcol}|"))?;
        vimscript::command(&format!("call winrestview({{'topline': {top}, 'leftcol': {left}}})"))?;
        got.set(win.cursor().ok());
        Ok(())
    });
    with_state(|s| s.parked = parked.get());
}

/// The furthest the tree may scroll: its first line in view, its first
/// column.
fn scroll_limits(win: Window) -> (usize, usize) {
    let (past, widest) = with_state(|s| (s.config.scroll_past as usize, s.widest)).unwrap_or((0, 0));
    let (h, w) = (win.height().unwrap_or(1) as usize, win.width().unwrap_or(1) as usize);
    let lines = popup().and_then(|p| p.buffer().line_count().ok()).unwrap_or(0);
    let max_top = if lines <= h { 1 } else { lines - h + 1 + h * past / 100 };
    let max_left = if widest <= w { 0 } else { widest - w + w * past / 100 };
    (max_top, max_left)
}

/// Scroll the tree sideways so the names in view end before their marks,
/// as far as the selected row's icon stays in view (`fit_names`); back to
/// the left edge when they all fit there.
pub fn fit_names() {
    let Some(win) = window() else { return };
    let Some((top, left)) = view_of(win) else { return };
    let (h, w) = (win.height().unwrap_or(1) as usize, win.width().unwrap_or(1) as usize);
    let fit = with_state(|s| {
        if !s.config.fit_names {
            return None;
        }
        let first = line_to_row(top)?;
        let shown = s.extents.iter().skip(first).take(h);
        let need = shown.map(|&(_, end, marks)| (end + marks).saturating_sub(w)).max().unwrap_or(0);
        let selected = s.selected.as_ref().and_then(|p| s.rows.iter().position(|r| r.path == *p));
        let cap = selected.and_then(|i| s.extents.get(i)).map_or(0, |&(icon, ..)| icon);
        Some(need.min(cap))
    })
    .flatten();
    let Some(to_left) = fit else { return };
    let to_left = to_left.min(scroll_limits(win).1);
    if to_left != left {
        set_view(win, top, to_left);
    }
}

/// The tree scrolled (keys, the wheel from another window, a draw): keep
/// it within `scroll_past` (percent of the window) of its last line and
/// its widest row. Scrolled while another window has the cursor, Neovim
/// moved the tree's cursor along: that isn't a selection either.
fn clamp_scroll() {
    let Some(win) = window() else { return };
    let Some((top, left)) = view_of(win) else { return };
    let (max_top, max_left) = scroll_limits(win);
    let (to_top, to_left) = (top.min(max_top.max(1)), left.min(max_left));
    if (to_top, to_left) != (top, left) {
        set_view(win, to_top, to_left);
    } else if win != Window::current() {
        let at = win.cursor().ok();
        with_state(|s| s.parked = at);
    }
}

/// The 1-row float over the separator under the header window `hw`: the
/// filter box's bottom border.
fn place_cover(hw: Window, bottom: &Line) -> Result<()> {
    let (row, col) = hw.position()?;
    let (w, h) = (hw.width()?, hw.height()?);
    let at = Position::At { row: (row + h as usize) as f64, col: col as f64 };
    let size = Size { width: Dim::Cells(w), height: Dim::Cells(1) };
    let cover = match with_state(|s| s.cover.clone()).flatten() {
        Some(c) => c,
        None => {
            let c = Popup::new(PopupOptions {
                size,
                position: at,
                border: Border::None,
                focusable: false,
                enter: false,
                zindex: 10,
                window: WindowOptions::bare(),
                ..Default::default()
            })?;
            with_state(|s| s.cover = Some(c.clone()));
            c
        },
    };
    cover.set_content(std::slice::from_ref(bottom))?;
    cover.set_size(size)?;
    cover.set_position(at)?;
    cover.open()
}

/// What a row shows besides its name.
fn marks(s: &mut State, row: &Row, pattern: Option<&Pattern>) -> Marks {
    let mut m = Marks::default();
    if s.config.git {
        // A directory's own status counts only when git reports it whole.
        m.git = s.gits.status(&row.path).filter(|st| !row.is_dir() || st.change >= git::Change::Untracked);
        if row.is_dir() {
            m.git_below = s.gits.below(&row.path);
        } else if s.config.git_stats && s.source == Source::GitStatus {
            m.stats = s.gits.stats(&row.path);
        }
    }
    m.modified = !row.is_dir() && s.modified.contains(&row.path);
    m.diagnostic = s.diagnostics.get(&row.path).copied();
    // The root is a heading, not a match.
    if let Some(p) = pattern.filter(|_| row.kind != model::Kind::Root) {
        m.matched = p.positions(&row.name);
    }
    m
}

/// The filter bar: the query, or the placeholder.
fn filter_bar(s: &State, query: Option<&str>, width: u16) -> Vec<Line> {
    use wp_ui::text::Span;
    let pad = " ".repeat(s.config.filter_margin);
    // The box: the margin on both sides, its two borders, a space inside each.
    let inner = (width as usize).saturating_sub(2 * s.config.filter_margin + 2);
    let border = |l: &str, r: &str| {
        Line::from_spans([
            Span::raw(pad.clone()),
            Span::hl(format!("{l}{}{r}", "─".repeat(inner)), crate::hl::FILTER_BORDER),
        ])
    };
    // Where it searches, when that isn't the root (a project below it).
    let scope = s.filter.as_ref().and_then(|f| f.files.as_ref()).map(|(scope, _)| scope).filter(|sc| **sc != s.root);
    let within = scope
        .and_then(|sc| sc.file_name())
        .map(|n| format!("  in {}", n.to_string_lossy()))
        .unwrap_or_default();
    let text: Vec<Span> = match query {
        Some(q) => vec![Span::hl(q.to_string(), crate::hl::FILE), Span::hl(within, crate::hl::HIDDEN)],
        None => vec![Span::hl(s.config.filter_placeholder.clone(), crate::hl::HIDDEN)],
    };
    let mut middle = Line::from_spans([Span::raw(pad.clone()), Span::hl("│ ", crate::hl::FILTER_BORDER)]);
    let mut used = 0;
    for span in text {
        let room = inner.saturating_sub(1 + used);
        let t = render::truncate_end(&span.text, room);
        used += wp_ui::text::display_width(&t) as usize;
        middle.spans.push(Span { text: t, hl: span.hl });
    }
    middle.spans.push(Span::raw(" ".repeat(inner.saturating_sub(1 + used))));
    middle.spans.push(Span::hl("│", crate::hl::FILTER_BORDER));
    vec![border("╭", "╮"), middle, border("╰", "╯")]
}

/// The source selector: each source's label, the current one highlighted.
fn winbar(s: &State, filter: Option<&str>) -> String {
    let mut bar = String::new();
    for (i, src) in s.config.sources.iter().enumerate() {
        let group = if *src == s.source { crate::hl::SOURCE_ACTIVE } else { crate::hl::SOURCE };
        let label = s.config.source_labels.of(*src).replace('%', "%%");
        // A click on a label shows its source (see `setup::export_api`).
        bar.push_str(&format!("%{i}@v:lua.{SOURCE_CLICK}@%#{group}# {label} %*%X"));
    }
    // The query shows in the filter bar; only without one, here.
    if let Some(q) = filter.filter(|_| !s.config.filter_bar) {
        bar.push_str(&format!("%#{}# /{}%*", crate::hl::MATCH, q.replace('%', "%%")));
    }
    bar
}

// ============================================================================
// Keeping it current
// ============================================================================

/// Read everything again: listings, git, diagnostics, modified buffers.
pub fn refresh() {
    let known = with_state(|s| {
        s.cache.clear();
        if let Some(f) = s.filter.as_mut() {
            f.files = None;
        }
        // Repositories are found again; the ones read are read again (what
        // they show stays until then).
        s.gits.owner.clear();
        let known: Vec<PathBuf> = s.gits.repos.keys().cloned().collect();
        (known, s.config.git, s.config.diagnostics)
    });
    let Some((known, git, diagnostics)) = known else { return };
    refresh_modified();
    if diagnostics {
        refresh_diagnostics();
    }
    if git {
        for root in known {
            start_git(root);
        }
    }
    let _ = render();
}

/// [`refresh`] soon, once however often it is asked for meanwhile.
pub fn refresh_soon() {
    let queued = with_state(|s| std::mem::replace(&mut s.refresh_queued, true)).unwrap_or(true);
    if queued {
        return;
    }
    let _ = nvim::defer(100, || {
        with_state(|s| s.refresh_queued = false);
        if is_visible() {
            refresh();
        }
    });
}

/// `git status` for the repository at `root`, on a thread; the answer is
/// drawn when it comes.
fn start_git(root: PathBuf) {
    if !with_state(|s| s.config.git && !s.gits.jobs.contains_key(&root)).unwrap_or(false) {
        return;
    }
    let rx = git::spawn(root.clone());
    let poll = root.clone();
    let Ok(timer) = Timer::interval(25, move || poll_git(&poll)) else { return };
    with_state(|s| s.gits.jobs.insert(root, (rx, timer)));
}

fn poll_git(root: &Path) {
    let done = with_state(|s| {
        let (rx, _) = s.gits.jobs.get(root)?;
        match rx.try_recv() {
            Ok(repo) => {
                s.gits.jobs.remove(root);
                match repo {
                    Some(repo) => {
                        s.gits.repos.insert(root.to_path_buf(), repo);
                    },
                    None => {
                        s.gits.repos.remove(root);
                    },
                }
                s.cache.clear(); // what is ignored may have changed
                Some(true)
            },
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                s.gits.jobs.remove(root);
                Some(false)
            },
        }
    })
    .flatten();
    if done == Some(true) {
        let _ = nvim::schedule(|| {
            let _ = render();
        });
    }
}

pub fn refresh_modified() {
    let modified: HashSet<PathBuf> = Buffer::list()
        .into_iter()
        .filter(|b| b.is_loaded() && b.option::<bool>("modified").unwrap_or(false))
        .filter_map(|b| b.name().ok().filter(|n| !n.is_empty()).map(PathBuf::from))
        .collect();
    with_state(|s| s.modified = modified);
}

pub fn refresh_diagnostics() {
    const WORST: &str = "local out = {} \
        for _, d in ipairs(vim.diagnostic.get()) do \
            local name = vim.api.nvim_buf_get_name(d.bufnr) \
            if name ~= '' and (out[name] == nil or d.severity < out[name]) then out[name] = d.severity end \
        end \
        return out";
    let Ok(table) = lua::lua().and_then(|l| Ok(l.load(WORST).eval::<mlua::Table>()?)) else { return };
    let Some(root) = with_state(|s| s.root.clone()) else { return };
    let mut map: HashMap<PathBuf, Severity> = HashMap::new();
    for (name, n) in table.pairs::<String, i64>().filter_map(|p| p.ok()) {
        let Some(sev) = Severity::from_nvim(n) else { continue };
        let path = PathBuf::from(name);
        let mut at = Some(path.as_path());
        while let Some(p) = at {
            let slot = map.entry(p.to_path_buf()).or_insert(sev);
            *slot = (*slot).min(sev);
            if p == root || !p.starts_with(&root) {
                break;
            }
            at = p.parent();
        }
    }
    with_state(|s| s.diagnostics = map);
}

/// The current buffer changed: find its file in the tree.
pub fn follow(buf: Buffer) {
    let follow = with_state(|s| s.config.follow_current_file).unwrap_or(false);
    if !follow || !is_visible() || buffer() == Some(buf) {
        return;
    }
    if buf.buftype().ok() != Some(Buftype::Normal) {
        return;
    }
    let Some(path) = buf.name().ok().filter(|n| !n.is_empty()).map(PathBuf::from) else { return };
    let under = with_state(|s| {
        // Already shown and selected: the tree stays as it is scrolled.
        let shown = s.selected.as_ref() == Some(&path) && s.rows.iter().any(|r| r.path == path);
        if shown || !path.starts_with(&s.root) {
            return false;
        }
        open_to(s, &path);
        s.pending_select = Some(path.clone());
        true
    })
    .unwrap_or(false);
    if under {
        let _ = render();
    }
}

// ============================================================================
// Preview
// ============================================================================

pub fn toggle_preview() -> Result<()> {
    if with_state(|s| s.preview.is_some()).unwrap_or(false) {
        close_preview();
        return Ok(());
    }
    let Some(win) = window() else { return Ok(()) };
    let (row, col) = win.position()?;
    let (w, h) = (win.width()?, win.height()?);
    let (cols, _) = wp_ui::geometry::editor_size()?;
    let side = with_state(|s| s.config.side).unwrap_or(Side::Left);
    let width = cols.saturating_sub(w + 4).clamp(20, 100);
    let col = match side {
        Side::Left => (col as u32 + w + 1) as f64,
        Side::Right => (col as u32).saturating_sub(width + 3) as f64,
    };
    let view = CodeView::new()?;
    let widget = view.clone();
    let surface = Surface::float(PopupOptions {
        size: Size { width: Dim::Cells(width), height: Dim::Cells(h.saturating_sub(2).max(3)) },
        position: Position::At { row: row as f64, col },
        border: Border::Rounded,
        focusable: false,
        enter: false,
        ..Default::default()
    })?
    .hide_on_esc(false)
    .show(move || widget.widget())?;
    with_state(|s| s.preview = Some(Preview { surface, view, path: None }));
    update_preview()
}

pub fn close_preview() {
    if let Some(p) = with_state(|s| s.preview.take()).flatten() {
        p.surface.close();
    }
}

/// Show the file under the cursor in the preview.
fn update_preview() -> Result<()> {
    let Some(path) = crate::actions::current_row().filter(|r| !r.is_dir()).map(|r| r.path) else { return Ok(()) };
    let view = with_state(|s| {
        let p = s.preview.as_mut()?;
        if p.path.as_ref() == Some(&path) {
            return None;
        }
        p.path = Some(path.clone());
        Some(p.view.clone())
    })
    .flatten();
    let Some(view) = view else { return Ok(()) };
    show_file(&view, &path)
}

/// The text of the file `path` in `view`.
pub fn show_file(view: &CodeView, path: &Path) -> Result<()> {
    let text = std::fs::read(path).ok().filter(|b| b.len() < 2 << 20 && !b.contains(&0));
    let Some(text) = text else {
        return view.set_content(&["(binary or too large)"], "");
    };
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text.lines().take(2000).collect();
    let ft: String = lua::lua()
        .and_then(|l| {
            let f: mlua::Function =
                l.load("function(p) return vim.filetype.match({ filename = p }) or '' end").eval()?;
            Ok(f.call::<String>(path.to_string_lossy().into_owned())?)
        })
        .unwrap_or_default();
    view.set_content(&lines, &ft)
}

// ============================================================================
// Messages
// ============================================================================

pub fn report(res: Result<()>) {
    if let Err(e) = res {
        message(&e.to_string(), Level::Error);
    }
}

pub fn message(msg: &str, level: Level) {
    let opts = NotifyOptions { title: Some("Explorer".into()), level, ..Default::default() };
    if notify(msg.to_string(), opts).is_err() {
        eprintln!("Explorer: {msg}");
    }
}

/// The keys and what they do, for the help window.
pub fn help_lines(config: &Config) -> Vec<(String, &'static str)> {
    Action::ALL
        .iter()
        .filter_map(|a| {
            let keys = config.keys_of(*a);
            (!keys.is_empty()).then(|| (keys.join(" "), a.describe()))
        })
        .collect()
}
