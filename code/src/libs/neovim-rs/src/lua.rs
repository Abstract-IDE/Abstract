//! The Lua fallback: what Neovim offers only to Lua, or what the C path
//! can't do yet.
//!
//! - [`schedule`] / [`defer`]: Neovim doesn't export `vim.schedule`'s C
//!   function, so even nvim-oxi calls the Lua one.
//! - [`Timer`]: libuv timers, through `vim.uv`.
//! - [`background`]: work on a thread, its answer on the main loop.
//! - [`FsWatch`]: told when a file or directory changes, through `vim.uv`.
//! - [`notify`]: `vim.notify`, which plugins replace.
//! - expr mappings and keymap listing with descriptions (see
//!   [`crate::keymap`]).
//! - [`lua`] / [`vim_fn`]: the host's Lua itself, for Lua-only APIs and
//!   plugins (treesitter, `vim.filetype`, ...).
//!
//! Everything else in this crate is a C call.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{TryRecvError, channel};

use mlua::{Function, Table};

use crate::Buffer;
use crate::error::{Error, Result};
use crate::keymap::{KeymapInfo, KeymapOpts};

thread_local! {
    // `ManuallyDrop`: never release Lua values from a thread-exit destructor,
    // after Neovim has shut Lua down.
    static FNS: ManuallyDrop<RefCell<HashMap<&'static str, Function>>> = ManuallyDrop::new(RefCell::new(HashMap::new()));
}

/// The host's Lua (Neovim's own state).
pub fn lua() -> mlua::Lua {
    nvim_oxi::mlua::lua()
}

/// The global `vim` table.
pub fn vim() -> Result<Table> {
    Ok(lua().globals().get("vim")?)
}

/// The function at `path` under `vim` (`"schedule"`, `"keymap.set"`,
/// `"treesitter.start"`), looked up once per path.
pub fn vim_fn(path: &'static str) -> Result<Function> {
    if let Some(f) = FNS.with(|m| m.borrow().get(path).cloned()) {
        return Ok(f);
    }
    let mut table = vim()?;
    let mut parts = path.split('.').peekable();
    let f = loop {
        let part = parts.next().ok_or_else(|| Error::invalid("empty vim function path"))?;
        if parts.peek().is_none() {
            break table.get::<Function>(part)?;
        }
        table = table.get::<Table>(part)?;
    };
    FNS.with(|m| m.borrow_mut().insert(path, f.clone()));
    Ok(f)
}

/// A Lua function calling `f` once (later calls do nothing).
fn once(f: impl FnOnce() + 'static) -> Result<Function> {
    let slot = RefCell::new(Some(f));
    Ok(lua().create_function(move |_, ()| {
        if let Some(f) = slot.borrow_mut().take() {
            f();
        }
        Ok(())
    })?)
}

/// Run `f` soon, on the main loop, outside the current callback (and its
/// text lock or fast-event context).
pub fn schedule(f: impl FnOnce() + 'static) -> Result<()> {
    vim_fn("schedule")?.call::<()>(once(f)?)?;
    Ok(())
}

/// Run `f` on the main loop after `ms` milliseconds.
pub fn defer(ms: u64, f: impl FnOnce() + 'static) -> Result<()> {
    vim_fn("defer_fn")?.call::<()>((once(f)?, ms))?;
    Ok(())
}

/// Notify through `vim.notify` (whatever plugin provides it). Looked up on
/// each call, not cached: plugins replace `vim.notify` after startup.
pub fn notify(msg: &str, level: Level) -> Result<()> {
    vim()?.get::<Function>("notify")?.call::<()>((msg, level as i64))?;
    Ok(())
}

/// [`notify`] with a title (`vim.notify(msg, level, { title = title })`).
pub fn notify_titled(msg: &str, level: Level, title: &str) -> Result<()> {
    let opts = lua().create_table()?;
    opts.set("title", title)?;
    vim()?.get::<Function>("notify")?.call::<()>((msg, level as i64, opts))?;
    Ok(())
}

/// `vim.log.levels`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    Trace = 0,
    Debug = 1,
    #[default]
    Info = 2,
    Warn = 3,
    Error = 4,
    Off = 5,
}

// -----------------------------------------------------------------------------
// Timers
// -----------------------------------------------------------------------------

const TIMER_LUA: &str = r#"
local uv = vim.uv or vim.loop
return {
  start = function(delay, rep, cb)
    local t = uv.new_timer()
    -- uv callbacks run in a fast-event context: hop to the main loop.
    t:start(delay, rep, vim.schedule_wrap(cb))
    return t
  end,
  stop = function(t) t:stop() end,
  close = function(t) if not t:is_closing() then t:stop() t:close() end end,
}
"#;

