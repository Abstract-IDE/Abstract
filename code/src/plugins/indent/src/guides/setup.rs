//! Setting the guides up: the decoration provider, the scope tracking (the
//! cursor moved: find the scope again once it settles), the highlights and
//! `:AbstractIndentGuides`.

use wl_nvim::command::{Command, Complete, Nargs};
use wl_nvim::highlight::{self, Highlight};
use wl_nvim::lua::{self, Level, Timer};
use wl_nvim::{Augroup, Autocmd, Buffer, DecorationProvider, Window, vimscript};

use super::animate;
use super::config::GuidesConfig;
use super::render;
use super::scope::{IndentScope, Scope, settle};
use super::source::{BufSource, Source};
use super::state::{self, Active, HL, HL_SCOPE, HL_UNDERLINE, with_state};
use super::treesitter;

/// Install the guides with `config`. Called again, the new config replaces
/// the old.
pub fn setup(config: GuidesConfig) {
    if let Err(e) = try_setup(config) {
        let _ = lua::notify_titled(&e.to_string(), Level::Error, "Indent guides");
    }
}

/// How [`set_enabled`] changes the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
    Toggle,
}

/// Turn the guides on or off; returns whether they are on.
pub fn set_enabled(switch: Switch) -> wl_nvim::Result<bool> {
    let enabled = with_state(|s| {
        s.enabled = match switch {
            Switch::On => true,
            Switch::Off => false,
            Switch::Toggle => !s.enabled,
        };
        if !s.enabled {
            s.scopes.clear();
            s.animations.clear();
        }
        s.enabled
    })
    .ok_or_else(|| wl_nvim::Error::invalid("indent guides: setup() was not called"))?;
    if enabled {
        mark_all_dirty();
        update();
    }
    vimscript::command("redraw!")?;
    Ok(enabled)
}

fn try_setup(config: GuidesConfig) -> wl_nvim::Result<()> {
    state::init(config);
    highlights();
    let ns = with_state(|s| s.ns).ok_or_else(|| wl_nvim::Error::invalid("indent guides: no state"))?;
    DecorationProvider::new().on_win(render::on_win).attach(ns)?;

    let group = Augroup::create("ABSTRACT_INDENT_GUIDES", true)?;
    Autocmd::new(["CursorMoved", "CursorMovedI"]).group(group).create(|args| {
        let wins: Vec<i64> = vimscript::call("win_findbuf", (args.buf.id(),)).unwrap_or_default();
        let _ = with_state(|s| s.dirty.extend(wins.into_iter().map(Window::from_id)));
        schedule_update();
    })?;
    Autocmd::new(["BufWinEnter", "WinEnter"]).group(group).create(|_| {
        let _ = with_state(|s| s.dirty.insert(Window::current()));
        schedule_update();
    })?;
    // During these the window or buffer is still there: clean up after.
    Autocmd::new(["WinClosed", "BufDelete", "BufWipeout"]).group(group).create(|_| {
        let _ = lua::schedule(clean);
    })?;
    Autocmd::new(["ColorScheme"]).group(group).create(|_| highlights())?;

    let switches = ["toggle", "enable", "disable"].map(String::from).to_vec();
    Command::new("AbstractIndentGuides")
        .nargs(Nargs::One)
        .desc("AbstractIndentGuides: toggle | enable | disable")
        .complete(Complete::Words(switches))
        .create(|args| {
            let switch = match args.args.trim() {
                "enable" => Switch::On,
                "disable" => Switch::Off,
                "toggle" => Switch::Toggle,
                other => {
                    let msg = format!("unknown command \"{other}\"");
                    let _ = lua::notify_titled(&msg, Level::Error, "Indent guides");
                    return;
                },
            };
            match set_enabled(switch) {
                Ok(on) => {
                    let msg = format!("Indent guides {}", if on { "enabled" } else { "disabled" });
                    let _ = lua::notify_titled(&msg, Level::Info, "Indent guides");
                },
                Err(e) => {
                    let _ = lua::notify_titled(&e.to_string(), Level::Error, "Indent guides");
                },
            }
        })?;

    mark_all_dirty();
    update();
    Ok(())
}

// ============================================================================
// Highlights
// ============================================================================

