//! `:AbstractHelpview` and `require("helpview")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::Namespace;
use wl_nvim::lua::{Level, notify_titled};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::config::Config;
use crate::draw::{self, is_enabled, set_enabled};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Style help pages, and register `:AbstractHelpview` and
/// `require("helpview")`. Called again, the new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    draw::define_groups();
    report(try_setup());
}

type Run = fn() -> Result<()>;

const COMMANDS: &[(&str, Run)] =
    &[("toggle", toggle), ("enable", || set_enabled(true)), ("disable", || set_enabled(false))];

/// Turn it on when off, off when on, and say which.
fn toggle() -> Result<()> {
    set_enabled(!is_enabled())?;
    Ok(notify_titled(if is_enabled() { "On" } else { "Off" }, Level::Info, "Helpview")?)
}

fn try_setup() -> Result<()> {
    let group = nvim::augroup("AbstractHelpview")?;
    nvim::autocmd(&["ColorScheme"], None, Some(group), |_| draw::define_groups())?;
    nvim::autocmd(&["BufWipeout", "BufDelete"], None, Some(group), |args| draw::forget(args.buf))?;
    draw::attach(Namespace::create("abstract_helpview"))?;
    nvim::user_command(
        "AbstractHelpview",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some("AbstractHelpview toggle | enable | disable".into()),
            choices: COMMANDS.iter().map(|(name, _)| name.to_string()).collect(),
            ..Default::default()
        },
        |args| {
            let name = args.args.trim();
            // Without one, the first: toggle.
            report(match COMMANDS.iter().find(|(n, _)| *n == name || name.is_empty()) {
                Some((_, run)) => run(),
                None => Err(Error::invalid(format!("unknown command \"{name}\""))),
            })
        },
    )?;
    export_api()
}

/// Make the plugin available as `require("helpview")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    for &(name, run) in COMMANDS {
        api.set(
            name,
            l.create_function(move |_, ()| {
                report(run());
                Ok(())
            })?,
        )?;
    }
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
    loaded.set("helpview", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Helpview");
    }
}
