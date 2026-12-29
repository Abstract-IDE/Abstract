//! `:AbstractHover` and `require("hover")`.

use std::cell::RefCell;

use mlua::Table;
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::config::Config;
use crate::popup::{close, enter, is_open, report, show, step};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Register `:AbstractHover` and `require("hover")`. Called again, the new
/// config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

type Run = fn() -> Result<()>;

const COMMANDS: &[(&str, Run)] = &[
    ("show", show),
    ("next", || step(1)),
    ("prev", || step(-1)),
    ("enter", enter),
    ("close", || {
        close();
        Ok(())
    }),
];

fn try_setup() -> Result<()> {
    nvim::user_command(
        "AbstractHover",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some("AbstractHover show | next | prev | enter | close".into()),
            choices: COMMANDS.iter().map(|(name, _)| name.to_string()).collect(),
            ..Default::default()
        },
        |args| {
            let name = args.args.trim();
            // Without one, the first: show.
            report(match COMMANDS.iter().find(|(n, _)| *n == name || name.is_empty()) {
                Some((_, run)) => run(),
                None => Err(Error::invalid(format!("unknown command \"{name}\""))),
            })
        },
    )?;
    export_api()
}

/// Make the plugin available as `require("hover")`.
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
    api.set("is_open", l.create_function(|_, ()| Ok(is_open()))?)?;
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
    loaded.set("hover", api)?;
    Ok(())
}
