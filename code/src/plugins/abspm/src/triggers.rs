//! What loads a lazy plugin: an event, a filetype, a command, a key, a file
//! pattern, a language server, a project marker, a colorscheme, or a
//! `require` of one of its modules.
//!
//! Each trigger is one stand-in, shared by every plugin waiting on it: one
//! autocommand per event, one stub command per name, one stub mapping per
//! key. When it fires, the waiting plugins load and the original action is
//! replayed (the event re-fired for the autocommands they just defined, the
//! command re-run, the keys fed again) so the user never notices the
//! plugin wasn't there a moment earlier.

use std::collections::{BTreeMap, HashMap, HashSet};

use mlua::{Table, Value};
use wl_nvim::{
    Augroup, Autocmd, AutocmdArgs, Buffer, Command, CommandArgs, Complete, KeymapOpts, Mode, Nargs, autocmd, command,
    editor, keymap, vimscript,
};

use crate::manager::{self, Key, Reason, Status};
use crate::scan;

/// `"VeryLazy"` → `User VeryLazy`; `"BufEnter *.md"` → (`BufEnter`, `*.md`);
/// `"LazyFile"` → a file read or created.
fn parse_event(e: &str) -> Vec<(String, Option<String>)> {
    match e {
        "VeryLazy" => vec![("User".into(), Some("VeryLazy".into()))],
        "LazyFile" => ["BufReadPost", "BufNewFile", "BufWritePre"].iter().map(|e| (e.to_string(), None)).collect(),
        _ => match e.split_once(' ') {
            Some((ev, pat)) => vec![(ev.to_string(), Some(pat.trim().to_string()))],
            None => vec![(e.to_string(), None)],
        },
    }
}

/// Why an autocommand trigger loads its plugins.
#[derive(Clone)]
enum Why {
    Event(String),
    Ft,
    File(String),
    Colorscheme,
}

type EventKey = (String, Option<String>);

/// Register the triggers of these (lazy, ready) plugins.
pub(crate) fn register(group: Augroup, ids: &[usize]) {
    #[allow(clippy::type_complexity)]
    let Some((events, cmds, keys, lsp, roots)) = manager::with(|s| {
        let mut events: BTreeMap<EventKey, (Why, Vec<usize>)> = BTreeMap::new();
        let mut add = |key: EventKey, why: Why, id: usize| {
            let ids = &mut events.entry(key).or_insert_with(|| (why, Vec::new())).1;
            if !ids.contains(&id) {
                ids.push(id);
            }
        };
        let mut cmds: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut keys: HashMap<(Mode, String), KeymapOpts> = HashMap::new();
        let (mut lsp, mut roots) = (Vec::new(), Vec::new());
        for &id in ids {
            let p = &s.plugins[id];
            if !p.lazy || p.status != Status::Ready {
                continue;
            }
            for e in &p.spec.events {
                for key in parse_event(e) {
                    add(key, Why::Event(e.to_string()), id);
                }
            }
            for ft in &p.spec.fts {
                add(("FileType".into(), Some(ft.to_string())), Why::Ft, id);
            }
            for pat in &p.spec.files {
                for ev in ["BufReadPost", "BufNewFile"] {
                    add((ev.into(), Some(pat.to_string())), Why::File(pat.to_string()), id);
                }
            }
            for c in &p.colors {
                add(("ColorSchemePre".into(), Some(c.clone())), Why::Colorscheme, id);
            }
            for c in &p.spec.cmds {
                cmds.entry(c.to_string()).or_default().push(id);
            }
            for (modes, lhs) in &p.spec.keys {
                for m in modes_of(&[modes.to_string()]) {
                    keys.entry((m, lhs.to_string())).or_default();
                }
            }
            for k in &p.keys {
                for &m in &k.modes {
                    let opts = KeymapOpts { desc: k.desc.clone(), nowait: k.nowait, ..Default::default() };
                    keys.entry((m, k.lhs.clone())).or_insert(opts);
                }
            }
            if !p.spec.lsp.is_empty() {
                lsp.push(id);
            }
            if !p.spec.roots.is_empty() {
                roots.push(id);
            }
        }
        let mut fresh = Vec::new();
        for (name, owners) in &cmds {
            let all = s.cmds.entry(name.clone()).or_default();
            if all.is_empty() {
                fresh.push(name.clone());
            }
            all.extend(owners);
        }
        (events, fresh, keys, lsp, roots)
    }) else {
        return;
    };

    for ((event, pattern), (why, ids)) in events {
        let mut au = Autocmd::new([event.as_str()]).group(group).once().desc("abspm: load plugins");
        if let Some(p) = &pattern {
            au = au.pattern(p);
        }
        let res = au.create(move |args| {
            let reason = match &why {
                Why::Event(label) => Reason::Event(label.clone()),
                Why::Ft => Reason::Ft(args.matched.clone()),
                Why::File(pat) => Reason::File(pat.clone()),
                Why::Colorscheme => Reason::Colorscheme(args.matched.clone()),
            };
            let chain = chain_for(&args.event);
            load_and_refire(&ids, reason, &chain, &args);
        });
        if let Err(e) = res {
            manager::notify_error(&format!("[abspm] event trigger {event}: {e}"));
        }
    }
    for name in cmds {
        // A command that exists for real (a plugin loaded earlier defines it)
        // is not replaced by a stub.
        let real = command::list().is_ok_and(|l| l.iter().any(|i| i.name == name && i.definition != CMD_STUB));
        if !real {
            stub_command(name);
        }
    }
    for ((mode, lhs), opts) in keys {
        stub_key(mode, lhs, opts);
    }
    if !lsp.is_empty() {
        register_lsp(group, lsp);
    }
    if !roots.is_empty() {
        register_roots(group, roots);
    }
}

