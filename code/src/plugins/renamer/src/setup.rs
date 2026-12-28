//! `:AbstractRename` and `require("renamer")`.

use std::cell::RefCell;

use mlua::Table;
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Result, lua};

use crate::config::Config;
use crate::rename::{rename, rename_to, report};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Register `:AbstractRename` and `require("renamer")`. Called again, the
/// new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

fn try_setup() -> Result<()> {
    nvim::user_command(
        "AbstractRename",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some("Rename the symbol under the cursor: AbstractRename [name]".into()),
            ..Default::default()
        },
        |args| report(run(Some(args.args.trim()))),
    )?;
    export_api()
}

/// Rename to `name`, or ask for one when there is none.
fn run(name: Option<&str>) -> Result<()> {
    match name.filter(|n| !n.is_empty()) {
        Some(name) => rename_to(name),
        None => rename(),
    }
}

/// Make the plugin available as `require("renamer")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    api.set(
        "rename",
        l.create_function(|_, name: Option<String>| {
            report(run(name.as_deref()));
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
    loaded.set("renamer", api)?;
    Ok(())
}
