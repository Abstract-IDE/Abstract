//! `'tabline'`, `:AbstractTabRename` and `require("tabline")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::highlight::{self, Highlight};
use wl_nvim::lua::{Level, notify_titled};
use wl_nvim::{TabPage, Window, editor, option, vimscript};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Result, lua};

use crate::config::Config;
use crate::render::render;
use crate::{line, names};

const TABLINE: &str = "%!v:lua.require'tabline'.render()";

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Install the tab line, `:AbstractTabRename` and `require("tabline")`.
/// Called again, the new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

fn try_setup() -> Result<()> {
    define_highlights()?;
    let group = nvim::augroup("AbstractTabline")?;
    // Colorschemes clear it; put ours back.
    nvim::autocmd(&["ColorScheme"], None, Some(group), |_| {
        let _ = define_highlights();
    })?;
    // What it says changes without Neovim drawing it again: a buffer's name,
    // and its filetype, set after it is shown (a sidebar's).
    nvim::autocmd(&["BufFilePost", "FileType", "BufWinEnter"], None, Some(group), |_| redraw())?;
    nvim::autocmd(&["SessionLoadPre"], None, Some(group), |_| report(names::clear().map_err(Into::into)))?;
    nvim::autocmd(&["SessionLoadPost"], None, Some(group), |_| report(names::load().map_err(Into::into)))?;
    let opts =
        CommandOpts { nargs: Some("?"), desc: Some("Name the tab (asks without a name)".into()), ..Default::default() };
    nvim::user_command("AbstractTabRename", &opts, |args| {
        let name = args.args.trim();
        report(names::rename((!name.is_empty()).then_some(name)));
    })?;
    export_api()?;
    option::set("tabline", TABLINE)?;
    Ok(())
}

/// The other groups are Neovim's own.
fn define_highlights() -> Result<()> {
    Ok(highlight::set(line::CURRENT_WINDOW, &Highlight { default: true, ..Highlight::link("Title") })?)
}

fn redraw() {
    if TabPage::count() > 1 && !editor::exiting() {
        let _ = vimscript::command("redrawtabline");
    }
}

/// Make the plugin available as `require("tabline")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    api.set("render", l.create_function(|_, ()| Ok(render()))?)?;
    api.set(
        "rename",
        l.create_function(|_, name: Option<String>| {
            report(names::rename(name.as_deref()));
            Ok(())
        })?,
    )?;
    // Not for use: what a click on a window's name calls.
    api.set(
        "click",
        l.create_function(|_, (win, _clicks, button): (i64, i64, String)| {
            let win = Window::from_id(win);
            if button == "l" && win.is_valid() {
                report(win.focus().map_err(Into::into));
            }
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
    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("tabline", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Tab line");
    }
}
