//! `:AbstractCodeAction`, `require("codeaction")`, and the previews.

use std::cell::{Cell, RefCell};

use mlua::{Function, Table, Value};
use wl_nvim::lua::{Level, notify_titled, vim_fn};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Result, lua};

use crate::config::Config;
use crate::preview::Previews;

/// The `kind` Neovim gives `vim.ui.select` with its code actions.
const KIND: &str = "codeaction";

thread_local! {
    static CONFIG: Cell<Config> = Cell::new(Config::default());
    /// `vim.ui.select` with the previews. Another one there: someone
    /// replaced it since.
    static SELECT: RefCell<Option<Function>> = const { RefCell::new(None) };
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.get()
}

/// Give code actions their previews, and register `:AbstractCodeAction` and
/// `require("codeaction")`. To be called once `vim.ui.select` is what it
/// will be. Called again, the new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.set(config);
    report(try_setup());
}

/// List the code actions at the cursor, or for the selection.
pub fn code_action() -> Result<()> {
    Ok(vim_fn("lsp.buf.code_action")?.call(())?)
}

fn try_setup() -> Result<()> {
    wrap_select()?;
    nvim::user_command(
        "AbstractCodeAction",
        &CommandOpts { desc: Some("Code actions at the cursor".into()), ..Default::default() },
        |_| report(code_action()),
    )?;
    export_api()
}

/// Have `vim.ui.select` called with a `preview_item` for code actions.
fn wrap_select() -> Result<()> {
    let ui: Table = lua::vim()?.get("ui")?;
    let select: Function = ui.get("select")?;
    if SELECT.with(|s| s.borrow().as_ref() == Some(&select)) {
        return Ok(());
    }
    let wrapped = lua::lua()?.create_function(move |l, (items, opts, on_choice): (Value, Option<Table>, Value)| {
        if let Some(opts) = &opts
            && opts.get::<Option<String>>("kind")?.as_deref() == Some(KIND)
            && opts.get::<Value>("preview_item")? == Value::Nil
        {
            let previews = Previews::new(config());
            let preview =
                l.create_function(move |l, item: Table| previews.of(l, &item).map_err(mlua::Error::external))?;
            opts.set("preview_item", preview)?;
        }
        select.call::<()>((items, opts, on_choice))
    })?;
    ui.set("select", &wrapped)?;
    SELECT.with(|s| *s.borrow_mut() = Some(wrapped));
    Ok(())
}

/// Make the plugin available as `require("codeaction")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    api.set(
        "code_action",
        l.create_function(|_, ()| {
            report(code_action());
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
    loaded.set("codeaction", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Code action");
    }
}
