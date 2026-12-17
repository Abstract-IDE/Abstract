//! Whitespace: show spaces, tabs, no-break spaces and line ends — by default
//! only inside the visual selection, the way VS Code does.
//!
//! Nothing is stored in the buffer: a decoration provider overlays the glyphs
//! while Neovim redraws, so they follow the selection as it moves and cost
//! nothing off screen. It runs on every redraw, so it calls Neovim through
//! neovim-rs (the C API), not through Lua. Leading and trailing spaces get their own glyphs, and
//! the line end follows `fileformat`. Drawn with `AbstractWhitespace` (linked
//! to `Whitespace`).
//!
//! - `:AbstractWhiteSpace toggle | enable | disable`
//! - `require("whitespace").toggle()` / `.enable()` / `.disable()`
//! - [`setup`] with a [`Config`]; from Lua, `require("whitespace").setup({
//!   modes, glyphs, ignore_filetypes, ignore_buftypes })` applies the table
//!   over the current config
//!
//! Inspired by mcauley-penney/visual-whitespace.nvim. Replaces
//! abstract-plugs.nvim's `whitespace` module.

mod config;
mod marks;

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;

use mlua::Table;
use wl_nvim::{
    Buffer, Chunk, DecorationProvider, DrawRange, DrawWin, Extmark, HlMode, Namespace, VirtTextPos, Window, editor, vimscript,
};
use wp_ui::nvim::{self, CommandOpts};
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
    Rows(HashMap<usize, Span>),
}

struct State {
    config: Config,
    enabled: bool,
    ns: Namespace,
    /// Set by `on_win` for the current window, read by `on_range`.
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
/// `require("whitespace")` with `config`. Called again, the new config
/// replaces the old.
pub fn setup(config: Config) {
    report(try_setup(config));
}

/// The config in use (the default before [`setup`]).
pub fn config() -> Config {
    with_state(|s| s.config.clone()).unwrap_or_default()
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
    vimscript::command("redraw!")?;
    let msg = format!("Whitespace {}", if enabled { "enabled" } else { "disabled" });
    notify(msg, NotifyOptions { title: Some("Whitespace".into()), ..Default::default() })?;
    Ok(())
}

// ============================================================================
// Setup
// ============================================================================

fn try_setup(config: Config) -> Result<()> {
    let ns = Namespace::create("AbstractWsp");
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

    install_provider(ns)?;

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
        l.create_function(|_, opts: Option<Table>| {
            let mut config = config();
            if let Some(opts) = &opts {
                config.apply(opts);
            }
            setup(config);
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
//
// Runs on every redraw, so it calls Neovim through neovim-rs (the C API),
// not through Lua.

fn install_provider(ns: Namespace) -> Result<()> {
    Ok(DecorationProvider::new()
        .on_win(|w: DrawWin| on_win(w.win, w.buf))
        .on_range(on_range)
        .attach(ns)?)
}

/// Decide whether `win` is drawn, and what of it. Only the current window is.
fn on_win(win: Window, buf: Buffer) -> bool {
    with_state(|s| {
        if !s.enabled || Window::current() != win {
            return false;
        }
        let mode = editor::mode();
        if !s.config.modes.contains(&mode) || !allowed(&s.config, buf) {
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

/// Overlay the glyphs on the text in `range`, for this redraw only.
fn on_range(range: DrawRange) {
    let buf = range.buf;
    let _ = with_state(|s| -> wl_nvim::Result<()> {
        let fileformat: String = buf.option("fileformat").unwrap_or_default();
        for row in range.rows() {
            let span = match &s.selection {
                Selection::All => Span::WHOLE,
                Selection::Rows(rows) => match rows.get(&row) {
                    Some(span) => *span,
                    None => continue,
                },
            };
            let Some(line) = buf.line(row)? else { continue };
            for (col, glyph) in marks::marks(&line, span, &fileformat, &s.config.glyphs) {
                // The rest of the line comes in another range.
                if !range.contains(row, col) {
                    continue;
                }
                let mark = Extmark {
                    virt_text: vec![Chunk::new(glyph, Some(HL))],
                    virt_text_pos: VirtTextPos::Overlay,
                    hl_mode: Some(HlMode::Combine),
                    ephemeral: true,
                    ..Default::default()
                };
                buf.set_extmark(s.ns, row, col, &mark)?;
            }
        }
        Ok(())
    });
}

/// Not a buffer to decorate: an ignored type, or binary.
fn allowed(config: &Config, buf: Buffer) -> bool {
    let opt = |name| buf.option::<String>(name).unwrap_or_default();
    !config.ignore_buftypes.contains(&opt("buftype"))
        && !config.ignore_filetypes.contains(&opt("filetype"))
        && !buf.option::<bool>("binary").unwrap_or(false)
}

/// The visual selection, row by row: `getregionpos()` from `v` to the cursor.
fn selected_rows(mode: &str) -> wl_nvim::Result<HashMap<usize, Span>> {
    let start: Vec<i64> = vimscript::call("getpos", ("v",))?;
    let end: Vec<i64> = vimscript::call("getpos", (".",))?;
    let mut opts = wl_nvim::Dict::new();
    opts.insert("type", mode);
    opts.insert("eol", true);
    // Each region: {{buf, lnum, col, off}, {buf, lnum, col, off}}, 1-based.
    let regions: Vec<Vec<Vec<i64>>> = vimscript::call("getregionpos", (start, end, opts))?;
    let mut rows = HashMap::new();
    for region in regions {
        let (Some(from), Some(to)) = (region.first(), region.get(1)) else { continue };
        let (Some(&lnum), Some(&c1), Some(&c2)) = (from.get(1), from.get(2), to.get(2)) else { continue };
        let col = |c: i64| (c.max(1) - 1) as usize;
        rows.insert((lnum - 1) as usize, Span { start: col(c1), end: col(c2) });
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
