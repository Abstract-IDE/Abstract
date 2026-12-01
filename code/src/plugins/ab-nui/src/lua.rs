//! The bridge to Neovim.
//!
//! Everything this library does to Neovim goes through the global `vim` table
//! (`vim.api`, `vim.fn`, `vim.keymap`, ...). We never touch nvim-oxi: the host
//! plugin hands us its live [`mlua::Lua`] once via [`init`], and every call here
//! reuses it.
//!
//! Neovim's Lua runs on a single thread, so the handle lives in a thread-local.
//!
//! ## Why there is a cache and a driver
//!
//! Crossing from Rust into Lua is the expensive part of every operation, so the
//! bridge keeps it to a minimum:
//!
//! * Function handles (`vim.api.nvim_*`, `vim.fn.*`, `vim.keymap.set`, ...) are
//!   resolved once and cached, instead of walking `vim` → `api` → `name` on
//!   every call.
//! * What only Lua can do (installing a surface's key table with one shared
//!   callback, libuv timers, Lua plugins' icons) lives in a small Lua module —
//!   the *driver* — compiled once.
//!
//! Everything Neovim's C API can do directly (buffers, windows, extmarks,
//! options, painting frames) goes through nvim-oxi instead, with no Lua in
//! between: see [`crate::nvim`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use mlua::{Function, IntoLuaMulti, Lua, Table};

use crate::error::{Error, Result};

/// The Lua half of the bridge. Returns a table of functions; see the call
/// sites (named after each function) for the argument encodings.
const DRIVER: &str = r#"
local api = vim.api
local uv = vim.uv or vim.loop

local M = {}

-- libuv timers. Callbacks hop to the main loop (`vim.schedule_wrap`), since
-- uv callbacks run in a fast-event context where most of the API is off-limits.
function M.timer_start(delay, rep, cb)
  local t = uv.new_timer()
  t:start(delay, rep, vim.schedule_wrap(cb))
  return t
end

function M.timer_stop(t)
  if not t:is_closing() then t:stop() end
end

function M.timer_close(t)
  if not t:is_closing() then
    t:stop()
    t:close()
  end
end

-- Real-buffer views (embedded windows, code views).

-- Syntax-highlight `buf` as filetype `ft`: treesitter when a parser exists,
-- else Vim's regex syntax; "" turns highlighting off.
function M.set_syntax(buf, ft)
  pcall(vim.treesitter.stop, buf)
  vim.bo[buf].syntax = ""
  if ft and ft ~= "" then
    local lang = vim.treesitter.language.get_lang(ft) or ft
    if not pcall(vim.treesitter.start, buf, lang) then
      vim.bo[buf].syntax = ft
    end
  end
end

