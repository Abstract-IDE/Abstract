//! Window: maximize the current window, and put it back as it was.
//!
//! - `:AbstractWindow toggle-win-max` — maximize the current window, or
//!   restore its size if it is the one maximized
//! - `require("window").maximize()` — the same, from Lua
//!
//! Replaces abstract-plugs.nvim's `window` module.

use std::cell::Cell;

use mlua::Table;
use wp_ui::nvim::{self, CommandOpts, Window};
use wp_ui::view::{Level, NotifyOptions, notify};
use wp_ui::{Error, Result, lua};

/// The window last maximized, and the size to give back to it.
#[derive(Clone, Copy)]
struct Saved {
    win: Window,
    width: i64,
    height: i64,
}

thread_local! {
    static SAVED: Cell<Option<Saved>> = const { Cell::new(None) };
}

// ============================================================================
// Public API
// ============================================================================

/// Register `:AbstractWindow` and `require("window")`.
pub fn setup() {
    report(try_setup());
}

/// Maximize the current window, or restore it if it is the one maximized.
pub fn toggle_maximize() -> Result<()> {
    let win = Window::current()?;
    match SAVED.get() {
        Some(saved) if saved.win == win => {
            SAVED.set(None);
            win.set_height(saved.height)?;
            win.set_width(saved.width)?;
        },
        _ => {
            SAVED.set(Some(Saved { win, width: win.width()?, height: win.height()? }));
            lua::cmd("silent! wincmd _")?;
            lua::cmd("silent! wincmd |")?;
        },
    }
    Ok(())
}

// ============================================================================
// Setup
// ============================================================================

fn try_setup() -> Result<()> {
    nvim::user_command(
        "AbstractWindow",
        &CommandOpts {
            nargs: Some("1"),
            desc: Some("AbstractWindow: toggle-win-max".into()),
            choices: vec!["toggle-win-max".into()],
            ..Default::default()
        },
        |args| report(run(args.args.trim())),
    )?;
    export_api()
}

/// `:AbstractWindow <cmd>`.
fn run(cmd: &str) -> Result<()> {
    match cmd {
        "toggle-win-max" => toggle_maximize(),
        other => Err(Error::invalid(format!("unknown command \"{other}\""))),
    }
}

/// Make the plugin available as `require("window")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    api.set(
        "maximize",
        l.create_function(|_, ()| {
            report(toggle_maximize());
            Ok(())
        })?,
    )?;

    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("window", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
fn report(res: Result<()>) {
    if let Err(e) = res {
        let opts = NotifyOptions { title: Some("Window".into()), level: Level::Error, ..Default::default() };
        if notify(e.to_string(), opts).is_err() {
            eprintln!("AbstractWindow: {e}");
        }
    }
}
