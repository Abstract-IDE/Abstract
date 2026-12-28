//! `:AbstractSession`, saving on the way out and `require("session")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::lua::{Level, notify_titled};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::config::Config;
use crate::session;

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Register `:AbstractSession` and `require("session")`, and save when
/// Neovim quits. Called again, the new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

type Run = fn() -> Result<()>;

const COMMANDS: &[(&str, Run)] = &[
    ("pick", session::pick),
    ("here", session::load_here),
    ("last", session::load_last),
    ("save", session::save),
    ("delete", session::delete),
    ("delete_here", session::delete_here),
    ("actions", session::actions),
];

fn try_setup() -> Result<()> {
    let group = nvim::augroup("AbstractSession")?;
    nvim::autocmd(&["VimLeavePre"], None, Some(group), |_| report(session::autosave()))?;
    let choices: Vec<String> = COMMANDS.iter().map(|(name, _)| name.to_string()).collect();
    nvim::user_command(
        "AbstractSession",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some(format!("AbstractSession {}", choices.join(" | "))),
            choices,
            ..Default::default()
        },
        |args| {
            let name = args.args.trim();
            let run = COMMANDS.iter().find(|(n, _)| *n == name || name.is_empty());
            report(match run {
                Some((_, run)) => run(),
                None => Err(Error::invalid(format!("unknown command \"{name}\""))),
            })
        },
    )?;
    export_api()
}

/// Make the plugin available as `require("session")`.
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
    loaded.set("session", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Session");
    }
}
