//! `:AbstractGrapple`, remembering cursors and `require("grapple")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::lua::{Level, notify_titled};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::config::Config;
use crate::{files, list};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Register `:AbstractGrapple` and `require("grapple")`. Called again, the
/// new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    files::forget();
    report(try_setup());
}

type Run = fn() -> Result<()>;

const COMMANDS: &[(&str, Run)] = &[
    ("tags", list::toggle_tags),
    ("toggle", files::toggle),
    ("next", || files::cycle(true)),
    ("prev", || files::cycle(false)),
    ("scopes", list::toggle_scopes),
    ("loaded", list::loaded),
];

fn try_setup() -> Result<()> {
    let group = nvim::augroup("AbstractGrapple")?;
    nvim::autocmd(&["BufLeave", "VimLeavePre"], None, Some(group), |args| report(files::remember(args.buf)))?;
    nvim::autocmd(&["DirChanged", "FocusGained"], None, Some(group), |_| files::forget())?;
    let choices: Vec<String> = COMMANDS.iter().map(|(name, _)| name.to_string()).collect();
    nvim::user_command(
        "AbstractGrapple",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some(format!("AbstractGrapple {} | {{number}}", choices.join(" | "))),
            choices,
            ..Default::default()
        },
        |args| {
            let name = args.args.trim();
            let run = COMMANDS.iter().find(|(n, _)| *n == name || name.is_empty());
            report(match (run, name.parse()) {
                (Some((_, run)), _) => run(),
                (None, Ok(n)) => files::select(n),
                _ => Err(Error::invalid(format!("unknown command \"{name}\""))),
            })
        },
    )?;
    export_api()
}

/// Make the plugin available as `require("grapple")`.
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
        "select",
        l.create_function(|_, n: usize| {
            report(files::select(n));
            Ok(())
        })?,
    )?;
    api.set("status", l.create_function(|_, path: String| Ok(files::status(&path)))?)?;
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
    loaded.set("grapple", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Grapple");
    }
}
