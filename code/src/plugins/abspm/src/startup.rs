//! Startup: from the declared specs to a running session (the steps listed
//! in the crate docs), and arming plugins that become ready later.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use wl_nvim::{Augroup, Autocmd, autocmd, editor, option};

use crate::graph::Graph;
use crate::lock::Lockfile;
use crate::luaspec;
use crate::manager::{self, LoadError, Plugin, Reason, State, Status};
use crate::registry::Registry;
use crate::spec::{Lua, Source, Spec};
use crate::{Config, lua_api, ops, rtp, scan, triggers, ui};

/// Take over plugin loading: install what is missing, arm the lazy
/// plugins' triggers, load the eager ones. Call it once, from the init
/// file. Errors in single plugins are reported, not returned.
pub fn setup(cfg: Config, registry: Registry) -> Result<(), String> {
    let t0 = Instant::now();
    if manager::with(|_| ()).is_some() {
        return Err("abspm is already set up".into());
    }
    let (specs, problems) = collect(registry);
    let graph = Graph::resolve(specs);
    let order = graph.startup_order();

    let lock = Lockfile::read(&cfg.lockfile).unwrap_or_else(|e| {
        manager::notify_error(&format!("[abspm] lockfile {}: {e}", cfg.lockfile.display()));
        Lockfile::frozen(&cfg.lockfile)
    });

    if cfg.bytecode_cache {
        let _ = wl_nvim::lua::lua().load("vim.loader.enable()").exec();
    }
    if cfg.reset_rtp {
        rtp::reset(&cfg.rtp_prepend).map_err(|e| format!("runtimepath: {e}"))?;
    }
    // abspm sources plugin scripts itself, in its own order.
    option::set("loadplugins", false).map_err(|e| e.to_string())?;

    let plugins: Vec<Plugin> = graph
        .nodes
        .into_iter()
        .map(|n| {
            let dir = match &n.spec.source {
                Source::Git(_) => cfg.root.join(&n.spec.name),
                Source::Dir(d) => PathBuf::from(d),
            };
            let status = if dir.is_dir() { Status::Ready } else { Status::Missing };
            let build_pending = dir.join(manager::BUILD_MARKER).exists();
            Plugin {
                spec: n.spec,
                dir,
                deps: n.deps,
                lazy: n.lazy,
                implicit: n.implicit,
                status,
                reason: None,
                time: Duration::ZERO,
                error: None,
                modules: Vec::new(),
                colors: Vec::new(),
                keys: Vec::new(),
                build_pending,
            }
        })
        .collect();
    let disabled = cfg.disabled_builtins.clone();
    let install = cfg.install_missing;
    manager::install_state(State {
        cfg,
        plugins,
        index: graph.index,
        modules: Default::default(),
        owners: None,
        cmds: Default::default(),
        lock,
        started: false,
        startup_time: Duration::ZERO,
        group: None,
        spec_errors: graph.errors.clone(),
        declared: graph.declared.clone(),
        specs_complete: problems.iter().all(|p| p.phase != "spec"),
    });
    for e in &graph.errors {
        manager::notify_error(&format!("[abspm] {e}"));
    }
    for p in problems {
        manager::report(p);
    }
    if let Some(e) = manager::with(|s| s.lock.import_error().map(str::to_string)).flatten() {
        manager::notify_error(&format!("[abspm] not imported (unreadable): {e}"));
    }
    if let Some(old) = manager::with(|s| s.lock.imported().map(|p| p.display().to_string())).flatten() {
        manager::notify_info(&format!("[abspm] imported {old} into {}", cfg_lock_path()));
        ops::save_lock();
    }

    if install {
        let missing = ops::targets(ops::Kind::Install, &[]).unwrap_or_default();
        if !missing.is_empty() {
            ops::install_blocking(&missing);
        }
    }

    let group = Augroup::create("abspm", true).map_err(|e| e.to_string())?;
    manager::with(|s| s.group = Some(group));
    let ready: Vec<usize> =
        manager::with(|s| (0..s.plugins.len()).filter(|&i| s.plugins[i].status == Status::Ready).collect())
            .unwrap_or_default();
    // The hook first: arming fills the table it reads.
    match triggers::install_require_hook() {
        Ok(owners) => {
            manager::with(|s| s.owners = Some(owners));
        },
        Err(e) => manager::notify_error(&format!("[abspm] require hook: {e}")),
    }
    arm(&ready);

    source_runtime(&disabled);
    for id in order {
        manager::load(id, Reason::Startup);
    }
    for dir in rtp::entries().iter().filter(|e| e.ends_with("after")) {
        for script in scan::scripts(dir, "plugin") {
            if let Err(e) = rtp::source(&script) {
                manager::notify_error(&format!("[abspm] {e}"));
            }
        }
    }
    manager::with(|s| {
        s.started = true;
        s.startup_time = t0.elapsed();
    });

    very_lazy();
    ui::register_command().map_err(|e| format!(":Abspm: {e}"))?;
    if let Err(e) = lua_api::register() {
        manager::notify_error(&format!("[abspm] require('abspm'): {e}"));
    }
    Ok(())
}

