//! Abstract's status line: mode, file, size, virtualenv, git, grapple on
//! the left; diagnostics and language servers in the middle; search matches
//! and position on the right. Ported from abstract-line (Lua).
//!
//! `'statusline'` is `%!v:lua.require'statusline'.render()`, so Neovim asks
//! for the line on (almost) every redraw. [`render`] reads the window it is
//! for (`g:statusline_winid`) through neovim-rs, the C API. What only Lua
//! has is cached per buffer and dropped when it changes:
//!
//! - language servers and diagnostic counts: `LspAttach`, `LspDetach`,
//!   `DiagnosticChanged`;
//! - grapple's status: its `User GrappleUpdate` / `GrappleScopeChanged`,
//!   and `DirChanged`.
//!
//! `searchcount()` is kept for as long as the pattern, cursor and text stay
//! the same.
//!
//! - Floats in `ignored_floats` ([`WindowKind`]s: a picker's prompt, a
//!   terminal) don't take the line over: it keeps showing the window that
//!   was in use.
//! - [`setup`] with a [`Config`]; from Lua, `require("statusline").setup({
//!   exclude_filetypes, hide_filetypes, hidden_clients, ignored_floats })`
//!   applies the table over the current config
//! - `require("statusline").render()`

mod components;
mod config;
mod hl;
mod window_kind;

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use mlua::{Function, Table};
use wl_nvim::{Augroup, Autocmd, AutocmdArgs, Buffer, Dict, Window, editor, lua, option, vimscript};

pub use components::{Git, Line, Lsp, Search};
pub use config::Config;
pub use window_kind::WindowKind;
pub use wl_nvim::Buftype;

/// The `'statusline'` expression.
const STATUSLINE: &str = "%!v:lua.require'statusline'.render()";

/// Lua-only facts, as `(client names, errors, warnings, infos, hints)`.
const LSP_LUA: &str = r#"
return function(buf)
    local names = {}
    for _, c in ipairs(vim.lsp.get_clients({ bufnr = buf })) do
        names[#names + 1] = c.name
    end
    local n, S = vim.diagnostic.count(buf), vim.diagnostic.severity
    return names, n[S.ERROR] or 0, n[S.WARN] or 0, n[S.INFO] or 0, n[S.HINT] or 0
end
"#;

/// grapple's status for the current buffer; `nil` when grapple isn't loaded
/// (it isn't loaded for us).
const GRAPPLE_LUA: &str = r#"
return function()
    local grapple = package.loaded.grapple
    if not grapple then return nil end
    local ok, status = pcall(grapple.statusline)
    return ok and status or nil
end
"#;

/// `searchcount()`'s answer for a pattern at a cursor in a buffer state.
#[derive(Clone, PartialEq, Eq)]
struct SearchKey {
    buf: Buffer,
    tick: u64,
    cursor: (usize, usize),
    pattern: String,
}

struct State {
    config: Config,
    lsp: HashMap<Buffer, Lsp>,
    grapple: HashMap<Buffer, Option<String>>,
    search: Option<(SearchKey, Search)>,
    lsp_fn: Function,
    grapple_fn: Function,
    home: String,
    /// The last regular (non-floating) window drawn for, and the mode then:
    /// what the line keeps showing while a float has the cursor.
    last: Option<(Window, String)>,
}

thread_local! {
    // `ManuallyDrop`: holds Lua functions, which must not be released after
    // Neovim has shut Lua down (at thread exit).
    static STATE: ManuallyDrop<RefCell<Option<State>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

// ============================================================================
// Public API
// ============================================================================

/// Install the status line and `require("statusline")` with `config`.
/// Called again, the new config replaces the old.
pub fn setup(config: Config) {
    if let Err(e) = try_setup(config) {
        let _ = lua::notify(&format!("statusline: {e}"), lua::Level::Error);
    }
}

/// The config in use (the default before [`setup`]).
pub fn config() -> Config {
    with_state(|s| s.config.clone()).unwrap_or_default()
}

/// The status line for the window being drawn. Never fails: a status line
/// expression that errors is switched off by Neovim.
pub fn render() -> String {
    match catch_unwind(AssertUnwindSafe(try_render)) {
        Ok(Ok(line)) => line,
        Ok(Err(e)) => {
            tracing::warn!("statusline: {e}");
            "%f".into()
        },
        Err(_) => "%f".into(),
    }
}

// ============================================================================
// Setup
// ============================================================================

fn try_setup(config: Config) -> wl_nvim::Result<()> {
    let l = lua::lua();
    let lsp_fn: Function = l.load(LSP_LUA).eval()?;
    let grapple_fn: Function = l.load(GRAPPLE_LUA).eval()?;
    let home = std::env::var("HOME").unwrap_or_default();
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        match s.as_mut() {
            Some(state) => {
                state.config = config;
                state.lsp.clear();
            },
            None => {
                *s = Some(State {
                    config,
                    lsp: HashMap::new(),
                    grapple: HashMap::new(),
                    search: None,
                    lsp_fn,
                    grapple_fn,
                    home,
                    last: None,
                })
            },
        }
    });

    hl::define()?;
    autocmds()?;
    export_api()?;
    option::set("statusline", STATUSLINE)?;
    Ok(())
}

