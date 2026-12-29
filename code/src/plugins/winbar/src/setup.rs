//! The events, `:AbstractWinbar` and `require("winbar")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::highlight::{self, Highlight};
use wl_nvim::lua::{Level, notify_titled};
use wl_nvim::{Augroup, Autocmd, Window, vimscript};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::bar::{is_enabled, set_enabled, update_soon};
use crate::config::Config;
use crate::{line, menu, source};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Turn the bars on, and register `:AbstractWinbar` and `require("winbar")`.
/// Called again, the new config replaces the old.
pub fn setup(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Winbar");
    }
}

type Run = fn() -> Result<()>;

const COMMANDS: &[(&str, Run)] = &[
    ("toggle", || {
        set_enabled(!is_enabled());
        Ok(())
    }),
    ("enable", || {
        set_enabled(true);
        Ok(())
    }),
    ("disable", || {
        set_enabled(false);
        Ok(())
    }),
    ("pick", menu::pick),
];

fn try_setup() -> Result<()> {
    define_highlights()?;
    let group = Augroup::create("AbstractWinbar", true)?;
    Autocmd::new(["ColorScheme"]).group(group).create(|_| report(define_highlights()))?;
    Autocmd::new(["CursorMoved", "CursorMovedI"]).group(group).create(|_| update_soon(false))?;
    let shown = [
        "BufWinEnter",
        "BufEnter",
        "WinEnter",
        "WinNew",
        "TabEnter",
        "WinResized",
        "FileType",
        "BufFilePost",
        "TermOpen",
        "TermLeave",
    ];
    Autocmd::new(shown).group(group).create(|_| update_soon(true))?;
    Autocmd::new(["OptionSet"]).pattern("modified").group(group).create(|_| update_soon(true))?;
    Autocmd::new(["BufWinEnter", "TextChanged", "TextChangedI", "InsertLeave", "LspAttach", "LspDetach"])
        .group(group)
        .create(|args| {
            if is_enabled() {
                source::refresh(args.buf);
                update_soon(false);
            }
        })?;
    // A server that knew nothing of the file may have loaded by now.
    Autocmd::new(["LspProgress"]).pattern("end").group(group).create(|_| {
        if is_enabled() {
            source::refresh_unknown(wl_nvim::Buffer::current());
        }
    })?;
    nvim::user_command(
        "AbstractWinbar",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some("AbstractWinbar toggle | enable | disable | pick".into()),
            choices: COMMANDS.iter().map(|(name, _)| name.to_string()).collect(),
            ..Default::default()
        },
        |args| {
            let name = args.args.trim();
            // Without one, the first: toggle.
            report(match COMMANDS.iter().find(|(n, _)| *n == name || name.is_empty()) {
                Some((_, run)) => run(),
                None => Err(Error::invalid(format!("unknown command \"{name}\""))),
            })
        },
    )?;
    export_api()?;
    set_enabled(true);
    Ok(())
}

fn define_highlights() -> Result<()> {
    let default = |hl: Highlight| Highlight { default: true, ..hl };
    highlight::set(line::FILE, &default(Highlight { bold: true, ..Default::default() }))?;
    highlight::set(line::MODIFIED, &default(Highlight::link("DiagnosticWarn")))?;
    highlight::set(line::SEPARATOR, &default(Highlight::link("NonText")))?;
    Ok(())
}

/// Make the plugin available as `require("winbar")`.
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
    api.set("is_enabled", l.create_function(|_, ()| Ok(is_enabled()))?)?;
    // Not for use: what a click on the bar calls.
    api.set(
        "click",
        l.create_function(|_, (part, _clicks, button): (usize, i64, String)| {
            if button == "l" {
                report((|| {
                    let win: i64 = vimscript::eval("getmousepos().winid")?;
                    menu::open(Window::from_id(win), part)
                })());
            }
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
    loaded.set("winbar", api)?;
    Ok(())
}
