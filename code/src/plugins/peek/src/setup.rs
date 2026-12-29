//! `:AbstractPeek` and `require("peek")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::lua::{Level, notify_titled};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::config::Config;
use crate::lsp::{Kind, peek};
use crate::window::close_all;

const CLOSE: &str = "close";

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Register `:AbstractPeek` and `require("peek")`. Called again, the new
/// config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

pub fn inform(msg: &str) {
    let _ = notify_titled(msg, Level::Info, "Peek");
}

pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Peek");
    }
}

fn try_setup() -> Result<()> {
    nvim::user_command(
        "AbstractPeek",
        &CommandOpts {
            nargs: Some("1"),
            desc: Some("AbstractPeek definition | type_definition | implementation | …".into()),
            choices: Kind::ALL.iter().map(|k| k.name()).chain([CLOSE]).map(String::from).collect(),
            ..Default::default()
        },
        |args| {
            let name = args.args.trim();
            match Kind::ALL.into_iter().find(|k| k.name() == name) {
                Some(kind) => report(peek(kind)),
                None if name == CLOSE => close_all(),
                None => report(Err(Error::invalid(format!("unknown command \"{name}\"")))),
            }
        },
    )?;
    export_api()
}

/// Make the plugin available as `require("peek")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    for kind in Kind::ALL {
        api.set(
            kind.name(),
            l.create_function(move |_, ()| {
                report(peek(kind));
                Ok(())
            })?,
        )?;
    }
    api.set(
        CLOSE,
        l.create_function(|_, ()| {
            close_all();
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
    loaded.set("peek", api)?;
    Ok(())
}