/// What to re-fire after loading on `event`: the event, and for `FileType`
/// also the reads that came before it (the plugin missed them).
fn chain_for(event: &str) -> Vec<&'static str> {
    match event {
        "FileType" => vec!["BufReadPre", "BufReadPost", "FileType"],
        "BufReadPost" => vec!["BufReadPre", "BufReadPost"],
        "BufNewFile" => vec!["BufNewFile"],
        "BufReadPre" => vec!["BufReadPre"],
        "BufWritePre" => vec!["BufWritePre"],
        "BufEnter" => vec!["BufEnter"],
        "LspAttach" => vec!["LspAttach"],
        _ => Vec::new(),
    }
}

/// Load the (still waiting) plugins, then fire the chain's events again
/// for the autocommands they just defined, with the same buffer and data;
/// after `FileType`, also their filetype plugins, indent and syntax.
fn load_and_refire(ids: &[usize], reason: Reason, chain: &[&str], args: &AutocmdArgs) {
    // The events to fire again: the chain, or the event itself. Not
    // `ColorSchemePre`: `:colorscheme` goes on and fires its own events.
    let single = [args.event.as_str()];
    let chain: &[&str] = match chain {
        [] if args.event == "ColorSchemePre" => &[],
        [] => &single,
        c => c,
    };
    // The groups there before: only the ones the plugins add are fired.
    let before = if chain.is_empty() { HashSet::new() } else { groups(chain) };
    let loaded: Vec<usize> = ids.iter().copied().filter(|&id| is_ready(id)).collect();
    for &id in &loaded {
        manager::load(id, reason.clone());
    }
    if loaded.is_empty() {
        return;
    }
    let ours = manager::with(|s| s.group).flatten();
    // `User` autocommands match a pattern (`VeryLazy`), not a buffer.
    let target = if args.event == "User" { Target::Pattern(&args.matched) } else { Target::Buffer(args.buf) };
    for event in chain {
        for g in groups(&[event]).difference(&before) {
            if Some(*g) != ours {
                fire(event, Some(*g), target, &args.data);
            }
        }
    }
    if chain.contains(&"FileType") && args.buf.is_valid() {
        let provides = |sub: &str| {
            manager::with(|s| loaded.iter().any(|&id| s.plugins[id].dir.join(sub).is_dir())).unwrap_or(false)
        };
        for (sub, group) in [("ftplugin", "filetypeplugin"), ("indent", "filetypeindent"), ("syntax", "syntaxset")] {
            if provides(sub)
                && let Ok(g) = Augroup::create(group, false)
            {
                fire("FileType", Some(g), Target::Buffer(args.buf), &wl_nvim::Value::Nil);
            }
        }
    }
}

