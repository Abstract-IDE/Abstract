//! The plugins at runtime, on Neovim's thread: their state, and loading one.
//!
//! Loading a plugin runs Lua (its scripts, its config), and that Lua can
//! `require` another plugin's module, which loads that plugin from inside
//! the first load. So the state is never borrowed across a call into Lua:
//! each step takes what it needs and lets go.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, Table, Value};
use wl_nvim::{Augroup, Mode, autocmd, command, keymap};

use crate::lock::Lockfile;
use crate::spec::{Build, Chunk, Lua as LuaSrc, Spec};
use crate::{Config, rtp, scan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Not on disk.
    Missing,
    /// On disk, not loaded.
    Ready,
    Loading,
    Loaded,
}

/// What loaded a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    Startup,
    Event(String),
    Cmd(String),
    Ft(String),
    Key(String),
    Module(String),
    File(String),
    Lsp(String),
    Root(String),
    Colorscheme(String),
    Dep(String),
    Manual,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Startup => f.write_str("startup"),
            Reason::Event(e) => write!(f, "event {e}"),
            Reason::Cmd(c) => write!(f, ":{c}"),
            Reason::Ft(t) => write!(f, "ft {t}"),
            Reason::Key(k) => write!(f, "key {k}"),
            Reason::Module(m) => write!(f, "require {m}"),
            Reason::File(p) => write!(f, "file {p}"),
            Reason::Lsp(s) => write!(f, "lsp {s}"),
            Reason::Root(m) => write!(f, "root {m}"),
            Reason::Colorscheme(c) => write!(f, "colorscheme {c}"),
            Reason::Dep(p) => write!(f, "dep of {p}"),
            Reason::Manual => f.write_str(":Abspm load"),
        }
    }
}

/// A mapping that loads its plugin (see [`Spec::keys`]).
pub(crate) struct Key {
    pub lhs: String,
    pub modes: Vec<Mode>,
    pub rhs: Option<Value>,
    pub desc: Option<String>,
    pub silent: bool,
    pub nowait: bool,
    pub remap: bool,
    pub expr: bool,
}

pub(crate) struct Plugin {
    pub spec: Spec,
    pub dir: PathBuf,
    pub deps: Vec<usize>,
    pub lazy: bool,
    pub implicit: bool,
    pub status: Status,
    pub reason: Option<Reason>,
    /// Loading it (its scripts and config, not its dependencies).
    pub time: Duration,
    pub error: Option<String>,
    /// Top-level Lua modules, for loading on `require`.
    pub modules: Vec<String>,
    /// Colorschemes it ships (`colors/<name>.{vim,lua}`): `:colorscheme
    /// <name>` loads it.
    pub colors: Vec<String>,
    pub keys: Vec<Key>,
    /// An Ex-command build to run once it is loaded.
    pub build_pending: bool,
}

impl Plugin {
    pub fn name(&self) -> &str {
        &self.spec.name
    }

    /// The trigger summary for listings: `event BufRead, ft lua, …`.
    pub fn triggers(&self) -> String {
        let s = &self.spec;
        let mut parts = Vec::new();
        if !s.events.is_empty() {
            parts.push(s.events.join(" "));
        }
        if !s.fts.is_empty() {
            parts.push(format!("ft {}", s.fts.join(" ")));
        }
        if !s.cmds.is_empty() {
            parts.push(s.cmds.iter().map(|c| format!(":{c}")).collect::<Vec<_>>().join(" "));
        }
        let keys: Vec<&str> =
            s.keys.iter().map(|(_, k)| k.as_str()).chain(self.keys.iter().map(|k| k.lhs.as_str())).collect();
        if !keys.is_empty() {
            parts.push(format!("keys {}", keys.join(" ")));
        }
        if !s.files.is_empty() {
            parts.push(format!("file {}", s.files.join(" ")));
        }
        if !s.lsp.is_empty() {
            parts.push(format!("lsp {}", s.lsp.join(" ")));
        }
        if !s.roots.is_empty() {
            parts.push(format!("root {}", s.roots.join(" ")));
        }
        if !self.colors.is_empty() {
            parts.push(format!("colorscheme {}", self.colors.join(" ")));
        }
        if parts.is_empty() && !self.modules.is_empty() {
            parts.push(format!("require {}", self.modules.join(" ")));
        }
        parts.join(" · ")
    }
}

