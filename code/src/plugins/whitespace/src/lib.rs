//! Whitespace: show spaces, tabs, no-break spaces and line ends — by default
//! only inside the visual selection, the way VS Code does.
//!
//! Nothing is stored in the buffer: a decoration provider overlays the glyphs
//! while Neovim redraws, so they follow the selection as it moves and cost
//! nothing off screen. Leading and trailing spaces get their own glyphs, and
//! the line end follows `fileformat`. Drawn with `AbstractWhitespace` (linked
//! to `Whitespace`).
//!
//! - `:AbstractWhiteSpace toggle | enable | disable`
//! - `require("whitespace").toggle()` / `.enable()` / `.disable()`
//! - `require("whitespace").setup({ modes, glyphs, ignore_filetypes, ignore_buftypes })`
//!
//! Inspired by mcauley-penney/visual-whitespace.nvim. Replaces
//! abstract-plugs.nvim's `whitespace` module.

mod config;
mod marks;

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;

use mlua::{Table, Value};
use wp_ui::nvim::{
    self, Buffer, CommandOpts, DecorWin, ExtmarkOpts, HlMode, Namespace, VirtTextPos, Window, decoration_provider,
};
use wp_ui::text::{Line, Span as TextSpan};
use wp_ui::view::{Level, NotifyOptions, notify};
use wp_ui::{Error, Result, lua, theme};

pub use config::{Config, Glyphs};
use marks::Span;

const HL: &str = "AbstractWhitespace";

/// What to decorate in the window being redrawn.
enum Selection {
    /// Every line, whole.
    All,
    /// These rows (0-based), these columns.
    Rows(HashMap<i64, Span>),
}

struct State {
    config: Config,
    enabled: bool,
    ns: Namespace,
    /// Set by `on_win` for the current window, read by `on_line`.
    selection: Selection,
}

thread_local! {
    // `ManuallyDrop`: nothing to tear down at thread exit (after Lua is gone).
    static STATE: ManuallyDrop<RefCell<Option<State>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

// ============================================================================
// Public API
// ============================================================================

/// Install the decoration provider, `:AbstractWhiteSpace` and
/// `require("whitespace")`. Options already in `vim.g.abstract_whitespace_opts`
/// are kept.
pub fn setup() {
    setup_with_opts(Value::Nil);
}

/// Like [`setup`], replacing the options with `opts` (a Lua table) unless it is `nil`.
pub fn setup_with_opts(opts: Value) {
    report(try_setup(opts));
}

/// How [`set_enabled`] changes the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
    Toggle,
}

/// Turn the rendering on or off, and say which.
pub fn set_enabled(switch: Switch) -> Result<()> {
    let enabled = with_state(|s| {
        s.enabled = match switch {
            Switch::On => true,
            Switch::Off => false,
            Switch::Toggle => !s.enabled,
        };
        s.enabled
    })
    .ok_or_else(|| Error::invalid("setup() was not called"))?;
    lua::cmd("redraw!")?;
    let msg = format!("Whitespace {}", if enabled { "enabled" } else { "disabled" });
    notify(msg, NotifyOptions { title: Some("Whitespace".into()), ..Default::default() })?;
    Ok(())
}

// ============================================================================
// Setup
// ============================================================================

fn try_setup(opts: Value) -> Result<()> {
    if !opts.is_nil() {
        Config::store(opts)?;
    }
    let config = Config::load()?;
    let ns = Namespace::create("AbstractWsp")?;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        match s.as_mut() {
            Some(state) => state.config = config,
            None => *s = Some(State { config, enabled: true, ns, selection: Selection::All }),
        }
    });

    // A colorscheme clears the link; put it back.
    theme::link(HL, "Whitespace")?;
    let group = nvim::augroup("AbstractWhitespace")?;
    nvim::autocmd(&["ColorScheme"], None, Some(group), |_| {
        let _ = theme::link(HL, "Whitespace");
    })?;

    decoration_provider(ns, on_win, on_line)?;

    nvim::user_command(
        "AbstractWhiteSpace",
        &CommandOpts {
            nargs: Some("1"),
            desc: Some("AbstractWhiteSpace: toggle | enable | disable".into()),
            choices: vec!["toggle".into(), "enable".into(), "disable".into()],
            ..Default::default()
        },
        |args| report(run(args.args.trim())),
    )?;
    export_api()
}

/// `:AbstractWhiteSpace <cmd>`.
fn run(cmd: &str) -> Result<()> {
    set_enabled(parse_switch(cmd).ok_or_else(|| Error::invalid(format!("unknown command \"{cmd}\"")))?)
}