fn timer_fn(name: &str) -> Result<Function> {
    thread_local! {
        static T: ManuallyDrop<RefCell<Option<Table>>> = const { ManuallyDrop::new(RefCell::new(None)) };
    }
    let table = match T.with(|t| t.borrow().clone()) {
        Some(t) => t,
        None => {
            let t: Table = lua().load(TIMER_LUA).set_name("neovim-rs/timer").eval()?;
            T.with(|slot| *slot.borrow_mut() = Some(t.clone()));
            t
        },
    };
    Ok(table.get(name)?)
}

/// A libuv timer whose callback runs on the main loop. Stopped and closed
/// when dropped.
pub struct Timer {
    handle: mlua::Value,
    active: Rc<Cell<bool>>,
    closed: Cell<bool>,
}

impl Timer {
    /// Call `f` after `delay_ms`, then every `repeat_ms` (0: once).
    pub fn start(delay_ms: u64, repeat_ms: u64, f: impl Fn() + 'static) -> Result<Self> {
        let active = Rc::new(Cell::new(true));
        let alive = active.clone();
        let once = repeat_ms == 0;
        let cb = lua().create_function(move |_, ()| {
            // A tick already queued when the timer was stopped is dropped.
            if alive.get() {
                if once {
                    alive.set(false);
                }
                f();
            }
            Ok(())
        })?;
        let handle: mlua::Value = timer_fn("start")?.call((delay_ms, repeat_ms, cb))?;
        Ok(Self { handle, active, closed: Cell::new(false) })
    }

    pub fn once(ms: u64, f: impl Fn() + 'static) -> Result<Self> {
        Self::start(ms, 0, f)
    }

    pub fn interval(ms: u64, f: impl Fn() + 'static) -> Result<Self> {
        Self::start(ms, ms, f)
    }

    pub fn is_active(&self) -> bool {
        self.active.get()
    }

    /// Stop it: no callback runs after this, even one already queued.
    pub fn stop(&self) -> Result<()> {
        self.active.set(false);
        if !self.closed.get() {
            timer_fn("stop")?.call::<()>(&self.handle)?;
        }
        Ok(())
    }

    /// Stop and release it.
    pub fn close(&self) -> Result<()> {
        self.active.set(false);
        if !self.closed.replace(true) {
            timer_fn("close")?.call::<()>(&self.handle)?;
        }
        Ok(())
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

// -----------------------------------------------------------------------------
// Threads and files
// -----------------------------------------------------------------------------

/// Run `work` on a thread of its own, then `done` with its answer on the main
/// loop. `done` is not called when `work` panics.
pub fn background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(T) + 'static,
) -> Result<()> {
    /// How often the answer is looked for.
    const POLL_MS: u64 = 5;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    // The timer holds itself, until it has the answer.
    let timer: Rc<RefCell<Option<Timer>>> = Rc::default();
    let (slot, done) = (timer.clone(), Cell::new(Some(done)));
    *timer.borrow_mut() = Some(Timer::interval(POLL_MS, move || {
        let answer = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            answer => answer.ok(),
        };
        // Not dropped here: this is its callback.
        if let Some(timer) = slot.borrow_mut().take() {
            let _ = timer.close();
            let _ = schedule(move || drop(timer));
        }
        if let (Some(answer), Some(done)) = (answer, done.take()) {
            done(answer);
        }
    })?);
    Ok(())
}

const WATCH_LUA: &str = r#"
local path, cb = ...
local w = assert(vim.uv.new_fs_event())
local ok, err = w:start(path, {}, vim.schedule_wrap(function(e, name) if not e then cb(name) end end))
if not ok then w:close() error(err) end
return function() if not w:is_closing() then w:stop() w:close() end end
"#;

/// Watches a file, or what is directly in a directory, until dropped.
pub struct FsWatch {
    stop: Function,
    active: Rc<Cell<bool>>,
}

impl FsWatch {
    /// Call `f`, on the main loop, when something at `path` changes: with
    /// the name of what did, when the system says. One change may come as
    /// several calls.
    pub fn start(path: &Path, f: impl Fn(Option<&str>) + 'static) -> Result<Self> {
        let active = Rc::new(Cell::new(true));
        let alive = active.clone();
        let l = lua();
        let cb = l.create_function(move |_, name: Option<mlua::String>| {
            if alive.get() {
                f(name.map(|n| n.to_string_lossy()).as_deref());
            }
            Ok(())
        })?;
        let path = l.create_string(path.as_os_str().as_encoded_bytes())?;
        let stop = l.load(WATCH_LUA).set_name("neovim-rs/watch").call((path, cb))?;
        Ok(Self { stop, active })
    }
}

impl Drop for FsWatch {
    fn drop(&mut self) {
        self.active.set(false);
        let _ = self.stop.call::<()>(());
    }
}

// -----------------------------------------------------------------------------
// Keymaps (see `crate::keymap`)
// -----------------------------------------------------------------------------