pub(crate) struct State {
    pub cfg: Config,
    pub plugins: Vec<Plugin>,
    pub index: HashMap<String, usize>,
    /// Top-level module → the plugins (not yet loaded) providing it.
    pub modules: HashMap<String, Vec<usize>>,
    /// The same keys, as a Lua table, for the `package.loaders` hook.
    pub owners: Option<Table>,
    /// Commands standing in for plugins: name → plugins.
    pub cmds: HashMap<String, Vec<usize>>,
    pub lock: Lockfile,
    /// Startup is over: plugins loaded now source their `after/plugin` too.
    pub started: bool,
    pub startup_time: Duration,
    pub group: Option<Augroup>,
    /// Problems found in the specs.
    pub spec_errors: Vec<String>,
    /// Every plugin name declared (disabled ones too), and whether every
    /// spec file could be read: lockfile entries are pruned only then, and
    /// only of names in no spec at all.
    pub declared: std::collections::HashSet<String>,
    pub specs_complete: bool,
}

thread_local! {
    // `ManuallyDrop`: Lua values inside must not be released from a
    // thread-exit destructor, after Neovim has shut Lua down.
    static STATE: ManuallyDrop<RefCell<Option<State>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

pub(crate) fn install_state(state: State) {
    STATE.with(|s| *s.borrow_mut() = Some(state));
}

/// Run `f` on the state (`None` before setup). Never call into Lua from `f`.
pub(crate) fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(f)))
}

/// An error in a plugin's Lua or files, for [`Config::on_error`].
#[derive(Clone, Debug)]
pub struct LoadError {
    pub plugin: String,
    /// What was being done: `"config"`, `"keys"`, `"plugin/ scripts"`, …
    pub phase: &'static str,
    pub chunk: Option<Chunk>,
    /// The Lua source that failed, when it came from a chunk.
    pub code: Option<String>,
    pub message: String,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[abspm] {} ({}): {}", self.plugin, self.phase, self.message)
    }
}

pub(crate) fn report(err: LoadError) {
    let hook = with(|s| {
        if let Some(&id) = s.index.get(&err.plugin) {
            s.plugins[id].error = Some(format!("{}: {}", err.phase, err.message.lines().next().unwrap_or("")));
        }
        s.cfg.on_error
    })
    .flatten();
    match hook {
        Some(f) => f(&err),
        None => notify_error(&err.to_string()),
    }
}

/// A file in a plugin's directory: its Ex-command build is still to run
/// (after an update, until the plugin next loads; kept across restarts).
pub(crate) const BUILD_MARKER: &str = ".abspm-build-pending";

pub(crate) fn notify_error(msg: &str) {
    if wl_nvim::lua::notify(msg, wl_nvim::lua::Level::Error).is_err() {
        wl_nvim::editor::err_writeln(msg);
    }
}

pub(crate) fn notify_info(msg: &str) {
    let _ = wl_nvim::lua::notify(msg, wl_nvim::lua::Level::Info);
}

