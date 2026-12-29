//! Installing the explorer: highlights, the autocommands that keep it
//! current, netrw's replacement, `:AbstractExplorer` and
//! `require("explorer")`.

use std::path::PathBuf;

use mlua::Table;
use wl_nvim::{Buffer, Window, vimscript};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::{Error, Result, lua};

use crate::config::{Config, Source};
use crate::explorer::{self, report, with_state};
use crate::hl;

/// Install the explorer with `config`. Called again, the new config applies
/// (keys and window once it is opened anew).
pub fn setup(config: Config) {
    report(try_setup(config));
}

/// The config in use (the default before [`setup`]).
pub fn config() -> Config {
    with_state(|s| s.config.clone()).unwrap_or_default()
}

pub fn open(dir: Option<PathBuf>) -> Result<()> {
    explorer::open(dir, true)
}

pub fn close() {
    explorer::close();
}

pub fn toggle() -> Result<()> {
    explorer::toggle()
}

/// Open the explorer on the current file.
pub fn reveal() -> Result<()> {
    match Buffer::current().name().ok().filter(|n| !n.is_empty()) {
        Some(name) => explorer::reveal(&PathBuf::from(name)),
        None => explorer::open(None, true),
    }
}

/// Edit a directory as text, `dir`, or that of the current file (from a
/// directory, the one it is in).
pub fn edit(dir: Option<PathBuf>) -> Result<()> {
    match dir {
        Some(dir) => crate::edit::open_dir(&dir),
        None => crate::edit::open_here(),
    }
}

/// Review what changed: a tab with the explorer on the git source, and the
/// selected file's diff against HEAD beside it (going back to it when one is
/// open).
pub fn review() -> Result<()> {
    crate::review::open()
}

/// Show `source` (opening the explorer).
pub fn show(source: Source) -> Result<()> {
    with_state(|s| s.source = source);
    explorer::open(None, true)?;
    explorer::render()
}

