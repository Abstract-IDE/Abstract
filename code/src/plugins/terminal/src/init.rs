use std::path::{Path, PathBuf};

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
            nargs: Some("+"),
            desc: Some("AbstractTerminal: toggle [dir] | new [dir] | next | prev | close".into()),
            complete: Some("dir".into()),
            ..Default::default()
        },
        |args| report(run(args.args.trim())),
    )?;

    export_api()
}

/// `:AbstractTerminal <cmd> [dir]`: `toggle` and `new` start a new shell in
/// `dir` (Neovim's working directory without one).
fn run(args: &str) -> Result<()> {
    let (cmd, dir) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let dir = dir.trim();
    let cwd = (!dir.is_empty()).then(|| expand(dir));
    let cwd = cwd.as_deref();
    match cmd {
        "toggle" => terminal::toggle(cwd),
        "new" => terminal::new(cwd),
        "next" => terminal::next(),
        "prev" => terminal::prev(),
        "close" => terminal::close(),
        other => Err(Error::invalid(format!("unknown command \"{other}\""))),
    }
}

/// `dir` as typed (`~`, `%:h`, `$VAR`…) as a path.
fn expand(dir: &str) -> PathBuf {
    PathBuf::from(wl_nvim::vimscript::call::<String>("expand", (dir,)).unwrap_or_else(|_| dir.to_string()))
}

/// `{ cwd = "…" }` from Lua, as a path.
fn cwd_opt(opts: Option<Table>) -> Option<PathBuf> {
    opts.and_then(|t| t.get::<String>("cwd").ok()).filter(|d| !d.is_empty()).map(|d| expand(&d))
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

    // `toggle` and `new` take `{ cwd = "…" }`: where a new shell starts.
    type Open = fn(Option<&Path>) -> Result<()>;
    let opens: [(&str, Open); 2] = [("toggle", terminal::toggle), ("new", terminal::new)];
    for (name, open) in opens {
        api.set(
            name,
            l.create_function(move |_, opts: Option<Table>| {
                report(open(cwd_opt(opts).as_deref()));
                Ok(())
            })?,
        )?;
    }

    let actions: [(&str, Action); 3] = [("next", terminal::next), ("prev", terminal::prev), ("close", terminal::close)];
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
