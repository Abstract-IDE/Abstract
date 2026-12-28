//! `:AbstractAutopairs` and `require("autopairs")`.

use std::cell::{Cell, RefCell};

use mlua::Table;
use wl_nvim::lua::{Level, notify_titled};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::config::Config;
use crate::keys;

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    /// The keys mapped.
    static MAPPED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Map the keys, and register `:AbstractAutopairs` and
/// `require("autopairs")`. Called again, the new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(set_enabled(true).and_then(|()| try_setup()));
}

pub fn is_enabled() -> bool {
    ENABLED.get()
}

/// Turn the pairs on or off, everywhere.
pub fn set_enabled(on: bool) -> Result<()> {
    keys::unmap(&MAPPED.take());
    ENABLED.set(on);
    if on {
        MAPPED.set(keys::map(&config())?);
    }
    Ok(())
}

/// Turn them on when off, off when on, and say which.
pub fn toggle() -> Result<()> {
    set_enabled(!is_enabled())?;
    notify_titled(if is_enabled() { "On" } else { "Off" }, Level::Info, "Autopairs")?;
    Ok(())
}

fn try_setup() -> Result<()> {
    nvim::user_command(
        "AbstractAutopairs",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some("AbstractAutopairs toggle | enable | disable".into()),
            choices: vec!["toggle".into(), "enable".into(), "disable".into()],
            ..Default::default()
        },
        |args| {
            report(match args.args.trim() {
                "" | "toggle" => toggle(),
                "enable" => set_enabled(true),
                "disable" => set_enabled(false),
                other => Err(Error::invalid(format!("unknown command \"{other}\""))),
            })
        },
    )?;
    export_api()
}

/// Make the plugin available as `require("autopairs")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    type Run = fn() -> Result<()>;
    let fns: [(&str, Run); 3] =
        [("toggle", toggle), ("enable", || set_enabled(true)), ("disable", || set_enabled(false))];
    for (name, f) in fns {
        api.set(
            name,
            l.create_function(move |_, ()| {
                report(f());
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
    loaded.set("autopairs", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Autopairs");
    }
}
