//! What the guides keep between redraws.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::mem::ManuallyDrop;

use wl_nvim::lua::Timer;
use wl_nvim::{Buffer, Namespace, Window};

use super::config::GuidesConfig;
use super::levels::Levels;
use super::scope::Scope;

pub const HL: &str = "AbstractIndent";
pub const HL_SCOPE: &str = "AbstractIndentScope";
pub const HL_UNDERLINE: &str = "AbstractIndentScopeUnderline";

/// A window's drawn indents, valid while its buffer and the options they
/// depend on stay the same.
pub struct WinLevels {
    pub buf: Buffer,
    pub tick: u64,
    pub shiftwidth: usize,
    pub tabstop: usize,
    pub levels: Levels,
}

/// The scope shown in a window.
pub struct Active {
    pub buf: Buffer,
    pub scope: Scope,
    /// Its first line was in a closed fold when it was found (the current
    /// window is asked again on each redraw; others can't be).
    pub folded: bool,
    /// While it grows: the lines drawn so far.
    pub shown: Option<(usize, usize)>,
}

pub struct State {
    pub config: GuidesConfig,
    pub enabled: bool,
    pub ns: Namespace,
    pub levels: HashMap<Window, WinLevels>,
    pub scopes: HashMap<Window, Active>,
    /// Windows whose cursor moved since the scope was last found.
    pub dirty: HashSet<Window>,
    pub debounce: Option<Timer>,
    pub animations: HashMap<Window, Timer>,
}

thread_local! {
    // `ManuallyDrop`: nothing to tear down at thread exit (after Lua is gone).
    static STATE: ManuallyDrop<RefCell<Option<State>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

/// Run `f` on the state; `None` before setup (or when it is already in
/// use: a callback re-entered).
pub fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Set up the state, or give it a new config.
pub fn init(config: GuidesConfig) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        match s.as_mut() {
            Some(state) => {
                state.config = config;
                state.levels.clear();
            },
            None => {
                *s = Some(State {
                    config,
                    enabled: true,
                    ns: Namespace::create("AbstractIndentGuides"),
                    levels: HashMap::new(),
                    scopes: HashMap::new(),
                    dirty: HashSet::new(),
                    debounce: None,
                    animations: HashMap::new(),
                })
            },
        }
    });
}

/// Whether `buf` gets guides: a file buffer (no `buftype`), not turned off
/// with `g:abstract_indent_guides` or `b:abstract_indent_guides` = `v:false`.
pub fn allowed(buf: Buffer) -> bool {
    buf.option::<String>("buftype").is_ok_and(|t| t.is_empty())
        && wl_nvim::editor::var::<bool>("abstract_indent_guides").unwrap_or(true)
        && buf.var::<bool>("abstract_indent_guides").unwrap_or(true)
}

/// `shiftwidth`, or `tabstop` when it is 0 (as `shiftwidth()` reports it).
pub fn shiftwidth(buf: Buffer) -> (usize, usize) {
    let ts = buf.option::<i64>("tabstop").unwrap_or(8).max(1) as usize;
    let sw = buf.option::<i64>("shiftwidth").unwrap_or(0).max(0) as usize;
    (if sw == 0 { ts } else { sw }, ts)
}