/// One `LspAttach` autocommand for every plugin waiting on a server: it
/// loads the ones naming the server that attached.
fn register_lsp(group: Augroup, ids: Vec<usize>) {
    let res = Autocmd::new(["LspAttach"]).group(group).desc("abspm: load plugins for a language server").create(
        move |args| {
            let waiting: Vec<usize> = ids.iter().copied().filter(|&id| is_ready(id)).collect();
            if waiting.is_empty() {
                let _ = args.id.delete();
                return;
            }
            let Some(server) = client_name(&args.data) else {
                return;
            };
            let matching: Vec<usize> = manager::with(|s| {
                waiting.iter().copied().filter(|&id| s.plugins[id].spec.lsp.contains(&server)).collect()
            })
            .unwrap_or_default();
            load_and_refire(&matching, Reason::Lsp(server), &["LspAttach"], &args);
        },
    );
    if let Err(e) = res {
        manager::notify_error(&format!("[abspm] lsp trigger: {e}"));
    }
}

/// The name of the client in `LspAttach`'s data.
fn client_name(data: &wl_nvim::Value) -> Option<String> {
    let wl_nvim::Value::Dict(d) = data else {
        return None;
    };
    let id: i64 = d.get_as("client_id")?;
    wl_nvim::lua::lua()
        .load("local c = vim.lsp.get_client_by_id(...); return c and c.name")
        .set_name("=abspm.lsp")
        .call::<Option<String>>(id)
        .ok()
        .flatten()
}

/// Plugins waiting on a project marker: checked on entering a buffer and on
/// changing directory, upward from the file's directory and from the cwd.
fn register_roots(group: Augroup, ids: Vec<usize>) {
    let res = Autocmd::new(["BufEnter", "DirChanged"])
        .group(group)
        .desc("abspm: load plugins for a project")
        .create(move |args| {
            let waiting: Vec<usize> = ids.iter().copied().filter(|&id| is_ready(id)).collect();
            if waiting.is_empty() {
                let _ = args.id.delete();
                return;
            }
            let cwd = std::env::current_dir().ok();
            let mut starts = Vec::new();
            if args.event == "BufEnter" && !args.file.is_empty() {
                let file = std::path::Path::new(&args.file);
                let file =
                    if file.is_absolute() { file.to_path_buf() } else { cwd.clone().unwrap_or_default().join(file) };
                starts.extend(file.parent().map(|p| p.to_path_buf()));
            }
            starts.extend(cwd);
            let markers: Vec<(usize, Vec<String>)> =
                manager::with(|s| waiting.iter().map(|&id| (id, s.plugins[id].spec.roots.to_vec())).collect())
                    .unwrap_or_default();
            for (id, marks) in markers {
                let found = starts.iter().find_map(|start| {
                    start.ancestors().find_map(|dir| marks.iter().find(|m| dir.join(m).exists()).cloned())
                });
                if let Some(marker) = found {
                    // The buffer was read before the plugin was there.
                    let chain: &[&str] = if args.event == "BufEnter" && !args.file.is_empty() {
                        &["BufReadPre", "BufReadPost", "FileType", "BufEnter"]
                    } else {
                        &["DirChanged"]
                    };
                    load_and_refire(&[id], Reason::Root(marker.to_string()), chain, &args);
                }
            }
        });
    if let Err(e) = res {
        manager::notify_error(&format!("[abspm] root trigger: {e}"));
    }
}

fn is_ready(id: usize) -> bool {
    manager::with(|s| s.plugins[id].status == Status::Ready).unwrap_or(false)
}

/// The groups with autocommands for these events now.
fn groups(events: &[&str]) -> HashSet<Augroup> {
    autocmd::list(events.iter().copied())
        .map(|l| l.into_iter().filter_map(|a| a.group).collect())
        .unwrap_or_default()
}

/// Where a re-fired event happens.
#[derive(Clone, Copy)]
enum Target<'a> {
    Buffer(Buffer),
    Pattern(&'a str),
}

