//! `:AbstractSchemas` and `require("schemas")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::lua::{Level, notify_titled};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::catalog;
use crate::config::Config;
use crate::store::{self, info, schemas, update};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Register `:AbstractSchemas` and `require("schemas")`. Called again, the
/// new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    store::reset();
    report(try_setup());
}

fn say(msg: &str, level: Level) {
    let _ = notify_titled(msg, level, "Schemas");
}

pub fn inform(msg: &str) {
    say(msg, Level::Info);
}

pub fn warn(msg: &str) {
    say(msg, Level::Warn);
}

pub fn report(res: Result<()>) {
    if let Err(e) = res {
        say(&e.to_string(), Level::Error);
    }
}

type Run = fn() -> Result<()>;

const COMMANDS: &[(&str, Run)] = &[("info", info), ("update", update)];

fn try_setup() -> Result<()> {
    nvim::user_command(
        "AbstractSchemas",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some("AbstractSchemas info | update".into()),
            choices: COMMANDS.iter().map(|(name, _)| name.to_string()).collect(),
            ..Default::default()
        },
        |args| {
            let name = args.args.trim();
            // Without one, the first: info.
            report(match COMMANDS.iter().find(|(n, _)| *n == name || name.is_empty()) {
                Some((_, run)) => run(),
                None => Err(Error::invalid(format!("unknown command \"{name}\""))),
            })
        },
    )?;
    export_api()
}

/// Make the plugin available as `require("schemas")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    // `settings.json.schemas`: a list.
    api.set(
        "json",
        l.create_function(|l, ()| {
            let list = l.create_table()?;
            for schema in schemas() {
                let entry = l.create_table()?;
                entry.set("name", schema.name)?;
                entry.set("url", schema.url)?;
                if !schema.file_match.is_empty() {
                    entry.set("fileMatch", schema.file_match)?;
                }
                list.push(entry)?;
            }
            Ok(list)
        })?,
    )?;
    // `settings.yaml.schemas`: files by URL.
    api.set("yaml", l.create_function(|l, ()| l.create_table_from(catalog::by_url(schemas())))?)?;
    api.set(
        "update",
        l.create_function(|_, ()| {
            report(update());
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
    loaded.set("schemas", api)?;
    Ok(())
}
