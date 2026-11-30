//! Root: finds the project a file belongs to — a monorepo, a workspace, a
//! repository, a package — and keeps Neovim's working directory there.
//!
//! At startup, and on every `BufEnter` of a file, the cwd moves to the
//! project's root (a session started on no file roots from its cwd; see
//! [`detect`] for how it is found, [`config`] for the options). The root is
//! also set as `b:project_root`, for statuslines and other plugins.
//!
//! - `:AbstractRoot` — what was found for the current file, and why
//! - `:AbstractRoot cd` — go to the root now (also with `auto_cd = false`)
//! - `:AbstractRoot refresh` — forget what is cached and look again
//! - `require("root").get({ buf = 0, scope = "repo" })` — the root, or `nil`
//! - `require("root").info(buf)` — every candidate: explicit, workspace, vcs, package
//! - `require("root").setup({ .. })`
//!
//! From Rust: [`root_of`].

mod config;
pub mod detect;

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};

use mlua::{Table, Value};
use wp_ui::nvim::{self as ui, CommandOpts};
use wp_ui::view::{Level, NotifyOptions, notify};
use wp_ui::{Error, Result, lua};

pub use config::Config;
use config::Fallback;
use detect::{Detection, Detector, Kind, Markers, Scope};

struct State {
    cfg: Config,
    detector: Detector,
}