fn fire(event: &str, group: Option<Augroup>, target: Target<'_>, data: &wl_nvim::Value) {
    let mut exec = autocmd::Exec::new(event).modeline(false);
    if let Some(g) = group {
        exec = exec.group(g);
    }
    match target {
        Target::Buffer(buf) if buf.is_valid() => exec = exec.buffer(buf),
        Target::Pattern(p) if !p.is_empty() => exec = exec.pattern(p),
        _ => {},
    }
    if !matches!(data, wl_nvim::Value::Nil) {
        exec = exec.data(data.clone());
    }
    if let Err(e) = exec.run() {
        manager::notify_error(&format!("[abspm] re-firing {event}: {e}"));
    }
}

/// The description of a command stub: how abspm tells its own stub from the
/// real command a plugin defined over it.
pub(crate) const CMD_STUB: &str = "abspm: load the plugin providing it";

/// A stand-in for `:name`: loads its plugins, then runs the command as typed.
fn stub_command(name: String) {
    let complete_name = name.clone();
    let res = Command::new(&name)
        .nargs(Nargs::Any)
        .bang()
        .range()
        // A range the real command may count in buffers, tabs, …: not
        // checked against this buffer's lines before the plugin is there.
        .addr(wl_nvim::Addr::Other)
        .desc(CMD_STUB)
        .complete(Complete::Fn(Box::new(move |_lead, line, _pos| {
            load_for_cmd(&complete_name);
            vimscript::call::<Vec<String>>("getcompletion", (line, "cmdline")).unwrap_or_default()
        })))
        .create({
            let name = name.clone();
            move |args| run_cmd(&name, &args)
        });
    if let Err(e) = res {
        manager::notify_error(&format!("[abspm] command trigger :{name}: {e}"));
    }
}

fn load_for_cmd(name: &str) {
    let ids = manager::with(|s| s.cmds.get(name).cloned().unwrap_or_default()).unwrap_or_default();
    for id in ids {
        manager::load(id, Reason::Cmd(name.to_string()));
    }
}

/// Whether `:name` is (still) abspm's stub.
pub(crate) fn is_cmd_stub(name: &str) -> bool {
    command::list().is_ok_and(|l| l.iter().any(|i| i.name == name && i.definition == CMD_STUB))
}

fn run_cmd(name: &str, args: &CommandArgs) {
    load_for_cmd(name);
    // Still the stub: what provides it isn't there (not installed, or its
    // scripts failed). Running it again would only call this stub again.
    if is_cmd_stub(name) {
        let owners = manager::with(|s| {
            s.cmds.get(name).map(|ids| ids.iter().map(|&i| s.plugins[i].spec.name.clone()).collect::<Vec<_>>())
        })
        .flatten()
        .unwrap_or_default();
        let from = if owners.is_empty() { "its plugin".to_string() } else { owners.join(", ") };
        editor::err_writeln(&format!(":{name} comes from {from}, which did not define it (not installed? :Abspm)"));
        return;
    }
    let range = match args.range {
        2 => format!("{},{}", args.line1, args.line2),
        1 => args.line1.to_string(),
        _ => String::new(),
    };
    let line = format!("{} {range}{name}{} {}", args.mods, if args.bang { "!" } else { "" }, args.args);
    if let Err(e) = vimscript::command(line.trim()) {
        editor::err_writeln(&e.to_string());
    }
}

/// A stand-in mapping: loads the plugins waiting on the key (whose load
/// maps it for real), then feeds the key again.
fn stub_key(mode: Mode, lhs: String, mut opts: KeymapOpts) {
    opts.silent = true;
    let key = lhs.clone();
    let res = keymap::set_fn(mode, &key, &opts, move || {
        let ids = manager::with(|s| {
            s.plugins
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    p.status == Status::Ready
                        && (p.spec.keys.iter().any(|(m, k)| *k == lhs && modes_of(&[m.to_string()]).contains(&mode))
                            || p.keys.iter().any(|k| k.lhs == lhs && k.modes.contains(&mode)))
                })
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        // A stub nothing waits on any more (loaded another way) must not
        // feed itself forever.
        let _ = keymap::del(mode, &lhs);
        for id in ids {
            manager::load(id, Reason::Key(lhs.clone()));
        }
        replay(&lhs, mode);
    });
    match res {
        Ok(()) => remember_stub(mode, &key),
        Err(e) => manager::notify_error(&format!("[abspm] key trigger: {e}")),
    }
}