/// Load plugin `id` (its dependencies first). Loading what is loaded, being
/// loaded, or missing does nothing.
pub(crate) fn load(id: usize, reason: Reason) {
    let Some(deps) = with(|s| {
        let p = &mut s.plugins[id];
        (p.status == Status::Ready).then(|| {
            p.status = Status::Loading;
            p.deps.clone()
        })
    })
    .flatten() else {
        return;
    };
    // Whatever happens below (an unwinding panic included), the plugin does
    // not stay `Loading`: that would make every later load a no-op.
    struct Settle(usize);
    impl Drop for Settle {
        fn drop(&mut self) {
            with(|s| {
                let p = &mut s.plugins[self.0];
                if p.status == Status::Loading {
                    p.status = Status::Loaded;
                    p.error.get_or_insert_with(|| "loading stopped half-way".into());
                }
            });
        }
    }
    let _settle = Settle(id);
    let Some((name, dir, config, config_path, setup, main, build)) = with(|s| {
        let p = &s.plugins[id];
        (
            p.spec.name.clone(),
            p.dir.clone(),
            p.spec.config,
            p.spec.config_path.clone(),
            p.spec.setup,
            p.spec.main.clone(),
            p.spec.build.clone().filter(|_| p.build_pending),
        )
    }) else {
        return;
    };
    // On the runtimepath before its dependencies load: their configs may
    // require its modules (nvim-dap-ui's requires `dap`).
    retire_triggers(id);
    if let Err(e) = rtp::add(&dir) {
        report(LoadError {
            plugin: name.clone(),
            phase: "runtimepath",
            chunk: None,
            code: None,
            message: e.to_string(),
        });
    }
    for d in deps {
        load(d, Reason::Dep(name.clone()));
    }
    // A crash report (a segfault in its Lua or C) names the plugin.
    let _stage = wl_utils::crash::stage(format!("abspm: loading plugin {name} (plugin/ scripts, init, config)"));

    let start = Instant::now();
    let started = with(|s| s.started).unwrap_or(true);

    let lua = wl_nvim::lua::lua();
    let plugin = plugin_table(&lua, &name, &dir, main.as_deref());
    let spec = config
        .and_then(|c| eval_chunk(&lua, &name, "config", &LuaSrc::Chunk(c)))
        .and_then(|t| nested_spec(&name, t, &config_path, config));
    if let (Some(spec), Some(plugin)) = (&spec, &plugin)
        && let Ok(Value::Function(init)) = spec.get::<Value>("init")
    {
        call(&name, "init", config, init.call::<()>(plugin.clone()));
    }

    let mut scripts = scan::scripts(&dir, "plugin");
    if started {
        scripts.extend(scan::scripts(&dir.join("after"), "plugin"));
    }
    let errors: Vec<String> = scripts.iter().filter_map(|s| rtp::source(s).err()).collect();
    if !errors.is_empty() {
        report(LoadError {
            plugin: name.clone(),
            phase: "plugin/ scripts",
            chunk: None,
            code: None,
            message: errors.join("\n"),
        });
    }

    set_real_keys(id);
    if let (Some(spec), Some(plugin)) = (spec, plugin) {
        configure(&lua, &name, &dir, main.as_deref(), config, &spec, &plugin);
    }
    if let Some(setup) = setup {
        // A panicking setup is reported, not unwound through Neovim.
        let res =
            std::panic::catch_unwind(|| setup(crate::spec::Loaded { name: &name, dir: &dir })).unwrap_or_else(|p| {
                let what =
                    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned());
                Err(format!("panicked: {}", what.unwrap_or_default()))
            });
        if let Err(message) = res {
            report(LoadError { plugin: name.clone(), phase: "setup", chunk: None, code: None, message });
        }
    }

    with(|s| {
        let p = &mut s.plugins[id];
        p.status = Status::Loaded;
        p.reason = Some(reason);
        p.time = start.elapsed();
        p.build_pending = false;
    });
    let _ = autocmd::Exec::new("User")
        .pattern("AbspmLoad")
        .data(wl_nvim::Value::Dict([("name", name.clone())].into_iter().collect()))
        .modeline(false)
        .run();

    if let Some(Build::Vim(cmd)) = build {
        let _ = std::fs::remove_file(dir.join(BUILD_MARKER));
        let cmd = cmd.trim_start_matches(':');
        if let Err(e) = wl_nvim::vimscript::command(cmd) {
            report(LoadError { plugin: name, phase: "build", chunk: None, code: None, message: e.to_string() });
        }
    }
}

/// The spec table of a plugin declared inside another's `dependencies`:
/// `path` walks down from the file's table (`[2, 1]`: the second
/// dependency's first dependency).
fn nested_spec(name: &str, mut table: Table, path: &[usize], chunk: Option<Chunk>) -> Option<Table> {
    for &i in path {
        let next = table.get::<Table>("dependencies").and_then(|deps| deps.get::<Table>(i));
        match next {
            Ok(t) => table = t,
            Err(_) => {
                report(LoadError {
                    plugin: name.to_string(),
                    phase: "config",
                    chunk,
                    code: None,
                    message: format!("its spec is no longer at dependencies[{i}] of the file's table"),
                });
                return None;
            },
        }
    }
    Some(table)
}

