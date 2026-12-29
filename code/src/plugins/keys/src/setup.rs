//! The events, `:AbstractKeys` and `require("keys")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::highlight::{self, Highlight};
use wl_nvim::lua::{Level, notify_titled};
use wl_nvim::{Augroup, Autocmd};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Result, lua};

use crate::config::Config;
use crate::session::{self, Show, show};
use crate::triggers::refresh_soon;
use crate::{popup, spec};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Show the keys that can follow, and register `:AbstractKeys` and
/// `require("keys")`. Called again, the new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Keys");
    }
}

fn try_setup() -> Result<()> {
    define_highlights()?;
    let group = Augroup::create("AbstractKeys", true)?;
    Autocmd::new(["ColorScheme"]).group(group).create(|_| report(define_highlights()))?;
    // Where a buffer gets its mappings, or the mode they are for begins.
    Autocmd::new([
        "VimEnter",
        "BufEnter",
        "FileType",
        "LspAttach",
        "LspDetach",
        "TermOpen",
        "InsertEnter",
        "CmdlineEnter",
    ])
    .group(group)
    .create(|_| refresh_soon())?;
    Autocmd::new(["ModeChanged"]).pattern("*:no*").group(group).create(|_| report(session::pending()))?;
    nvim::user_command(
        "AbstractKeys",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some("The keys that can follow a prefix (all without one)".into()),
            ..Default::default()
        },
        |args| report(show(Show { keys: args.args.trim().into(), local: false })),
    )?;
    export_api()?;
    refresh_soon();
    Ok(())
}

fn define_highlights() -> Result<()> {
    for (group, to) in [
        (popup::KEY, "Function"),
        (popup::ARROW, "Comment"),
        (popup::DESC, "Identifier"),
        (popup::GROUP, "Keyword"),
        (popup::VALUE, "Comment"),
    ] {
        highlight::set(group, &Highlight { default: true, ..Highlight::link(to) })?;
    }
    Ok(())
}

/// Make the plugin available as `require("keys")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    api.set(
        "add",
        l.create_function(|_, list: Table| {
            report(spec::add(&list));
            refresh_soon();
            Ok(())
        })?,
    )?;
    api.set(
        "show",
        l.create_function(|_, opts: Option<Table>| {
            let get = |name: &str| opts.as_ref().and_then(|o| o.get::<mlua::Value>(name).ok());
            let keys = get("keys").and_then(|k| k.as_string().map(|s| s.to_string_lossy().to_string()));
            let local = get("buffer").is_some_and(|b| b.as_boolean() == Some(true));
            report(show(Show { keys: keys.unwrap_or_default(), local }));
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
    loaded.set("keys", api)?;
    Ok(())
}
