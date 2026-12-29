//! The keys, the highlight group and `require("surround")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::highlight::{self, Highlight};
use wl_nvim::keymap::{self, KeymapOpts, Mode};
use wl_nvim::lua::{Level, notify_titled};
use wp_ui::nvim;
use wp_ui::{Result, lua};

use crate::config::{Config, Keys};
use crate::ops::{self, Around};
use crate::rename;

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
    /// The keys mapped.
    static MAPPED: RefCell<Vec<(Mode, String)>> = const { RefCell::new(Vec::new()) };
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Map the keys, and register `require("surround")`. Called again, the new
/// config replaces the old.
pub fn setup(config: Config) {
    let keys = config.keys.clone();
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(autocmds().and_then(|()| map(&keys)).and_then(|()| export_api()));
}

fn autocmds() -> Result<()> {
    // Unless the colorscheme has it — and again after one, which clears it.
    let define = || highlight::set(ops::HIGHLIGHT, &Highlight { default: true, ..Highlight::link("Visual") });
    let group = nvim::augroup("AbstractSurround")?;
    nvim::autocmd(&["ColorScheme"], None, Some(group), move |_| {
        let _ = define();
    })?;
    nvim::autocmd(&["InsertEnter"], None, Some(group), |_| report(rename::remember()))?;
    nvim::autocmd(&["InsertLeave"], None, Some(group), |_| report(rename::follow()))?;
    Ok(define()?)
}

fn map(keys: &Keys) -> Result<()> {
    for (mode, lhs) in MAPPED.take() {
        // Unmapped meanwhile: nothing to do.
        let _ = keymap::del(mode, &lhs);
    }
    type Run = fn() -> Result<()>;
    let all: [(Mode, &str, &str, Run); 11] = [
        (Mode::Normal, &keys.add, "Surround {motion}", || ops::add(Around::Motion, false)),
        (Mode::Normal, &keys.add_line, "Surround the line", || ops::add(Around::Line, false)),
        (Mode::Normal, &keys.add_block, "Surround {motion}, on new lines", || ops::add(Around::Motion, true)),
        (Mode::Normal, &keys.add_line_block, "Surround the line, on new lines", || ops::add(Around::Line, true)),
        (Mode::Normal, &keys.delete, "Delete a surround", ops::delete),
        (Mode::Normal, &keys.change, "Change a surround", || ops::change(false)),
        (Mode::Normal, &keys.change_block, "Change a surround, on new lines", || ops::change(true)),
        (Mode::Visual, &keys.visual, "Surround the selection", || ops::add(Around::Selection, false)),
        (Mode::Visual, &keys.visual_block, "Surround the selection, on new lines", || {
            ops::add(Around::Selection, true)
        }),
        (Mode::Insert, &keys.insert, "Surround the cursor", || ops::insert(false)),
        (Mode::Insert, &keys.insert_block, "Surround the cursor, on new lines", || ops::insert(true)),
    ];
    for (mode, lhs, desc, run) in all {
        if lhs.is_empty() {
            continue;
        }
        let opts = KeymapOpts { silent: true, desc: Some(desc.into()), ..Default::default() };
        keymap::set_fn(mode, lhs, &opts, move || report(run()))?;
        MAPPED.with(|m| m.borrow_mut().push((mode, lhs.into())));
    }
    if !config().close_tags.is_empty() {
        let opts = KeymapOpts { silent: true, desc: Some("Close the tag".into()), ..Default::default() };
        keymap::set_expr(Mode::Insert, ">", &opts, ops::close_tag)?;
        MAPPED.with(|m| m.borrow_mut().push((Mode::Insert, ">".into())));
    }
    Ok(())
}

/// Make the plugin available as `require("surround")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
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
    loaded.set("surround", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Surround");
    }
}