fn try_setup(config: Config) -> Result<()> {
    let hijack = config.hijack_netrw;
    let styles = config.highlights.clone();
    explorer::init_state(config);
    hl::define(&styles)?;
    // Again once startup is done: the groups git colours come from may be
    // defined by plugins set up after this one (a status line's).
    nvim::schedule(move || {
        let _ = hl::define(&styles);
    })?;
    let group = nvim::augroup("AbstractExplorer")?;
    if hijack {
        // Directories open in the explorer, not netrw: netrw stays unloaded,
        // and its directory autocommands go if its plugin script ran already
        // (again once startup has sourced the rest).
        wl_nvim::editor::set_var("loaded_netrw", 1)?;
        wl_nvim::editor::set_var("loaded_netrwPlugin", 1)?;
        drop_netrw_autocmds();
        nvim::autocmd_once(&["VimEnter"], None, Some(group), |_| drop_netrw_autocmds())?;
    }

    crate::edit::install(group)?;
    crate::disk::announce()?;
    nvim::autocmd(&["ColorScheme"], None, Some(group), |_| {
        // After the other handlers: the groups git colours come from may be
        // defined again by them (a status line's).
        let _ = nvim::schedule(|| {
            let styles = with_state(|s| s.config.highlights.clone()).unwrap_or_default();
            let _ = hl::define(&styles);
        });
    })?;
    nvim::autocmd(&["BufEnter"], None, Some(group), move |args| {
        let buf = args.buf;
        if hijack && open_directory(buf) {
            return;
        }
        explorer::follow(buf);
    })?;
    nvim::autocmd(&["WinEnter"], None, Some(group), |_| {
        explorer::remember_window(Window::current());
        let _ = nvim::schedule(close_if_last);
    })?;
    nvim::autocmd(&["WinClosed"], None, Some(group), |_| {
        let _ = nvim::schedule(|| {
            close_if_last();
            crate::review::after_window_closed();
            explorer::after_window_closed();
        });
    })?;
    nvim::autocmd(&["DirChanged"], None, Some(group), |_| {
        if with_state(|s| s.config.follow_cwd).unwrap_or(false)
            && let Ok(cwd) = std::env::current_dir()
        {
            explorer::set_root(cwd);
            explorer::refresh_soon();
        }
    })?;
    nvim::autocmd(
        &["BufWritePost", "BufAdd", "BufDelete", "BufFilePost", "FocusGained", "ShellCmdPost", "TermClose"],
        None,
        Some(group),
        |_| explorer::refresh_soon(),
    )?;
    // From abstract-git: something was staged, committed or checked out.
    nvim::autocmd(&["User"], Some("AbstractGitChanged"), Some(group), |_| explorer::refresh_soon())?;
    nvim::autocmd(&["OptionSet"], Some("modified"), Some(group), |_| {
        if explorer::is_visible() {
            explorer::refresh_modified();
            let _ = nvim::schedule(|| report(explorer::render()));
        }
    })?;
    nvim::autocmd(&["DiagnosticChanged"], None, Some(group), |_| {
        if explorer::is_visible() && with_state(|s| s.config.diagnostics).unwrap_or(false) {
            explorer::refresh_diagnostics();
            let _ = nvim::schedule(|| report(explorer::render()));
        }
    })?;
    nvim::autocmd(&["VimResized", "WinResized"], None, Some(group), |_| {
        let _ = nvim::schedule(|| {
            report(explorer::render());
            crate::review::retitle();
        });
    })?;

    let choices: Vec<String> = [
        "toggle",
        "open",
        "close",
        "focus",
        "reveal",
        "project",
        "edit",
        "refresh",
        "review",
        "filesystem",
        "buffers",
        "git_status",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    nvim::user_command(
        "AbstractExplorer",
        &CommandOpts {
            nargs: Some("*"),
            desc: Some(
                "AbstractExplorer: toggle | open [dir] | close | focus | reveal | project | edit [dir] | refresh | review | <source>".into(),
            ),
            choices,
            ..Default::default()
        },
        |args| report(run(args.args.trim())),
    )?;
    export_api()
}

/// `:AbstractExplorer <cmd> [dir]`.
fn run(args: &str) -> Result<()> {
    let (cmd, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let dir = (!rest.trim().is_empty()).then(|| expand(rest.trim()));
    match cmd {
        "" | "toggle" => toggle(),
        "open" => open(dir),
        "close" => {
            close();
            Ok(())
        },
        "focus" => explorer::open(None, true),
        "reveal" => reveal(),
        "edit" => edit(dir),
        "review" => review(),
        "project" => crate::actions::project_root(),
        "refresh" => {
            explorer::refresh();
            Ok(())
        },
        other => match Source::parse(other) {
            Some(source) => show(source),
            None => Err(Error::invalid(format!("unknown command \"{other}\""))),
        },
    }
}

fn expand(dir: &str) -> PathBuf {
    PathBuf::from(vimscript::call::<String>("expand", (dir,)).unwrap_or_else(|_| dir.to_string()))
}

/// netrw's `FileExplorer` group (what opens directories), when it exists.
fn drop_netrw_autocmds() {
    let _ = vimscript::command("silent! autocmd! FileExplorer");
    let _ = vimscript::command("silent! augroup! FileExplorer");
}

/// A directory opened as a buffer (`nvim .`, `:edit dir/`): the explorer
/// there instead, and the buffer gone. Returns whether it was one.
fn open_directory(buf: Buffer) -> bool {
    let Some(name) = buf.name().ok().filter(|n| !n.is_empty()) else { return false };
    let path = PathBuf::from(&name);
    if !path.is_dir() || explorer::buffer() == Some(buf) {
        return false;
    }
    let _ = nvim::schedule(move || {
        let win = Window::current();
        // The window shows what it showed before, or an empty buffer.
        if win.buffer().is_ok_and(|b| b == buf) {
            let alt: i64 = vimscript::call("bufnr", ("#",)).unwrap_or(0);
            let alt = Buffer::from_id(alt);
            let shown = alt != buf && alt.is_valid() && win.set_buffer(alt).is_ok();
            if !shown && let Ok(empty) = Buffer::create(true, false) {
                let _ = win.set_buffer(empty);
            }
        }
        let _ = buf.delete(true);
        explorer::set_root(path.clone());
        report(explorer::open(None, true));
        explorer::refresh();
    });
    true
}

/// Quit when the explorer is all that is left in the tab.
fn close_if_last() {
    let on = with_state(|s| s.config.close_if_last_window).unwrap_or(false);
    let Some(ours) = explorer::window() else { return };
    if !on {
        return;
    }
    let tab = wl_nvim::TabPage::current();
    let normal: Vec<Window> = tab.windows().unwrap_or_default().into_iter().filter(|w| !w.is_float()).collect();
    // Only the explorer's windows (the tree, its header) are left: the tab
    // goes, Neovim with it when it is the last one. (`:quit` would close
    // whatever has the cursor: a float, one of the two.)
    if normal.contains(&ours) && normal.iter().all(|w| w.buffer().is_ok_and(explorer::is_ours)) {
        explorer::close();
        let cmd = if wl_nvim::TabPage::count() > 1 { "tabclose" } else { "qall" };
        let _ = vimscript::command(cmd);
    }
}

/// Make the plugin available as `require("explorer")`.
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
    api.set(
        "open",
        l.create_function(|_, dir: Option<String>| {
            report(open(dir.map(|d| expand(&d))));
            Ok(())
        })?,
    )?;
    api.set(
        "edit",
        l.create_function(|_, dir: Option<String>| {
            report(edit(dir.map(|d| expand(&d))));
            Ok(())
        })?,
    )?;
    for (name, f) in [("toggle", toggle as fn() -> Result<()>), ("reveal", reveal), ("review", review)] {
        api.set(
            name,
            l.create_function(move |_, ()| {
                report(f());
                Ok(())
            })?,
        )?;
    }
    api.set(
        "close",
        l.create_function(|_, ()| {
            close();
            Ok(())
        })?,
    )?;
    api.set(
        "refresh",
        l.create_function(|_, ()| {
            explorer::refresh();
            Ok(())
        })?,
    )?;
    api.set(
        "show",
        l.create_function(|_, source: String| {
            match Source::parse(&source) {
                Some(s) => report(show(s)),
                None => report(Err(Error::invalid(format!("unknown source \"{source}\"")))),
            }
            Ok(())
        })?,
    )?;
    // Clicks on the source selector: `%N@v:lua.<name>@` calls it with N.
    l.globals().set(
        explorer::SOURCE_CLICK,
        l.create_function(|_, (index, _clicks, _button, _mods): (i64, mlua::Value, mlua::Value, mlua::Value)| {
            report(explorer::show_source_at(index.max(0) as usize));
            Ok(())
        })?,
    )?;

    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("explorer", api)?;
    Ok(())
}