-- File icons in their own colours: mini.icons when it is set up (its colour
-- groups exist only after `setup()`), else nvim-web-devicons, else an
-- un-set-up mini.icons (icons without colour); nil without any. The third
-- result says whether that is final: until a coloured provider shows up (a
-- lazy-loaded plugin, mini.icons' `setup()`), look again now and then.
local icon_provider, provider_final, probed_at = nil, false, -math.huge
local function mini_provider(mini)
  return function(n)
    local ok, icon, hl = pcall(mini.get, "file", n)
    if ok then return icon, hl end
  end
end
function M.file_icon(name)
  local now = vim.uv.now()
  if not provider_final and now - probed_at >= 2000 then
    probed_at = now
    icon_provider = nil
    local ok, mini = pcall(require, "mini.icons")
    local has_mini = ok and type(mini.get) == "function"
    if has_mini and _G.MiniIcons ~= nil then
      icon_provider, provider_final = mini_provider(mini), true
    else
      local ok2, dev = pcall(require, "nvim-web-devicons")
      if ok2 then
        icon_provider, provider_final = function(n)
          return dev.get_icon(n, vim.fn.fnamemodify(n, ":e"), { default = true })
        end, true
      elseif has_mini then
        icon_provider = mini_provider(mini)
      end
    end
  end
  if not icon_provider then return nil, nil, provider_final end
  local icon, hl = icon_provider(name)
  return icon, hl, provider_final
end

return M
"#;

/// The resolved handles for one `Lua` state.
struct Bridge {
    lua: Lua,
    vim: Table,
    api: Table,
    vfn: Table,
    driver: Table,
    /// `vim.api.*` functions by name.
    api_fns: RefCell<HashMap<Box<str>, Function>>,
    /// `vim.fn.*` functions by name.
    vim_fns: RefCell<HashMap<Box<str>, Function>>,
    /// Other functions reachable from `vim`, by dotted path.
    path_fns: RefCell<HashMap<&'static str, Function>>,
    /// Driver functions by name.
    driver_fns: RefCell<HashMap<&'static str, Function>>,
}

impl Bridge {
    fn new(lua: &Lua) -> Result<Self> {
        let vim: Table = lua.globals().get("vim")?;
        let api: Table = vim.get("api")?;
        let vfn: Table = vim.get("fn")?;
        let driver: Table = lua.load(DRIVER).set_name("=ab-nui/driver").call(())?;
        Ok(Self {
            lua: lua.clone(),
            vim,
            api,
            vfn,
            driver,
            api_fns: RefCell::new(HashMap::new()),
            vim_fns: RefCell::new(HashMap::new()),
            path_fns: RefCell::new(HashMap::new()),
            driver_fns: RefCell::new(HashMap::new()),
        })
    }
}

/// Look `name` up in `cache`, resolving it from `table` on a miss.
///
/// The handle is cloned out of the cache (cheap: it is a registry reference)
/// rather than borrowed, because the call it is about to make may re-enter the
/// bridge and need to insert into the same cache.
fn cached(cache: &RefCell<HashMap<Box<str>, Function>>, table: &Table, name: &str) -> Result<Function> {
    if let Some(f) = cache.borrow().get(name) {
        return Ok(f.clone());
    }
    let f: Function = table.get(name)?;
    cache.borrow_mut().insert(name.into(), f.clone());
    Ok(f)
}

// `ManuallyDrop`: these must not be torn down when the thread (i.e. Neovim)
// exits. Dropping them would call into a Lua state that Neovim may already be
// dismantling, and would make the bridge unavailable to other thread-locals
// whose destructors still need it.
thread_local! {
    static LUA: ManuallyDrop<RefCell<Option<Lua>>> = const { ManuallyDrop::new(RefCell::new(None)) };
    static BRIDGE: ManuallyDrop<RefCell<Option<Rc<Bridge>>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

/// Register the host's `Lua` handle. Call this exactly once during setup,
/// e.g. `ui::init(&nvim_oxi::mlua::lua())`.
pub fn init(lua: &Lua) {
    LUA.with(|cell| *cell.borrow_mut() = Some(lua.clone()));
    // Handles resolved for a previous state are meaningless for this one.
    BRIDGE.with(|cell| *cell.borrow_mut() = None);
}

/// `true` once [`init`] has been called.
pub fn is_initialized() -> bool {
    LUA.with(|cell| cell.borrow().is_some())
}

/// The bridge for the registered `Lua`, built on first use.
fn bridge() -> Result<Rc<Bridge>> {
    if let Some(b) = BRIDGE.with(|cell| cell.borrow().clone()) {
        return Ok(b);
    }
    let lua = LUA.with(|cell| cell.borrow().clone()).ok_or(Error::NotInitialized)?;
    let b = Rc::new(Bridge::new(&lua)?);
    BRIDGE.with(|cell| *cell.borrow_mut() = Some(b.clone()));
    Ok(b)
}

/// Get a clone of the live `Lua` handle.
///
/// Cheap (the handle is reference-counted). Returns an error rather than
/// panicking so callers can surface a friendly message.
pub fn lua() -> Result<Lua> {
    LUA.with(|cell| cell.borrow().clone()).ok_or(Error::NotInitialized)
}

/// Fresh, empty Lua table.
pub fn table() -> Result<Table> {
    Ok(bridge()?.lua.create_table()?)
}

/// The global `vim` table.
pub fn vim() -> Result<Table> {
    Ok(bridge()?.vim.clone())
}

/// `vim.api`.
pub fn api() -> Result<Table> {
    Ok(bridge()?.api.clone())
}

/// `vim.fn`.
pub fn vfn() -> Result<Table> {
    Ok(bridge()?.vfn.clone())
}

/// The `vim.api.*` function called `name` (resolved once, then cached).
pub fn api_fn(name: &str) -> Result<Function> {
    let b = bridge()?;
    cached(&b.api_fns, &b.api, name)
}

/// Call a `vim.api.*` function by name.
///
/// ```ignore
/// let bufnr: i64 = ui::lua::call_api("nvim_create_buf", (false, true))?;
/// ```
pub fn call_api<R: mlua::FromLuaMulti>(name: &str, args: impl IntoLuaMulti) -> Result<R> {
    Ok(api_fn(name)?.call(args)?)
}

/// Call a `vim.fn.*` (vimscript) function by name.
pub fn call_fn<R: mlua::FromLuaMulti>(name: &str, args: impl IntoLuaMulti) -> Result<R> {
    let b = bridge()?;
    Ok(cached(&b.vim_fns, &b.vfn, name)?.call(args)?)
}

/// A function reachable from `vim` by a dotted path — `"cmd"`, `"keymap.set"`,
/// `"schedule"`, ... (resolved once, then cached).
pub fn vim_fn(path: &'static str) -> Result<Function> {
    let b = bridge()?;
    if let Some(f) = b.path_fns.borrow().get(path) {
        return Ok(f.clone());
    }
    let mut segments = path.split('.').peekable();
    let mut table = b.vim.clone();
    let f = loop {
        let segment = segments.next().ok_or_else(|| Error::invalid("empty vim function path"))?;
        if segments.peek().is_none() {
            break table.get::<Function>(segment)?;
        }
        table = table.get::<Table>(segment)?;
    };
    b.path_fns.borrow_mut().insert(path, f.clone());
    Ok(f)
}

/// A function of the Lua-side driver (see the module docs).
pub(crate) fn driver_fn(name: &'static str) -> Result<Function> {
    let b = bridge()?;
    if let Some(f) = b.driver_fns.borrow().get(name) {
        return Ok(f.clone());
    }
    let f: Function = b.driver.get(name)?;
    b.driver_fns.borrow_mut().insert(name, f.clone());
    Ok(f)
}

/// Run Ex command(s) — what `vim.cmd(string)` does (`nvim_exec2`, through
/// the C API).
pub fn cmd(command: &str) -> Result<()> {
    nvim_oxi::api::exec2(command, &nvim_oxi::api::opts::ExecOpts::default())?;
    Ok(())
}

/// Read a global option (`nvim_get_option_value`, through the C API).
pub fn get_option<R: nvim_oxi::conversion::FromObject>(name: &str) -> Result<R> {
    Ok(nvim_oxi::api::get_option_value(name, &nvim_oxi::api::opts::OptionOpts::default())?)
}