fn autocmds() -> wl_nvim::Result<()> {
    let group = Augroup::create("AbstractStatusline", true)?;

    Autocmd::new(["ColorScheme"]).group(group).create(|_| {
        if let Err(e) = hl::define() {
            tracing::warn!("statusline: {e}");
        }
    })?;

    // The mode is drawn in its own colour; not every mode change redraws.
    Autocmd::new(["ModeChanged"]).group(group).create(|_| redraw())?;

    Autocmd::new(["LspAttach", "DiagnosticChanged"]).group(group).create(|args: AutocmdArgs| {
        forget_lsp(args.buf);
        redraw();
    })?;
    // While `LspDetach` runs, the client is still attached.
    Autocmd::new(["LspDetach"]).group(group).create(|args: AutocmdArgs| {
        let buf = args.buf;
        forget_lsp(buf);
        let _ = lua::schedule(move || {
            forget_lsp(buf);
            redraw();
        });
    })?;

    Autocmd::new(["User"])
        .pattern("GrappleUpdate,GrappleScopeChanged")
        .group(group)
        .create(|_| forget_grapple(None))?;
    Autocmd::new(["DirChanged"]).group(group).create(|_| forget_grapple(None))?;
    Autocmd::new(["BufFilePost"])
        .group(group)
        .create(|args: AutocmdArgs| forget_grapple(Some(args.buf)))?;

    Autocmd::new(["BufWipeout"]).group(group).create(|args: AutocmdArgs| {
        with_state(|s| {
            s.lsp.remove(&args.buf);
            s.grapple.remove(&args.buf);
        });
    })?;
    Ok(())
}

fn forget_lsp(buf: Buffer) {
    with_state(|s| s.lsp.remove(&buf));
}

fn forget_grapple(buf: Option<Buffer>) {
    with_state(|s| match buf {
        Some(buf) => drop(s.grapple.remove(&buf)),
        None => s.grapple.clear(),
    });
}

/// Redraw the status lines, unless Neovim is quitting: a callback scheduled
/// before `:q` (an LSP detaching) still runs while buffers are unloaded.
fn redraw() {
    if editor::exiting() {
        return;
    }
    let _ = vimscript::command("redrawstatus");
}

/// Make the plugin available as `require("statusline")`.
fn export_api() -> wl_nvim::Result<()> {
    let l = lua::lua();
    let api = l.create_table()?;
    api.set("render", l.create_function(|_, ()| Ok(render()))?)?;
    api.set(
        "setup",
        l.create_function(|_, opts: Option<Table>| {
            let mut config = config();
            if let Some(opts) = &opts {
                config.apply(opts);
            }
            setup(config);
            Ok(())
        })?,
    )?;
    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("statusline", api)?;
    Ok(())
}

// ============================================================================
// Rendering
// ============================================================================

fn try_render() -> wl_nvim::Result<String> {
    let win = editor::var::<i64>("statusline_winid").map(Window::from_id).unwrap_or_else(|_| Window::current());
    let (win, mode) = subject(win);
    let buf = win.buffer()?;
    // Nothing to tell about a buffer being unloaded (every one, while
    // Neovim quits).
    if editor::exiting() || !buf.is_loaded() {
        return Ok("%f".into());
    }
    let filetype: String = buf.option("filetype")?;

    let (hidden, excluded) =
        with_state(|s| (s.config.hide_filetypes.contains(&filetype), s.config.exclude_filetypes.contains(&filetype)))
            .unwrap_or_default();
    if hidden {
        return Ok(format!("%#{}#%=%*", hl::HIDDEN));
    }
    if excluded {
        return Ok(format!("%#{}#%f%*", hl::MODE));
    }

    let name = buf.name()?;
    let cursor = win.cursor()?;
    let count = buf.line_count()?;
    let cwd: String = vimscript::call("getcwd", (win.id(),)).unwrap_or_default();
    let home = with_state(|s| s.home.clone()).unwrap_or_default();

    let line = Line {
        mode,
        path: components::pathshorten(&components::relative_path(&name, &cwd, &home)),
        icon: wp_ui::icons::file(&name).map(|(icon, _)| icon),
        filetype,
        modified: buf.option("modified")?,
        readonly: buf.option("readonly")?,
        size: std::fs::metadata(&name).ok().filter(|m| m.is_file()).map(|m| m.len()),
        venv: std::env::var("VIRTUAL_ENV").ok().as_deref().and_then(components::venv_name).map(str::to_string),
        git: git(buf),
        grapple: grapple(win, buf),
        lsp: lsp(buf),
        search: search(win, buf, cursor),
        pos: (cursor.0, count, cursor.1 + 1),
    };
    Ok(components::render(&line))
}

