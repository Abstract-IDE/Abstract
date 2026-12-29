//! `:AbstractMessages` and `require("messages")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::highlight::{self, Highlight};
use wl_nvim::lua::{Level, notify_titled};
use wl_nvim::{option, vimscript};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Result, lua};

use crate::config::Config;
use crate::{cmdline, search, ui2};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Take over the messages and the command line, and register
/// `:AbstractMessages` and `require("messages")`. Called again, the new
/// config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

fn try_setup() -> Result<()> {
    define_groups();
    let group = nvim::augroup("AbstractMessages")?;
    nvim::autocmd(&["ColorScheme"], None, Some(group), |_| define_groups())?;
    nvim::autocmd(&["CursorMoved", "InsertEnter", "WinEnter", "CmdlineLeave"], None, Some(group), |args| {
        // The command that was typed runs after this.
        let check = search::check;
        match args.event.as_str() {
            "CmdlineLeave" => drop(wl_nvim::lua::schedule(check)),
            "InsertEnter" => search::clear(),
            _ => check(),
        }
    })?;
    nvim::user_command(
        "AbstractMessages",
        &CommandOpts { desc: Some("AbstractMessages: everything said so far".into()), ..Default::default() },
        |_| report(show()),
    )?;
    export_api()?;
    if ui2::has_screen()? {
        enable();
    } else {
        // A screen attached later; without one, Neovim prints.
        nvim::autocmd_once(&["UIEnter"], None, Some(group), |_| enable())?;
    }
    Ok(())
}

/// A Neovim that can't keeps its own message UI, which needs a row to
/// itself.
fn enable() {
    if let Err(e) = ui2::enable() {
        let _ = option::set("cmdheight", ui2::cmdheight().max(1));
        let _ = notify_titled(&format!("Neovim shows its messages itself: {e}"), Level::Warn, "Messages");
    }
}

fn define_groups() {
    for (name, to) in [
        (cmdline::HL, "DiagnosticSignInfo"),
        (cmdline::HL_SEARCH, "DiagnosticSignWarn"),
        (search::HL, "DiagnosticVirtualTextInfo"),
    ] {
        let _ = highlight::set(name, &Highlight { default: true, ..Highlight::link(to) });
    }
}

fn show() -> Result<()> {
    Ok(vimscript::command("messages")?)
}

/// Make the plugin available as `require("messages")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    api.set(
        "show",
        l.create_function(|_, ()| {
            report(show());
            Ok(())
        })?,
    )?;
    api.set(
        "setup",
        l.create_function(|_, opts: Option<Table>| {
            let mut new = config();
            if let Some(opts) = opts {
                new.apply(&opts);
            }
            setup(new);
            Ok(())
        })?,
    )?;
    // For completion plugins that draw on it.
    api.set(
        "cmdline",
        l.create_function(|l, ()| {
            let Some((buf, _, row)) = ui2::cmdline() else { return Ok(None) };
            let t = l.create_table()?;
            t.set("buf", buf.id())?;
            t.set("row", row)?;
            Ok(Some(t))
        })?,
    )?;
    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("messages", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Messages");
    }
}