/// `{ name, dir, main }`, what `init`/`opts`/`config` functions are given.
fn plugin_table(lua: &Lua, name: &str, dir: &std::path::Path, main: Option<&str>) -> Option<Table> {
    let t = lua.create_table().ok()?;
    t.set("name", name).ok()?;
    t.set("dir", dir.display().to_string()).ok()?;
    if let Some(m) = main {
        t.set("main", m).ok()?;
    }
    Some(t)
}

/// Run a chunk; the table it returns (anything else is an error).
pub(crate) fn eval_chunk(lua: &Lua, plugin: &str, phase: &'static str, src: &LuaSrc) -> Option<Table> {
    let code = src.code();
    let chunk = src.chunk();
    let res = lua.load(code.as_str()).set_name(format!("plugin:{plugin}")).eval::<Value>();
    let err = match res {
        Ok(Value::Table(t)) => return Some(t),
        Ok(Value::Nil) => return None,
        Ok(other) => format!("the chunk returned a {} instead of a table", other.type_name()),
        Err(e) => e.to_string(),
    };
    report(LoadError { plugin: plugin.to_string(), phase, chunk, code: Some(code), message: err });
    None
}

fn call<T>(plugin: &str, phase: &'static str, chunk: Option<Chunk>, res: mlua::Result<T>) -> Option<T> {
    match res {
        Ok(v) => Some(v),
        Err(e) => {
            let code = chunk.map(|c| (c.code)());
            report(LoadError { plugin: plugin.to_string(), phase, chunk, code, message: e.to_string() });
            None
        },
    }
}

/// lazy.nvim's rules: `opts` (a table, or a function making one), then
/// `config(plugin, opts)`, or `require(main).setup(opts)` when there are
/// opts and no config function.
fn configure(
    lua: &Lua,
    name: &str,
    dir: &std::path::Path,
    main: Option<&str>,
    chunk: Option<Chunk>,
    spec: &Table,
    plugin: &Table,
) {
    let opts = match spec.get::<Value>("opts") {
        Ok(Value::Table(t)) => Some(t),
        Ok(Value::Function(f)) => {
            let base = lua.create_table().ok();
            call(name, "opts", chunk, f.call::<Option<Table>>((plugin.clone(), base.clone()))).and_then(|o| o.or(base))
        },
        _ => None,
    };
    let config = spec.get::<Value>("config").unwrap_or(Value::Nil);
    let setup = match config {
        Value::Function(f) => {
            call(name, "config", chunk, f.call::<()>((plugin.clone(), opts)));
            return;
        },
        Value::Boolean(true) => true,
        Value::Nil => opts.is_some(),
        _ => false,
    };
    if !setup {
        return;
    }
    let Some(module) = main.map(str::to_string).or_else(|| scan::main_module(name, dir)) else {
        report(LoadError {
            plugin: name.to_string(),
            phase: "config",
            chunk,
            code: None,
            message: "no module to call setup(opts) on; declare it with .main(\"module\")".into(),
        });
        return;
    };
    let res = (|| -> mlua::Result<()> {
        let require: Function = lua.globals().get("require")?;
        let m: Table = require.call(module.as_str())?;
        let setup: Function = m.get("setup")?;
        setup.call::<()>(opts.map_or(Value::Nil, Value::Table))
    })();
    call(name, "config", chunk, res);
}

