//! `:AbstractHop`, the highlight groups and `require("hop")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::highlight::{self, Highlight};
use wl_nvim::lua::{Level, notify_titled};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Result, lua};

use crate::config::Config;
use crate::jump::{self, words};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Register `:AbstractHop` and `require("hop")`. Called again, the new
/// config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

fn try_setup() -> Result<()> {
    define_highlights()?;
    // Colorschemes clear them; put ours back.
    let group = nvim::augroup("AbstractHop")?;
    nvim::autocmd(&["ColorScheme"], None, Some(group), |_| {
        let _ = define_highlights();
    })?;
    let opts = CommandOpts { desc: Some("Jump to a word on the screen".into()), ..Default::default() };
    nvim::user_command("AbstractHop", &opts, |_| report(words()))?;
    export_api()
}

/// Unless the colorscheme has them.
fn define_highlights() -> Result<()> {
    let group = |fg, ctermfg, bold| Highlight { default: true, ctermfg: Some(ctermfg), bold, ..Highlight::fg(fg) };
    highlight::set(jump::KEY, &group(0xff007c, 198, true))?;
    highlight::set(jump::FIRST, &group(0x00dfff, 45, true))?;
    highlight::set(jump::REST, &group(0x2b8db3, 33, false))?;
    highlight::set(jump::DIM, &group(0x666666, 242, false))?;
    Ok(())
}

/// Make the plugin available as `require("hop")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    api.set(
        "words",
        l.create_function(|_, ()| {
            report(words());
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
    loaded.set("hop", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Hop");
    }
}