thread_local! {
    // `ManuallyDrop`: Lua values must not be released after Lua is gone.
    static STUBS: std::mem::ManuallyDrop<std::cell::RefCell<Option<Table>>> =
        const { std::mem::ManuallyDrop::new(std::cell::RefCell::new(None)) };
}

/// The callback a mapping has now (`maparg(…).callback`), if any.
fn mapping_callback(mode: Mode, lhs: &str) -> Value {
    wl_nvim::lua::lua()
        .load("local lhs, mode = ...; return vim.fn.maparg(lhs, mode, false, true).callback")
        .set_name("=abspm.maparg")
        .call::<Value>((lhs, mode.as_str()))
        .unwrap_or(Value::Nil)
}

/// Remember a key stub by its callback, to tell it later from a real
/// mapping a plugin put over it.
fn remember_stub(mode: Mode, lhs: &str) {
    let cb = mapping_callback(mode, lhs);
    let Ok(lua_key) = wl_nvim::lua::lua().create_string(format!("{}\0{lhs}", mode.as_str())) else {
        return;
    };
    STUBS.with(|s| {
        let mut s = s.borrow_mut();
        if s.is_none() {
            *s = wl_nvim::lua::lua().create_table().ok();
        }
        if let Some(t) = s.as_ref() {
            let _ = t.set(lua_key, cb);
        }
    });
}

/// Whether `lhs` in `mode` is still abspm's stub (not a real mapping).
pub(crate) fn is_stub(mode: Mode, lhs: &str) -> bool {
    let now = mapping_callback(mode, lhs);
    if now.is_nil() {
        return false;
    }
    let key = format!("{}\0{lhs}", mode.as_str());
    STUBS
        .with(|s| s.borrow().as_ref().and_then(|t| t.get::<Value>(key).ok()))
        .is_some_and(|stub| stub == now)
}

/// Put `lhs` back in front of the typeahead, as if typed again (now mapped
/// for real), with what was typed before it: the register (`"a`), the count
/// (`3`), and in Operator-pending mode the operator (`d`), which the stub's
/// empty motion just ended. Through Lua: the raw form of `<Ignore>` and
/// other special keys is not UTF-8, so it can't travel as a Rust `String`.
fn replay(lhs: &str, mode: Mode) {
    let res = wl_nvim::lua::lua()
        .load(
            r#"
local lhs, op_pending = ...
local clip = vim.o.clipboard
local default = clip:find("unnamedplus") and "+" or clip:find("unnamed") and "*" or '"'
local reg = vim.v.register
local prefix = (reg ~= "" and reg ~= default) and ('"' .. reg) or ""
if vim.v.count > 0 then
  prefix = prefix .. vim.v.count
end
if op_pending then
  prefix = prefix .. vim.v.operator
end
vim.api.nvim_feedkeys(vim.keycode("<Ignore>" .. prefix .. lhs), "i", false)
"#,
        )
        .set_name("=abspm.replay")
        .call::<()>((lhs, mode == Mode::OperatorPending));
    if let Err(e) = res {
        manager::notify_error(&format!("[abspm] replaying {lhs}: {e}"));
    }
}