/// Remove what stands in for a plugin about to load: its command stubs and
/// key stubs, and its modules from the `require` hook.
fn retire_triggers(id: usize) {
    let Some((cmds, stubs, modules)) = with(|s| {
        let p = &s.plugins[id];
        let cmds: Vec<String> = p.spec.cmds.iter().map(|c| c.to_string()).collect();
        for c in &cmds {
            if let Some(owners) = s.cmds.get_mut(c) {
                owners.retain(|&o| o != id);
            }
        }
        let mut stubs: Vec<(Mode, String)> = p
            .spec
            .keys
            .iter()
            .flat_map(|(modes, k)| {
                crate::triggers::modes_of(&[modes.to_string()]).into_iter().map(|m| (m, k.to_string()))
            })
            .collect();
        stubs.extend(p.keys.iter().flat_map(|k| k.modes.iter().map(|&m| (m, k.lhs.clone()))));
        for m in &p.modules {
            if let Some(owners) = s.modules.get_mut(m) {
                owners.retain(|&o| o != id);
            }
        }
        let gone: Vec<String> =
            p.modules.iter().filter(|m| s.modules.get(*m).is_some_and(Vec::is_empty)).cloned().collect();
        for m in &gone {
            s.modules.remove(m);
        }
        (cmds, stubs, (gone, s.owners.clone()))
    }) else {
        return;
    };
    for c in cmds {
        // Another plugin may still wait on the same command name.
        let still = with(|s| s.cmds.get(&c).is_some_and(|o| !o.is_empty())).unwrap_or(false);
        // Only abspm's own stub: a plugin that loaded earlier may have defined
        // the real command over it.
        let stub = crate::triggers::is_cmd_stub(&c);
        if !still && stub {
            let _ = command::del(&c);
        }
    }
    for (mode, lhs) in stubs {
        // Another lazy plugin may still wait on the key; and a plugin loaded
        // earlier may have mapped it for real over the stub.
        let waited =
            with(|s| {
                s.plugins.iter().enumerate().any(|(other, p)| {
                    other != id
                        && p.status == Status::Ready
                        && (p.spec.keys.iter().any(|(m, k)| {
                            *k == lhs && crate::triggers::modes_of(std::slice::from_ref(m)).contains(&mode)
                        }) || p.keys.iter().any(|k| k.lhs == lhs && k.modes.contains(&mode)))
                })
            })
            .unwrap_or(false);
        if !waited && crate::triggers::is_stub(mode, &lhs) {
            let _ = keymap::del(mode, &lhs);
        }
    }
    let (gone, owners) = modules;
    if let Some(owners) = owners {
        for m in gone {
            let _ = owners.set(m, Value::Nil);
        }
    }
}

/// Map the plugin's keys for real (the ones with a right-hand side).
fn set_real_keys(id: usize) {
    let Some(keys) = with(|s| {
        s.plugins[id]
            .keys
            .iter()
            .filter_map(|k| {
                k.rhs.clone().map(|rhs| {
                    (k.lhs.clone(), k.modes.clone(), rhs, k.desc.clone(), k.silent, k.nowait, k.remap, k.expr)
                })
            })
            .collect::<Vec<_>>()
    }) else {
        return;
    };
    if keys.is_empty() {
        return;
    }
    let name = with(|s| s.plugins[id].spec.name.clone()).unwrap_or_default();
    let Ok(set) = wl_nvim::lua::vim_fn("keymap.set") else {
        return;
    };
    let lua = wl_nvim::lua::lua();
    for (lhs, modes, rhs, desc, silent, nowait, remap, expr) in keys {
        let res = (|| -> mlua::Result<()> {
            let opts = lua.create_table()?;
            opts.set("desc", desc)?;
            opts.set("silent", silent)?;
            opts.set("nowait", nowait)?;
            opts.set("remap", remap)?;
            opts.set("expr", expr)?;
            let modes: Vec<&str> = modes.iter().map(|m| m.as_str()).collect();
            set.call::<()>((modes, lhs.as_str(), rhs, opts))
        })();
        if let Err(e) = res {
            report(LoadError {
                plugin: name.clone(),
                phase: "keys",
                chunk: None,
                code: None,
                message: format!("{lhs}: {e}"),
            });
        }
    }
}

/// Load a plugin by name, now.
pub(crate) fn load_named(name: &str, reason: Reason) -> Result<(), String> {
    let id = with(|s| s.index.get(name).copied()).flatten().ok_or_else(|| format!("no plugin `{name}`"))?;
    match with(|s| s.plugins[id].status) {
        Some(Status::Missing) => Err(format!("`{name}` is not installed (:Abspm install)")),
        _ => {
            load(id, reason);
            Ok(())
        },
    }
}
