//! The events, `:AbstractLists` and `require("lists")`.

use std::cell::RefCell;
use std::collections::HashMap;

use mlua::Table;
use wl_nvim::lua::{Level, notify_titled};
use wl_nvim::{Augroup, Autocmd, Buffer, Window, editor};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::config::Config;
use crate::sources::List;
use crate::{place, preview, quickfix, view};

/// Many changes are one.
const REFRESH_AFTER_MS: u64 = 100;
const PREVIEW_AFTER_MS: u64 = 40;
const FOLLOW_AFTER_MS: u64 = 60;
/// The language server is asked when the cursor rests.
const ASK_AFTER_MS: u64 = 250;
/// Without one, the text is parsed.
const PARSE_AFTER_MS: u64 = 400;

const CLOSE: &str = "close";

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
    static SOON: RefCell<HashMap<&'static str, u64>> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Register `:AbstractLists` and `require("lists")`, and follow the quickfix
/// windows. Called again, the new config replaces the old.
pub fn setup(config: Config) {
    view::set_preview(config.preview);
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

pub fn inform(msg: &str) {
    let _ = notify_titled(msg, Level::Info, "Lists");
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Lists");
    }
}

/// Run `f` when this wasn't called again (for `what`) for `ms`.
fn soon(what: &'static str, ms: u64, f: impl FnOnce() + 'static) {
    let nr = SOON.with_borrow_mut(|s| {
        let nr = s.entry(what).or_default();
        *nr += 1;
        *nr
    });
    let _ = wl_nvim::lua::defer(ms, move || {
        if !editor::exiting() && SOON.with_borrow(|s| s.get(what) == Some(&nr)) {
            f();
        }
    });
}

fn is_quickfix(win: Window) -> bool {
    CONFIG.with(|c| c.borrow().quickfix)
        && win.buffer().and_then(|b| b.buftype()).is_ok_and(|t| t == wl_nvim::Buftype::Quickfix)
}

fn moved() {
    let win = Window::current();
    if view::is_list(win) || is_quickfix(win) {
        if view::previews() {
            soon("preview", PREVIEW_AFTER_MS, move || {
                if Window::current() != win {
                    return;
                }
                report(if view::is_list(win) { view::show_place() } else { quickfix::show_place() });
            });
        }
    } else if view::any() {
        soon("follow", FOLLOW_AFTER_MS, view::follow);
        soon("ask", ASK_AFTER_MS, view::follow_lsp);
    }
}

fn try_setup() -> Result<()> {
    let group = Augroup::create("AbstractLists", true)?;
    let on = |events: &[&'static str]| Autocmd::new(events.to_vec()).group(group);
    on(&["CursorMoved"]).create(|_| moved())?;
    on(&["WinLeave"]).create(|_| {
        if preview::window().is_some() {
            let left = Window::current();
            // Not while it is left: Neovim would forget which window to come
            // back to.
            let _ = wl_nvim::lua::schedule(move || {
                if Window::current() != left {
                    preview::hide();
                }
            });
        }
    })?;
    on(&["WinEnter", "BufEnter"]).create(|_| {
        // Where it opened from, also before any list was.
        if place::entered(Window::current()) && view::any() {
            soon("enter", REFRESH_AFTER_MS, || {
                view::refresh(|l| matches!(l, List::BufferDiagnostics | List::Symbols | List::Location));
                view::follow();
            });
        }
    })?;
    on(&["DiagnosticChanged"]).create(|_| {
        if view::any() {
            soon("diagnostics", REFRESH_AFTER_MS, || {
                view::refresh(|l| matches!(l, List::Diagnostics | List::BufferDiagnostics));
            });
        }
    })?;
    on(&["User"]).pattern("AbstractSymbolsChanged").create(|_| {
        if view::any() {
            soon("symbols", REFRESH_AFTER_MS, symbols);
        }
    })?;
    on(&["TextChanged", "InsertLeave", "FileType"]).create(|args| {
        if view::any() && place::main().and_then(|w| w.buffer().ok()) == Some(args.buf) {
            let buf: Buffer = args.buf;
            wp_winbar::refresh_symbols(buf);
            soon("symbols", PARSE_AFTER_MS, symbols);
        }
    })?;
    on(&["QuickFixCmdPost"]).create(|_| {
        if view::any() {
            soon("quickfix", REFRESH_AFTER_MS, lists);
        }
    })?;
    on(&["FileType"]).pattern("qf").create(|args| {
        if config().quickfix {
            report(quickfix::attach(args.buf));
        }
        if view::any() {
            soon("quickfix", REFRESH_AFTER_MS, lists);
        }
    })?;
    on(&["WinResized"]).create(|_| {
        // The window below it may have another size now.
        if preview::window().is_some() {
            moved();
        }
    })?;
    on(&["WinClosed"]).create(|_| {
        if view::any() {
            let _ = wl_nvim::lua::schedule(view::after_window_closed);
        }
    })?;
    nvim::user_command(
        "AbstractLists",
        &CommandOpts {
            nargs: Some("1"),
            desc: Some("AbstractLists diagnostics | symbols | lsp | quickfix | …".into()),
            choices: List::ALL.iter().map(|l| l.name()).chain([CLOSE]).map(String::from).collect(),
            ..Default::default()
        },
        |args| {
            let name = args.args.trim();
            report(match List::ALL.into_iter().find(|l| l.name() == name) {
                Some(list) => view::toggle(list),
                None if name == CLOSE => close_all(),
                None => Err(Error::invalid(format!("unknown command \"{name}\""))),
            });
        },
    )?;
    export_api()
}

fn symbols() {
    view::refresh(|l| l == List::Symbols);
    view::follow();
}

fn lists() {
    view::refresh(|l| matches!(l, List::Quickfix | List::Location));
}

fn close_all() -> Result<()> {
    List::ALL.into_iter().try_for_each(view::close)
}

/// Make the plugin available as `require("lists")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    for list in List::ALL {
        api.set(
            list.name(),
            l.create_function(move |_, ()| {
                report(view::toggle(list));
                Ok(())
            })?,
        )?;
    }
    api.set(
        CLOSE,
        l.create_function(|_, ()| {
            report(close_all());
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
    loaded.set("lists", api)?;
    Ok(())
}