/// Read a keys chunk's list (which-key's format) into [`Key`]s.
pub(crate) fn parse_keys(list: &Table) -> Vec<Key> {
    let mut keys = Vec::new();
    for entry in list.sequence_values::<Value>().filter_map(Result::ok) {
        let Value::Table(t) = entry else {
            continue;
        };
        // which-key group labels (`{ "<leader>l", group = "LSP" }`) map nothing.
        if !matches!(t.get::<Value>("group"), Ok(Value::Nil)) {
            continue;
        }
        let Ok(lhs) = t.get::<String>(1) else {
            continue;
        };
        let rhs = match t.get::<Value>(2) {
            Ok(Value::Nil) | Err(_) => None,
            Ok(v) => Some(v),
        };
        let modes = match t.get::<Value>("mode") {
            Ok(Value::String(s)) => modes_of(&[s.to_string_lossy()]),
            Ok(Value::Table(list)) => {
                modes_of(&list.sequence_values::<String>().filter_map(Result::ok).collect::<Vec<_>>())
            },
            _ => vec![Mode::Normal],
        };
        let flag = |k: &str| t.get::<Option<bool>>(k).ok().flatten().unwrap_or(false);
        keys.push(Key {
            lhs,
            modes,
            rhs,
            desc: t.get::<Option<String>>("desc").ok().flatten(),
            silent: t.get::<Option<bool>>("silent").ok().flatten().unwrap_or(true),
            nowait: flag("nowait"),
            remap: flag("remap"),
            expr: flag("expr"),
        });
    }
    keys
}

/// `"nx"` or `{ "n", "x" }` → modes.
pub(crate) fn modes_of(specs: &[String]) -> Vec<Mode> {
    let mut modes = Vec::new();
    for s in specs {
        let parts: Vec<String> = if s.len() > 1 && s.chars().all(|c| c.is_ascii_alphabetic()) {
            s.chars().map(String::from).collect()
        } else {
            vec![s.clone()]
        };
        for p in parts {
            if let Ok(m) = p.parse::<Mode>()
                && !modes.contains(&m)
            {
                modes.push(m);
            }
        }
    }
    if modes.is_empty() {
        modes.push(Mode::Normal);
    }
    modes
}

/// The `require` hook: a `package.loaders` entry that, for a module of a
/// plugin not loaded yet, loads the plugin and hands back the module.
///
/// It is the last loader: a module anything on the runtimepath (or
/// `package.path`) has is never taken over, even if a lazy plugin ships one
/// by the same name (goto-preview has a `lua/vim/`). What runs on a miss is
/// a Lua table lookup on the module's first segment; only a hit crosses
/// into Rust.
pub(crate) fn install_require_hook() -> mlua::Result<Table> {
    let lua = wl_nvim::lua::lua();
    let owners = lua.create_table()?;
    manager::with(|s| {
        for m in s.modules.keys() {
            let _ = owners.set(m.as_str(), true);
        }
    });
    let on_require = lua.create_function(|_, modname: String| Ok(load_for_module(&modname)))?;
    let hook: mlua::Function = lua
        .load(
            r#"
local owners, on_require = ...
local function loader(modname)
  local top = modname:match("^[^./]+")
  if not (top and owners[top]) or not on_require(modname) then
    return nil
  end
  -- Its config may have required this very module already (`setup()`):
  -- hand that instance back. Running the file again would make a fresh,
  -- unconfigured module and replace the configured one.
  local loaded = package.loaded[modname]
  if loaded ~= nil then
    return function()
      return loaded
    end
  end
  -- Its plugin is on the runtimepath now: let the other loaders find it.
  for _, l in ipairs(package.loaders) do
    if l ~= loader then
      local found = l(modname)
      if type(found) == "function" then
        return found
      end
    end
  end
end
table.insert(package.loaders, loader)
"#,
        )
        .set_name("=abspm.require")
        .into_function()?;
    hook.call::<()>((owners.clone(), on_require))?;
    Ok(owners)
}

/// Load the plugin providing `modname`; whether one was loaded. Only a
/// plugin with the module's very file counts: sharing the first segment is
/// not enough (`mini.icons` and `mini.comment` share `mini`; goto-preview
/// ships `lua/telescope/_extensions/`, which must not make it the answer to
/// `pcall(require, "telescope")`).
fn load_for_module(modname: &str) -> bool {
    let top = modname.split(['.', '/']).next().unwrap_or(modname);
    let candidates = manager::with(|s| {
        s.modules
            .get(top)
            .map(|ids| ids.iter().map(|&id| (id, s.plugins[id].dir.clone())).collect::<Vec<_>>())
    })
    .flatten()
    .unwrap_or_default();
    let Some(id) = candidates.iter().find(|(_, dir)| scan::has_module(dir, modname)).map(|(id, _)| *id) else {
        return false;
    };
    manager::load(id, Reason::Module(modname.to_string()));
    true
}