thread_local! {
    // `ManuallyDrop`: nothing to tear down at thread exit (after Lua is gone).
    static STATE: ManuallyDrop<RefCell<Option<State>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

// ============================================================================
// Public API
// ============================================================================

/// Register the autocmd, `:AbstractRoot` and `require("root")`. Options
/// already in `vim.g.abstract_root_opts` are kept.
pub fn setup() {
    setup_with_opts(Value::Nil);
}

/// Like [`setup`], replacing the options with `opts` (a Lua table) unless it is `nil`.
pub fn setup_with_opts(opts: Value) {
    report(try_setup(opts));
}

/// The project root for `path` (a file or directory), by the configured
/// scope. `None` before [`setup`] or outside any project.
pub fn root_of(path: &Path) -> Option<PathBuf> {
    with_state(|s| {
        let scope = s.cfg.scope;
        s.detector.detect(&start_dir(path)).pick(scope).map(|(_, f)| f.dir.clone())
    })
    .flatten()
}

fn try_setup(opts: Value) -> Result<()> {
    if !opts.is_nil() {
        Config::store(opts)?;
    }
    let cfg = Config::load()?;
    let markers = Markers::new(&cfg.explicit, &cfg.workspace, &cfg.package);
    STATE.with(|s| *s.borrow_mut() = Some(State { cfg, detector: Detector::new(markers, home()) }));

    let group = ui::augroup("AbstractRoot")?;
    // `nested`: the `:cd` it runs must fire DirChanged (statuslines, LSP),
    // and autocmds don't fire from inside another one's callback otherwise.
    let callback = lua::lua()?.create_function(|_, args: Table| {
        if let Ok(buf) = args.get::<i64>("buf") {
            report(on_enter(buf, false).map(|_| ()));
        }
        Ok(())
    })?;
    let opts = lua::table()?;
    opts.set("group", group)?;
    opts.set("nested", true)?;
    opts.set("desc", "Follow the current file's project root")?;
    opts.set("callback", callback)?;
    lua::call_api::<i64>("nvim_create_autocmd", ("BufEnter", opts))?;

    // Root the session once Neovim has started (now, if it already has).
    let started: i64 = lua::vim()?.get::<Table>("v")?.get("vim_did_enter").unwrap_or(0);
    if started == 1 {
        report(on_startup());
    } else {
        let callback = lua::lua()?.create_function(|_, ()| {
            report(on_startup());
            Ok(())
        })?;
        let opts = lua::table()?;
        opts.set("group", group)?;
        opts.set("nested", true)?;
        opts.set("once", true)?;
        opts.set("desc", "Root the session in the project Neovim started in")?;
        opts.set("callback", callback)?;
        lua::call_api::<i64>("nvim_create_autocmd", ("VimEnter", opts))?;
    }

    ui::user_command(
        "AbstractRoot",
        &CommandOpts {
            nargs: Some("?"),
            desc: Some("Project root: [info|cd|refresh]".into()),
            complete: Some("customlist,v:lua.require'root'.complete".into()),
            ..Default::default()
        },
        |args| {
            let res = match args.fargs.first().map(String::as_str).unwrap_or("info") {
                "info" => show_info(),
                "cd" => on_enter(current_buf(), true).and_then(|moved| match moved {
                    Some(_) => Ok(()),
                    None => Err(Error::invalid("Root: not in a project")),
                }),
                "refresh" => {
                    with_state(|s| s.detector.clear());
                    on_enter(current_buf(), false).map(|_| ())
                },
                other => Err(Error::invalid(format!("Root: unknown action \"{other}\" (info, cd, refresh)"))),
            };
            report(res);
        },
    )?;
    export_api()
}

// ============================================================================
// Following the current file
// ============================================================================

fn current_buf() -> i64 {
    lua::call_api("nvim_get_current_buf", ()).unwrap_or(0)
}

fn buf_option(buf: i64, name: &str) -> Result<String> {
    let opts = lua::table()?;
    opts.set("buf", buf)?;
    lua::call_api("nvim_get_option_value", (name, opts))
}

/// The file `buf` holds, absolute; `None` for terminals, help, scratch and
/// unnamed buffers.
fn file_of(buf: i64) -> Result<Option<PathBuf>> {
    if !lua::call_api::<bool>("nvim_buf_is_valid", buf)? || !buf_option(buf, "buftype")?.is_empty() {
        return Ok(None);
    }
    let name: String = lua::call_api("nvim_buf_get_name", buf)?;
    // `scheme://…` buffers (fugitive, oil, http) are not files on disk.
    if name.is_empty() || name.contains("://") {
        return Ok(None);
    }
    let path = PathBuf::from(&name);
    Ok(path.is_absolute().then_some(path))
}

/// Where the climb starts for `path`: itself if a directory, else its
/// directory.
fn start_dir(path: &Path) -> PathBuf {
    if path.is_dir() { path.to_path_buf() } else { path.parent().unwrap_or(path).to_path_buf() }
}

/// Where the climb starts for a buffer.
enum Origin {
    /// A file buffer: its directory.
    File { dir: PathBuf, file: PathBuf },
    /// Anything else (a dashboard, a terminal, scratch): the cwd.
    Cwd(PathBuf),
}

impl Origin {
    fn dir(&self) -> &Path {
        match self {
            Origin::File { dir, .. } | Origin::Cwd(dir) => dir,
        }
    }
}

fn origin(buf: i64) -> Result<Origin> {
    Ok(match file_of(buf)? {
        Some(file) => Origin::File { dir: start_dir(&file), file },
        None => Origin::Cwd(PathBuf::from(lua::call_fn::<String>("getcwd", ())?)),
    })
}

/// Follow `buf`'s project: set `b:project_root` and (with `auto_cd`, or
/// `force`) move the cwd there. Entering a buffer that is not a file moves
/// nothing unless forced (`:AbstractRoot cd`): its project is the cwd's.
/// Returns where the cwd should be, if anywhere.
fn on_enter(buf: i64, force: bool) -> Result<Option<PathBuf>> {
    match origin(buf)? {
        Origin::File { dir, file } => {
            let filetype = buf_option(buf, "filetype")?;
            if with_state(|s| s.cfg.ignore_filetypes.contains(&filetype) || s.cfg.excluded(&file)).unwrap_or(true) {
                return Ok(None);
            }
            follow(&dir, Some(buf), force)
        },
        Origin::Cwd(cwd) if force => follow(&cwd, None, true),
        Origin::Cwd(_) => Ok(None),
    }
}

/// Neovim has started: root the session. A file given on the command line
/// was handled by its BufEnter; otherwise (`nvim` in a directory, the
/// dashboard) the project is the cwd's.
fn on_startup() -> Result<()> {
    let buf = current_buf();
    match origin(buf)? {
        Origin::File { .. } => on_enter(buf, false).map(|_| ()),
        Origin::Cwd(cwd) => {
            if with_state(|s| s.cfg.excluded(&cwd)).unwrap_or(true) {
                return Ok(());
            }
            follow(&cwd, None, false).map(|_| ())
        },
    }
}

/// Find the root for `dir`, record it on `buf` (a file buffer), and move the
/// cwd there with `auto_cd` (or `force`).
fn follow(dir: &Path, buf: Option<i64>, force: bool) -> Result<Option<PathBuf>> {
    let Some((target, detection, cfg)) = with_state(|s| {
        let detection = s.detector.detect(dir);
        let target = match detection.pick(s.cfg.scope) {
            Some((_, found)) => Some(found.dir.clone()),
            None if s.cfg.fallback == Fallback::FileDir && dir.is_dir() => Some(dir.to_path_buf()),
            None => None,
        };
        (target, detection, s.cfg.clone())
    }) else {
        return Ok(None);
    };

    if let Some(buf) = buf {
        let root = detection.pick(cfg.scope).map(|(_, f)| f.dir.to_string_lossy().into_owned());
        let b: Table = lua::vim()?.get::<Table>("b")?.get(buf)?;
        b.set("project_root", root)?;
    }

    let Some(target) = target else { return Ok(None) };
    if !(cfg.auto_cd || force) {
        return Ok(Some(target));
    }
    let cwd: String = lua::call_fn("getcwd", ())?;
    if Path::new(&cwd) != target {
        let escaped: String = lua::call_fn("fnameescape", (target.to_string_lossy().into_owned(),))?;
        // Fires DirChanged for statuslines, LSP and the like.
        lua::cmd(&format!("{} {escaped}", cfg.cd.command()))?;
        if cfg.notify {
            let why =
                detection.pick(cfg.scope).map(|(k, f)| format!(" ({}: {})", k.name(), f.marker)).unwrap_or_default();
            let _ = notify(
                format!("cwd: {}{why}", tilde(&target)),
                NotifyOptions { title: Some("Root".into()), level: Level::Info, ..Default::default() },
            );
        }
    }
    Ok(Some(target))
}

fn tilde(path: &Path) -> String {
    match home() {
        Some(h) if path.starts_with(&h) => format!("~/{}", path.strip_prefix(&h).unwrap_or(path).display()),
        _ => path.display().to_string(),
    }
    .trim_end_matches('/')
    .to_string()
}

/// Every candidate for `buf` (from its file, or the cwd), the scope, and
/// whether it came from the cwd.
fn detection_of(buf: i64) -> Result<Option<(Detection, Scope, bool)>> {
    let origin = origin(buf)?;
    let from_cwd = matches!(origin, Origin::Cwd(_));
    Ok(with_state(|s| (s.detector.detect(origin.dir()), s.cfg.scope, from_cwd)))
}

/// `:AbstractRoot`: the root and every candidate.
fn show_info() -> Result<()> {
    let Some((d, scope, from_cwd)) = detection_of(current_buf())? else {
        return Err(Error::invalid("Root: not set up"));
    };
    let mut lines = Vec::new();
    if from_cwd {
        lines.push("(not a file: looking from the cwd)".into());
    }
    match d.pick(scope) {
        Some((kind, f)) => lines.push(format!("root: {}  ({}: {})", tilde(&f.dir), kind.name(), f.marker)),
        None => lines.push("root: none (not in a project)".into()),
    }
    for kind in [Kind::Explicit, Kind::Workspace, Kind::Vcs, Kind::Package] {
        let what = d.get(kind).map(|f| format!("{}  ({})", tilde(&f.dir), f.marker)).unwrap_or_else(|| "—".into());
        lines.push(format!("  {:<9} {what}", kind.name()));
    }
    notify(lines.join("\n"), NotifyOptions { title: Some("Root".into()), level: Level::Info, ..Default::default() })
        .map(|_| ())
}

/// Show an error where there is no caller to return it to.
fn report(res: Result<()>) {
    if let Err(e) = res {
        let opts = NotifyOptions { title: Some("Root".into()), level: Level::Error, ..Default::default() };
        if notify(e.to_string(), opts).is_err() {
            eprintln!("Root: {e}");
        }
    }
}

// ============================================================================
// require("root")
// ============================================================================

fn found_table(f: Option<&detect::Found>) -> Result<Value> {
    let Some(f) = f else { return Ok(Value::Nil) };
    let t = lua::table()?;
    t.set("dir", f.dir.to_string_lossy().into_owned())?;
    t.set("marker", f.marker.as_str())?;
    Ok(Value::Table(t))
}

fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    let buf_arg = |b: Option<i64>| match b {
        None | Some(0) => current_buf(),
        Some(b) => b,
    };

    // get({ buf?, scope? }) -> string|nil
    api.set(
        "get",
        l.create_function(move |_, opts: Option<Table>| {
            let buf = buf_arg(opts.as_ref().and_then(|o| o.get::<Option<i64>>("buf").ok().flatten()));
            let scope = opts.as_ref().and_then(|o| o.get::<Option<String>>("scope").ok().flatten());
            let scope = match scope {
                Some(s) => {
                    Some(Scope::parse(&s).ok_or_else(|| mlua::Error::runtime(format!("unknown scope \"{s}\"")))?)
                },
                None => None,
            };
            let found = detection_of(buf)
                .map_err(mlua::Error::external)?
                .and_then(|(d, default, _)| d.pick(scope.unwrap_or(default)).map(|(_, f)| f.dir.clone()));
            Ok(found.map(|p| p.to_string_lossy().into_owned()))
        })?,
    )?;
    // info(buf?) -> { root, kind, marker, explicit, workspace, vcs, package }|nil
    api.set(
        "info",
        l.create_function(move |_, buf: Option<i64>| {
            let Some((d, scope, _)) = detection_of(buf_arg(buf)).map_err(mlua::Error::external)? else {
                return Ok(Value::Nil);
            };
            let build = || -> Result<Table> {
                let t = lua::table()?;
                if let Some((kind, f)) = d.pick(scope) {
                    t.set("root", f.dir.to_string_lossy().into_owned())?;
                    t.set("kind", kind.name())?;
                    t.set("marker", f.marker.as_str())?;
                }
                for kind in [Kind::Explicit, Kind::Workspace, Kind::Vcs, Kind::Package] {
                    t.set(kind.name(), found_table(d.get(kind))?)?;
                }
                Ok(t)
            };
            Ok(Value::Table(build().map_err(mlua::Error::external)?))
        })?,
    )?;
    api.set(
        "cd",
        l.create_function(move |_, buf: Option<i64>| {
            report(on_enter(buf_arg(buf), true).map(|_| ()));
            Ok(())
        })?,
    )?;
    api.set(
        "refresh",
        l.create_function(|_, ()| {
            with_state(|s| s.detector.clear());
            report(on_enter(current_buf(), false).map(|_| ()));
            Ok(())
        })?,
    )?;
    api.set(
        "setup",
        l.create_function(|_, opts: Value| {
            setup_with_opts(opts);
            Ok(())
        })?,
    )?;
    api.set(
        "complete",
        l.create_function(|_, lead: String| {
            Ok(["info", "cd", "refresh"]
                .iter()
                .filter(|a| a.starts_with(&lead))
                .map(|a| a.to_string())
                .collect::<Vec<_>>())
        })?,
    )?;

    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("root", api)?;
    Ok(())
}
