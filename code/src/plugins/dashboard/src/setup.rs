//! Installing the plugin: highlights, the startup trigger, `:AbstractDashboard`
//! and `require("dashboard")`.

use mlua::Table;
use wl_nvim::{Buffer, vimscript};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Result, lua};

use crate::config::Config;
use crate::dashboard::{self, report, with_state};
use crate::hl;

/// Install the dashboard with `config`; with `on_startup`, it shows when
/// Neovim starts without anything to edit. Called again, the new config
/// replaces the old (for dashboards opened after).
pub fn setup(config: Config) {
    report(try_setup(config));
}

/// The config in use (the default before [`setup`]).
pub fn config() -> Config {
    with_state(|s| s.config.clone()).unwrap_or_default()
}

/// Show the dashboard in the current window.
pub fn open() -> Result<()> {
    dashboard::open()
}

fn try_setup(config: Config) -> Result<()> {
    dashboard::init_state(config);
    hl::define()?;

    let group = nvim::augroup("AbstractDashboard")?;
    nvim::autocmd(&["ColorScheme"], None, Some(group), |_| {
        let _ = hl::define();
    })?;
    nvim::autocmd(&["VimResized", "WinResized"], None, Some(group), |_| report(dashboard::render()))?;
    nvim::autocmd_once(&["StdinReadPre"], None, Some(group), |_| {
        with_state(|s| s.stdin = true);
    })?;
    // UIEnter, not VimEnter: a headless Neovim has nothing to show it on.
    nvim::autocmd_once(&["UIEnter"], None, Some(group), |_| {
        if starting_blank() {
            report(dashboard::open());
        }
    })?;

    nvim::user_command(
        "AbstractDashboard",
        &CommandOpts { desc: Some("Open Abstract's dashboard".into()), ..Default::default() },
        |_| report(dashboard::open()),
    )?;
    export_api()
}

/// Neovim started with nothing to edit: no file arguments, nothing on
/// stdin, and still its empty startup buffer.
fn starting_blank() -> bool {
    let wanted = with_state(|s| s.config.on_startup && !s.stdin).unwrap_or(false);
    wanted
        && vimscript::call::<i64>("argc", ()).is_ok_and(|n| n == 0)
        && dashboard::is_blank(Buffer::current())
}

/// Make the plugin available as `require("dashboard")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    api.set(
        "open",
        l.create_function(|_, ()| {
            report(dashboard::open());
            Ok(())
        })?,
    )?;
    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("dashboard", api)?;
    Ok(())
}