/// `AbstractIndent` and `AbstractIndentScope` link to the colorscheme's
/// `Indent` and `IndentScope` when it has them (to `NonText` and `Special`
/// otherwise), unless something defined them already; the underline takes
/// the scope's colour.
fn highlights() {
    let exists = |name: &str| highlight::get(name, false).is_ok_and(|h| h != Highlight::default());
    for (name, theirs, fallback) in [(HL, "Indent", "NonText"), (HL_SCOPE, "IndentScope", "Special")] {
        let to = if exists(theirs) { theirs } else { fallback };
        let _ = highlight::set(name, &Highlight { default: true, ..Highlight::link(to) });
    }
    let sp = highlight::get(HL_SCOPE, true).ok().and_then(|h| h.fg);
    let _ = highlight::set(HL_UNDERLINE, &Highlight { sp, underline: true, ..Default::default() });
}

// ============================================================================
// Tracking the scope
// ============================================================================

fn mark_all_dirty() {
    let _ = with_state(|s| s.dirty.extend(Window::list()));
}

/// Find the scopes again once the cursor has been still for the debounce
/// time (each call restarts the wait).
fn schedule_update() {
    let Some(ms) = with_state(|s| s.config.debounce_ms) else { return };
    let timer = Timer::once(ms.max(1), update).ok();
    let old = with_state(|s| std::mem::replace(&mut s.debounce, timer));
    drop(old);
}

/// Find the scope of every window whose cursor moved.
fn update() {
    let Some(dirty) = with_state(|s| std::mem::take(&mut s.dirty)) else { return };
    for win in dirty {
        if win.is_valid() {
            check(win);
        }
    }
}

/// Find `win`'s scope; when it changed, draw the new one and clear the old.
fn check(win: Window) {
    let Ok(buf) = win.buffer() else { return };
    let Some((on, wanted, use_ts)) = with_state(|s| {
        let wanted = s.config.scope.enabled || s.config.indent.only_scope;
        (s.enabled, wanted, s.config.treesitter)
    }) else {
        return;
    };
    let found = if on && wanted && state::allowed(buf) { detect(win, buf, use_ts) } else { None };
    let folded = found.is_some_and(|scope| first_line_folded(win, scope.from));

    let changed = with_state(|s| {
        if let Some(a) = s.scopes.get_mut(&win).filter(|a| a.buf == buf && Some(a.scope) == found) {
            a.folded = folded;
            return None;
        }
        if found.is_none() && !s.scopes.contains_key(&win) {
            return None;
        }
        let prev = match found {
            Some(scope) => s.scopes.insert(win, Active { buf, scope, shown: None, folded }),
            None => s.scopes.remove(&win),
        };
        Some(prev)
    })
    .flatten();
    if let Some(prev) = changed {
        on_scope(win, buf, found, prev);
    }
}

/// Whether line `lnum` is in a closed fold in `win` (`foldclosed()` asks
/// about the current window: asked in `win`).
fn first_line_folded(win: Window, lnum: usize) -> bool {
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    let out = closed.clone();
    let _ = win.call(move || {
        out.set(vimscript::call::<i64>("foldclosed", (lnum as i64,))? != -1);
        Ok(())
    });
    closed.get()
}

/// The scope around `win`'s cursor: by treesitter when the buffer has a
/// parser, by indentation otherwise.
fn detect(win: Window, buf: Buffer, use_ts: bool) -> Option<Scope> {
    let (lnum, col) = win.cursor().ok()?;
    let src = BufSource::new(buf);
    let by_ts = if use_ts { treesitter::find(buf, &src, lnum, col) } else { None };
    by_ts.or_else(|| IndentScope::find(&src, lnum, col).map(settle))
}

/// Draw the new scope (growing it, unless only its end moved: lines added
/// inside it) and clear the old one.
fn on_scope(win: Window, buf: Buffer, scope: Option<Scope>, prev: Option<Active>) {
    if let Some(scope) = scope {
        let animate = with_state(|s| s.config.animate.enabled).unwrap_or(false)
            && !prev
                .as_ref()
                .is_some_and(|p| p.buf == buf && BufSource::new(buf).next_nonblank(p.scope.from) == scope.from);
        if animate {
            animate::start(win, scope);
        } else {
            animate::stop(win);
            let _ = win.redraw_lines(scope.from - 1, scope.to - 1);
        }
    } else {
        animate::stop(win);
    }
    if let Some(p) = prev.filter(|p| p.buf == buf) {
        let _ = win.redraw_lines(p.scope.from - 1, p.scope.to - 1);
    }
}

/// Forget closed windows, and scopes of buffers no longer shown.
fn clean() {
    let _ = with_state(|s| {
        s.levels.retain(|w, l| w.is_valid() && l.buf.is_valid());
        s.scopes.retain(|w, a| w.is_valid() && w.buffer().is_ok_and(|b| b == a.buf));
        s.animations.retain(|w, _| w.is_valid());
        s.dirty.retain(|w| w.is_valid());
    });
}