/// The window the line is about, and the mode to show. A float in
/// `ignored_floats` doesn't take the line over: it keeps showing the window
/// that was in use, as it was.
fn subject(win: Window) -> (Window, String) {
    if win.is_float() {
        let ignored = win
            .buffer()
            .is_ok_and(|buf| with_state(|s| s.config.ignored_floats.iter().any(|k| k.matches(buf))).unwrap_or(false));
        let last = with_state(|s| s.last.clone()).flatten().filter(|(w, _)| w.is_valid());
        // A float is never remembered: it isn't the window to go back to.
        return match last {
            Some(last) if ignored => last,
            _ => (win, editor::mode()),
        };
    }
    let mode = editor::mode();
    with_state(|s| s.last = Some((win, mode.clone())));
    (win, mode)
}

/// gitsigns' branch and counts (`b:gitsigns_head`, `b:gitsigns_status_dict`).
fn git(buf: Buffer) -> Option<Git> {
    let head = buf.var::<String>("gitsigns_head").ok().filter(|h| !h.is_empty())?;
    let counts = buf.var::<Dict>("gitsigns_status_dict").ok();
    let n = |key| counts.as_ref().and_then(|d| d.get(key)).and_then(|v| v.as_int()).unwrap_or(0);
    Some(Git { head, added: n("added"), changed: n("changed"), removed: n("removed") })
}

/// The language servers and diagnostics of `buf`, from the cache or Lua.
fn lsp(buf: Buffer) -> Option<Lsp> {
    if let Some(hit) = with_state(|s| s.lsp.get(&buf).cloned()).flatten() {
        return Some(hit);
    }
    let (f, hidden) = with_state(|s| (s.lsp_fn.clone(), s.config.hidden_clients.clone()))?;
    let (names, errors, warnings, infos, hints) = f.call::<(Vec<String>, i64, i64, i64, i64)>(buf.id()).ok()?;
    let clients = names.into_iter().filter(|n| !hidden.contains(n)).collect();
    let lsp = Lsp { clients, errors, warnings, infos, hints };
    with_state(|s| s.lsp.insert(buf, lsp.clone()));
    Some(lsp)
}

/// Run `f` with `win` current (it is, unless a float has the focus).
fn in_window<T: 'static>(win: Window, f: impl FnOnce() -> Option<T> + 'static) -> Option<T> {
    if win == Window::current() {
        return f();
    }
    let out = Rc::new(RefCell::new(None));
    let slot = out.clone();
    win.call(move || {
        *slot.borrow_mut() = f();
        Ok(())
    })
    .ok()?;
    out.take()
}

/// grapple's status for `buf`, from the cache or Lua; `None` while grapple
/// isn't loaded (not cached, so it shows once it is).
fn grapple(win: Window, buf: Buffer) -> Option<String> {
    if let Some(hit) = with_state(|s| s.grapple.get(&buf).cloned()).flatten() {
        return hit;
    }
    let f = with_state(|s| s.grapple_fn.clone())?;
    let status = in_window(win, move || f.call::<Option<String>>(()).ok().flatten())?;
    with_state(|s| s.grapple.insert(buf, Some(status.clone())));
    Some(status)
}

/// The matches of the last search while they are highlighted.
fn search(win: Window, buf: Buffer, cursor: (usize, usize)) -> Option<Search> {
    if editor::vvar::<i64>("hlsearch").ok()? != 1 {
        return None;
    }
    let pattern: String = vimscript::call("getreg", ("/",)).ok()?;
    let key = SearchKey { buf, tick: buf.changedtick().ok()?, cursor, pattern };
    if let Some(hit) = with_state(|s| s.search.as_ref().filter(|(k, _)| *k == key).map(|(_, v)| v.clone())).flatten() {
        return Some(hit);
    }
    let counted = in_window(win, || {
        let mut opts = Dict::new();
        opts.insert("maxcount", 999);
        opts.insert("timeout", 1000);
        let result: Dict = vimscript::call("searchcount", (opts,)).ok()?;
        let n = |k| result.get(k).and_then(|v| v.as_int()).unwrap_or(0);
        Some((n("current"), n("total")))
    })?;
    let found = Search { pattern: key.pattern.clone(), current: counted.0, total: counted.1 };
    with_state(|s| s.search = Some((key, found.clone())));
    Some(found)
}
