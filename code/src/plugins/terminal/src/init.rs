use mlua::Table;
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::config::Config;
use crate::state;
use crate::terminal::{self, report};

/// A `:AbstractTerminal` action, as exposed to Lua.
type Action = fn() -> Result<()>;

// -----------------------------------------------------------------------------
// Setup & Initialization
// -----------------------------------------------------------------------------

/// Install `:AbstractTerminal` and `require("terminal")` with `config`.
/// ab-nui must already be initialised (`wp_ui::init`). Calling it again
/// applies the new config to terminals opened afterwards.
pub fn setup(config: Config) {
    report(try_setup(config));
}

/// The config in use (the default before [`setup`]).
pub fn config() -> Config {
    state::with_state(|s| Ok(s.config.clone())).unwrap_or_default()
}

fn try_setup(config: Config) -> Result<()> {
    if let Some(key) = &config.toggle_key {
        map_toggle(key)?;
    }
    state::install(config);

    nvim::user_command(
        "AbstractTerminal",
        &CommandOpts {
            nargs: Some("1"),
            desc: Some("AbstractTerminal: toggle | new | next | prev | close".into()),
            ..Default::default()
        },
        |args| report(run(args.args.trim())),
    )?;

    export_api()
}

/// `:AbstractTerminal <cmd>`.
fn run(cmd: &str) -> Result<()> {
    match cmd {
        "toggle" => terminal::toggle(),
        "new" => terminal::new_terminal(),
        "next" => terminal::cycle(1, true),
        "prev" => terminal::cycle(-1, true),
        "close" => terminal::close(),
        other => Err(Error::invalid(format!("unknown command \"{other}\""))),
    }
}

/// Bind the configured toggle key in normal, insert and terminal mode.
fn map_toggle(key: &str) -> Result<()> {
    terminal::map_toggle_key(key)
}

/// Make the plugin available as `require("terminal")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;

    api.set(
        "setup",
        l.create_function(|_, opts: Option<Table>| {
            let mut config = config();
            if let Some(opts) = &opts {
                config.apply(opts);
            }
            setup(config);
            Ok(())
        })?,
    )?;

    let actions: [(&str, Action); 5] = [
        ("toggle", terminal::toggle),
        ("new", terminal::new_terminal),
        ("next", || terminal::cycle(1, true)),
        ("prev", || terminal::cycle(-1, true)),
        ("close", terminal::close),
    ];
    for (name, action) in actions {
        api.set(
            name,
            l.create_function(move |_, ()| {
                report(action());
                Ok(())
            })?,
        )?;
    }

    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("terminal", api)?;
    Ok(())
}