pub(crate) fn keymap_set_expr(
    buf: Option<Buffer>,
    mode: &str,
    lhs: &str,
    opts: &KeymapOpts,
    f: impl Fn() -> String + 'static,
) -> Result<()> {
    let l = lua();
    let func = l.create_function(move |_, ()| Ok(f()))?;
    let o = l.create_table()?;
    if let Some(b) = buf {
        o.set("buffer", b.id())?;
    }
    o.set("remap", !opts.noremap)?;
    o.set("silent", opts.silent)?;
    o.set("nowait", opts.nowait)?;
    o.set("unique", opts.unique)?;
    if let Some(d) = &opts.desc {
        o.set("desc", d.as_str())?;
    }
    o.set("expr", true)?;
    o.set("replace_keycodes", true)?;
    vim_fn("keymap.set")?.call::<()>((mode, lhs, func, o))?;
    Ok(())
}

/// The mapping of `lhs` that is `buf`'s own, as `maparg()` gives it.
pub(crate) fn buffer_mapping(buf: Buffer, mode: &str, lhs: &str) -> Result<Option<Table>> {
    let get = "local buf, lhs, mode = ... return vim.api.nvim_buf_call(buf, function() return vim.fn.maparg(lhs, mode, false, true) end)";
    let map: Table = lua().load(get).call((buf.id(), lhs, mode))?;
    Ok((map.get::<Option<i64>>("buffer")? == Some(1)).then_some(map))
}

/// Set a mapping [`buffer_mapping`] gave again.
pub(crate) fn restore_mapping(buf: Buffer, map: Table) -> Result<()> {
    let set = "local buf, map = ... vim.api.nvim_buf_call(buf, function() vim.fn.mapset(map) end)";
    Ok(lua().load(set).call((buf.id(), map))?)
}

const COPY_MAPPING: &str = r#"
local mode, lhs, to = ...
local map = vim.fn.maparg(lhs, mode, false, true)
if not map.lhs then
  return false
end
-- Neovim doesn't map again a rhs that starts with its own lhs: under another
-- name, it has to be told.
if map.noremap == 0 and map.rhs then
  local rhs = vim.fn.keytrans(vim.api.nvim_replace_termcodes(map.rhs, true, true, true))
  map.noremap = vim.startswith(rhs, vim.fn.keytrans(map.lhsraw)) and 1 or 0
end
map.lhs, map.lhsraw, map.lhsrawalt = to, vim.api.nvim_replace_termcodes(to, true, true, true), nil
map.buffer = 0
vim.fn.mapset(mode, false, map)
return true
"#;

/// See [`crate::keymap::copy`].
pub(crate) fn copy_mapping(mode: &str, lhs: &str, to: &str) -> Result<bool> {
    Ok(lua().load(COPY_MAPPING).set_name("neovim-rs/copy_mapping").call((mode, lhs, to))?)
}

/// Let things happen until a key is waiting to be read, `ms` at most.
/// Whether one is.
pub(crate) fn wait_for_key(ms: u64) -> Result<bool> {
    let wait = "local ms = ... return (vim.wait(ms, function() return vim.fn.getchar(1) ~= 0 end, 10))";
    Ok(lua().load(wait).call(ms)?)
}

/// Draw what has changed, now.
pub(crate) fn flush() -> Result<()> {
    Ok(lua().load("vim.api.nvim__redraw({ valid = true, cursor = true, flush = true })").exec()?)
}

/// The mappings of a mode: a buffer's own, or the global ones.
pub(crate) fn keymaps(buf: Option<Buffer>, mode: &str) -> Result<Vec<KeymapInfo>> {
    let api: Table = vim()?.get("api")?;
    let maps: Vec<Table> = match buf {
        Some(b) => api.get::<Function>("nvim_buf_get_keymap")?.call((b.id(), mode))?,
        None => api.get::<Function>("nvim_get_keymap")?.call(mode)?,
    };
    let keytrans = vim_fn("fn.keytrans")?;
    let flag = |t: &Table, k: &str| t.get::<i64>(k).map(|v| v != 0).unwrap_or(false);
    Ok(maps
        .into_iter()
        .map(|m| KeymapInfo {
            mode: m.get("mode").unwrap_or_default(),
            lhs: m.get("lhs").unwrap_or_default(),
            keys: m.get::<mlua::String>("lhsraw").and_then(|raw| keytrans.call(raw)).unwrap_or_default(),
            rhs: m
                .get::<Option<String>>("rhs")
                .ok()
                .flatten()
                .filter(|r| !r.is_empty() || !m.contains_key("callback").unwrap_or(false)),
            desc: m.get::<Option<String>>("desc").ok().flatten(),
            buffer: m.get::<i64>("buffer").ok().filter(|&b| b != 0).map(Buffer::from_id),
            noremap: flag(&m, "noremap"),
            silent: flag(&m, "silent"),
            nowait: flag(&m, "nowait"),
            expr: flag(&m, "expr"),
        })
        .collect())
}