fn parse_switch(s: &str) -> Option<Switch> {
    match s {
        "enable" => Some(Switch::On),
        "disable" => Some(Switch::Off),
        "toggle" => Some(Switch::Toggle),
        _ => None,
    }
}

/// Make the plugin available as `require("whitespace")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;

    api.set(
        "setup",
        l.create_function(|_, opts: Value| {
            setup_with_opts(opts);
            Ok(())
        })?,
    )?;
    for (name, switch) in [("enable", Switch::On), ("disable", Switch::Off), ("toggle", Switch::Toggle)] {
        api.set(
            name,
            l.create_function(move |_, ()| {
                report(set_enabled(switch));
                Ok(())
            })?,
        )?;
    }
    // abstract-plugs' `state("toggle" | "enable" | "disable")`.
    api.set(
        "state",
        l.create_function(|_, to: String| {
            report(run(&to));
            Ok(())
        })?,
    )?;

    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("whitespace", api)?;
    Ok(())
}

// ============================================================================
// Drawing
// ============================================================================

/// Decide whether `w` is drawn, and what of it. Only the current window is.
fn on_win(w: &DecorWin) -> bool {
    with_state(|s| {
        if !s.enabled || Window::current().ok() != Some(w.win) {
            return false;
        }
        let Ok(mode) = nvim::mode() else { return false };
        if !s.config.modes.contains(&mode) || !allowed(&s.config, w.buf) {
            return false;
        }
        s.selection = match mode.as_str() {
            "v" | "V" | "\x16" => match selected_rows(&mode) {
                Ok(rows) => Selection::Rows(rows),
                Err(_) => return false,
            },
            _ => Selection::All,
        };
        true
    })
    .unwrap_or(false)
}

/// Overlay the glyphs on `row` (0-based), for this redraw only.
fn on_line(_: Window, buf: Buffer, row: i64) {
    let _ = with_state(|s| -> Result<()> {
        let span = match &s.selection {
            Selection::All => Span::WHOLE,
            Selection::Rows(rows) => match rows.get(&row) {
                Some(span) => *span,
                None => return Ok(()),
            },
        };
        let Some(line) = buf.get_lines(row, row + 1)?.into_iter().next() else { return Ok(()) };
        let fileformat: String = buf.get_option("fileformat").unwrap_or_default();
        for (col, glyph) in marks::marks(&line, span, &fileformat, &s.config.glyphs) {
            let opts = ExtmarkOpts {
                virt_text: Some(Line::from_spans([TextSpan::hl(glyph, HL)])),
                virt_text_pos: Some(VirtTextPos::Overlay),
                hl_mode: Some(HlMode::Combine),
                ephemeral: true,
                ..Default::default()
            };
            s.ns.set_extmark(buf, row, col as i64, &opts)?;
        }
        Ok(())
    });
}

/// Not a buffer to decorate: an ignored type, or binary.
fn allowed(config: &Config, buf: Buffer) -> bool {
    let opt = |name| buf.get_option::<String>(name).unwrap_or_default();
    !config.ignore_buftypes.contains(&opt("buftype"))
        && !config.ignore_filetypes.contains(&opt("filetype"))
        && !buf.get_option::<bool>("binary").unwrap_or(false)
}

/// The visual selection, row by row: `getregionpos()` from `v` to the cursor.
fn selected_rows(mode: &str) -> Result<HashMap<i64, Span>> {
    let start: Value = lua::call_fn("getpos", ("v",))?;
    let end: Value = lua::call_fn("getpos", (".",))?;
    let opts = lua::table()?;
    opts.set("type", mode)?;
    opts.set("eol", true)?;
    // Each region: {{buf, lnum, col, off}, {buf, lnum, col, off}}, 1-based.
    let regions: Vec<Vec<Vec<i64>>> = lua::call_fn("getregionpos", (start, end, opts))?;
    let mut rows = HashMap::new();
    for region in regions {
        let (Some(from), Some(to)) = (region.first(), region.get(1)) else { continue };
        let (Some(&lnum), Some(&c1), Some(&c2)) = (from.get(1), from.get(2), to.get(2)) else { continue };
        let col = |c: i64| (c.max(1) - 1) as usize;
        rows.insert(lnum - 1, Span { start: col(c1), end: col(c2) });
    }
    Ok(rows)
}

/// Show an error from a callback, where there is no caller to return it to.
fn report(res: Result<()>) {
    if let Err(e) = res {
        let opts = NotifyOptions { title: Some("Whitespace".into()), level: Level::Error, ..Default::default() };
        if notify(e.to_string(), opts).is_err() {
            eprintln!("AbstractWhiteSpace: {e}");
        }
    }
}
