//! The events, `:AbstractGit` and `require("git")`.

use std::cell::RefCell;

use mlua::Table;
use wl_nvim::lua::{Level, notify_titled};
use wl_nvim::{Augroup, Autocmd, Buffer};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::actions::{self, Lines};
use crate::config::Config;
use crate::{annotate, draw, files, view};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::default();
}

/// The config in use.
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Follow the files that are opened, and register `:AbstractGit` and
/// `require("git")`. Called again, the new config replaces the old.
pub fn setup(config: Config) {
    let line_blame = config.line_blame;
    CONFIG.with(|c| *c.borrow_mut() = config);
    report(try_setup());
    // Drawn again, as it is wanted now.
    files::set_enabled(false);
    files::set_enabled(true);
    annotate::set_line_blame(line_blame);
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Git");
    }
}

/// What a command is given.
struct Given<'a> {
    lines: Lines,
    /// The word after its name.
    rev: &'a str,
}

type Run = fn(Given) -> Result<()>;

const COMMANDS: &[(&str, Run)] = &[
    ("next", |_| actions::next()),
    ("previous", |_| actions::previous()),
    ("stage", |g| actions::stage(g.lines)),
    ("reset", |g| actions::reset(g.lines)),
    ("stage_file", |_| actions::stage_file()),
    ("unstage_file", |_| actions::unstage_file()),
    ("reset_file", |_| actions::reset_file()),
    ("preview", |_| actions::preview()),
    ("select", |_| actions::select()),
    ("list", |_| actions::list()),
    ("diff", |g| view::diff(g.rev)),
    ("show", |g| view::show(g.rev)),
    ("blame", |_| annotate::line_popup()),
    ("blame_file", |_| annotate::toggle_pane()),
    ("line_blame", |_| annotate::toggle_line_blame()),
    ("toggle", |_| {
        files::set_enabled(!files::is_enabled());
        annotate::line_soon();
        Ok(())
    }),
];

fn try_setup() -> Result<()> {
    draw::define_highlights()?;
    let group = Augroup::create("AbstractGit", true)?;
    Autocmd::new(["ColorScheme"]).group(group).create(|_| report(draw::define_highlights()))?;
    Autocmd::new(["BufReadPost", "BufNewFile", "BufFilePost"])
        .group(group)
        .create(|args| files::load(args.buf))?;
    Autocmd::new(["BufWritePost"]).group(group).create(|args| {
        // The first time, there was no file; and it may have been formatted.
        match files::get(args.buf) {
            Some(_) => files::compare_soon(args.buf),
            None => files::load(args.buf),
        }
    })?;
    Autocmd::new(["TextChanged", "TextChangedI", "TextChangedP", "FileChangedShellPost"])
        .group(group)
        .create(|args| files::compare_soon(args.buf))?;
    Autocmd::new(["BufUnload", "BufWipeout"]).group(group).create(|args| files::forget(args.buf))?;
    Autocmd::new(["CursorMoved", "InsertEnter", "InsertLeave", "BufEnter", "WinEnter"])
        .group(group)
        .create(|_| annotate::line_soon())?;
    nvim::user_command(
        "AbstractGit",
        &CommandOpts {
            nargs: Some("+"),
            range: true,
            desc: Some("AbstractGit next | stage | preview | blame | …".into()),
            choices: COMMANDS.iter().map(|(name, _)| name.to_string()).collect(),
            ..Default::default()
        },
        |args| {
            let (name, rev) = args.args.trim().split_once(' ').unwrap_or((args.args.trim(), ""));
            let given = Given { lines: (args.range > 0).then_some((args.line1, args.line2)), rev: rev.trim() };
            report(match COMMANDS.iter().find(|(n, _)| *n == name) {
                Some((_, run)) => run(given),
                None => Err(Error::invalid(format!("unknown command \"{name}\""))),
            })
        },
    )?;
    export_api()
}

/// Make the plugin available as `require("git")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    for &(name, run) in COMMANDS {
        api.set(
            name,
            // A revision, or two lines.
            l.create_function(move |_, (a, b): (Option<mlua::Value>, Option<usize>)| {
                let (mut rev, mut lines) = (String::new(), None);
                match a {
                    Some(mlua::Value::String(s)) => rev = s.to_string_lossy(),
                    Some(mlua::Value::Integer(first)) if first > 0 => {
                        lines = Some((first as usize, b.unwrap_or(first as usize)));
                    },
                    _ => {},
                }
                report(run(Given { lines, rev: &rev }));
                Ok(())
            })?,
        )?;
    }
    api.set("is_enabled", l.create_function(|_, ()| Ok(files::is_enabled()))?)?;
    api.set(
        "status",
        l.create_function(|l, buf: Option<i64>| {
            let buf = buf.filter(|b| *b != 0).map_or_else(Buffer::current, Buffer::from_id);
            files::status(buf)
                .map(|s| {
                    let t = l.create_table()?;
                    t.set("head", s.head)?;
                    t.set("added", s.added)?;
                    t.set("changed", s.changed)?;
                    t.set("removed", s.removed)?;
                    Ok(t)
                })
                .transpose()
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
    loaded.set("git", api)?;
    Ok(())
}