/// Make ready plugins loadable on demand: their modules join the `require`
/// hook, lazy ones get their key lists read, `ftdetect/` sourced and
/// triggers registered.
pub(crate) fn arm(ids: &[usize]) {
    let lua = wl_nvim::lua::lua();
    let mut ftdetect = Vec::new();
    let mut lazy_ids = Vec::new();
    for &id in ids {
        let Some((name, dir, lazy, key_chunk)) = manager::with(|s| {
            let p = &s.plugins[id];
            (p.spec.name.clone(), p.dir.clone(), p.lazy, p.spec.key_specs.clone())
        }) else {
            continue;
        };
        let modules = scan::modules(&dir);
        let colors = if lazy { scan::colorschemes(&dir) } else { Vec::new() };
        let keys = if lazy {
            key_chunk
                .and_then(|c| manager::eval_chunk(&lua, &name, "keys", &c))
                .map(|t| triggers::parse_keys(&t))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let owners = manager::with(|s| {
            for m in &modules {
                let owners = s.modules.entry(m.clone()).or_default();
                if !owners.contains(&id) {
                    owners.push(id);
                }
            }
            let p = &mut s.plugins[id];
            p.modules = modules.clone();
            p.colors = colors;
            p.keys = keys;
            s.owners.clone()
        })
        .flatten();
        if let Some(owners) = owners {
            for m in &modules {
                let _ = owners.set(m.as_str(), true);
            }
        }
        if lazy {
            ftdetect.extend(scan::scripts(&dir, "ftdetect"));
            lazy_ids.push(id);
        }
    }
    if let Err(e) = rtp::source_ftdetect(&ftdetect) {
        manager::notify_error(&format!("[abspm] ftdetect: {e}"));
    }
    if let Some(group) = manager::with(|s| s.group).flatten() {
        triggers::register(group, &lazy_ids);
    }
}

/// `plugin/` scripts of what is on 'runtimepath' and isn't a plugin
/// (Neovim's runtime, the user's config), minus the disabled built-ins.
fn source_runtime(disabled: &[String]) {
    let plugins: HashSet<PathBuf> =
        manager::with(|s| s.plugins.iter().map(|p| p.dir.clone()).collect()).unwrap_or_default();
    for dir in rtp::entries() {
        if plugins.contains(&dir) || dir.ends_with("after") {
            continue;
        }
        for script in scan::scripts(&dir, "plugin") {
            let stem = script.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if disabled.iter().any(|d| d == stem) {
                continue;
            }
            if let Err(e) = rtp::source(&script) {
                manager::notify_error(&format!("[abspm] {e}"));
            }
        }
    }
}

/// `User VeryLazy`, once Neovim has entered (and drawn) its first screen.
fn very_lazy() {
    let fire = || {
        let _ = wl_nvim::lua::schedule(|| {
            let _ = autocmd::Exec::new("User").pattern("VeryLazy").modeline(false).run();
        });
    };
    if editor::vvar::<i64>("vim_did_enter").unwrap_or(0) == 1 {
        fire();
    } else {
        let _ = Autocmd::new(["VimEnter"]).once().desc("abspm: VeryLazy").create(move |_| fire());
    }
}

fn cfg_lock_path() -> String {
    manager::with(|s| s.lock.path().display().to_string()).unwrap_or_default()
}

/// Every spec: parsed from the Lua files, then the Rust ones; those whose
/// `cond` is false are left out. Problems are returned to be reported once
/// the state (and its error hook) is there.
fn collect(registry: Registry) -> (Vec<Spec>, Vec<LoadError>) {
    let mut specs = Vec::new();
    let mut problems = Vec::new();
    for chunk in registry.lua {
        let code = (chunk.code)();
        match luaspec::parse(&code, chunk) {
            Ok(found) => specs.extend(found),
            Err(e) => problems.push(LoadError {
                plugin: chunk.name.to_string(),
                phase: "spec",
                chunk: Some(chunk),
                message: format!("[string \"plugin:{}\"]:{}: {}", chunk.name, e.line, e.message),
                code: Some(code),
            }),
        }
    }
    // Rust specs, with the dependencies declared in full inside them.
    fn flatten(mut spec: Spec, out: &mut Vec<Spec>) {
        for dep in std::mem::take(&mut spec.dependencies) {
            flatten(dep, out);
        }
        out.push(spec);
    }
    for spec in registry.rust {
        flatten(spec, &mut specs);
    }
    for spec in &mut specs {
        if let Some(cond) = spec.cond.take() {
            match eval_cond(&spec.name, &cond) {
                Ok(keep) => spec.enabled &= keep,
                Err(message) => problems.push(LoadError {
                    plugin: spec.name.clone(),
                    phase: "cond",
                    chunk: cond.chunk(),
                    code: None,
                    message,
                }),
            }
        }
    }
    (specs, problems)
}

/// A `cond`: a boolean, or a function returning one.
fn eval_cond(name: &str, cond: &Lua) -> Result<bool, String> {
    let lua = wl_nvim::lua::lua();
    let value: mlua::Value =
        lua.load(cond.code()).set_name(format!("plugin:{name}")).eval().map_err(|e| e.to_string())?;
    match value {
        mlua::Value::Function(f) => f.call::<bool>(()).map_err(|e| e.to_string()),
        mlua::Value::Boolean(b) => Ok(b),
        mlua::Value::Nil => Ok(false),
        other => Err(format!("`cond` gave a {}, not a boolean", other.type_name())),
    }
}
