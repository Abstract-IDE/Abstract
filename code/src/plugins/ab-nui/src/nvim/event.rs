//! Keymaps, autocommands and user commands that call back into Rust.
//!
//! They are created through Neovim's C API (nvim-oxi); the callbacks are
//! `Fn() + 'static` — capture `Rc`/`Signal`s for any mutable state.
//!
//! Every callback registered here runs inside a [`batch`], so a handler that
//! writes several signals triggers one repaint rather than one per write.

use std::rc::Rc;

use wl_nvim::Autocmd;
pub use wl_nvim::autocmd::{Augroup, AutocmdArgs, AutocmdId};
pub use wl_nvim::command::CommandArgs;
use wl_nvim::command::{Command, Complete, Nargs};
use wl_nvim::keymap::{KeymapOpts as NvimKeymapOpts, Mode};

use crate::error::Result;
use crate::nvim::buffer::Buffer;
use crate::reactive::batch;

fn mode(m: &str) -> Result<Mode> {
    Ok(m.parse()?)
}

/// Options for a buffer-local keymap. (There is no `noremap`: the right-hand
/// side is a Rust callback, which is never remapped.)
#[derive(Clone, Copy, Debug)]
pub struct KeymapOpts {
    pub silent: bool,
    pub nowait: bool,
    /// What it does, for whatever lists keys.
    pub desc: Option<&'static str>,
}

impl Default for KeymapOpts {
    fn default() -> Self {
        Self { silent: true, nowait: true, desc: None }
    }
}

impl KeymapOpts {
    fn to_nvim(self) -> NvimKeymapOpts {
        let desc = self.desc.map(String::from);
        NvimKeymapOpts { silent: self.silent, nowait: self.nowait, desc, ..Default::default() }
    }
}

/// Bind `lhs` in `mode` for `buf` to a Rust callback.
pub fn buf_keymap(buf: Buffer, m: &str, lhs: &str, opts: KeymapOpts, callback: impl Fn() + 'static) -> Result<()> {
    Ok(buf.set_keymap_fn(mode(m)?, lhs, &opts.to_nvim(), move || batch(&callback))?)
}

/// Bind `lhs` in `mode` for `buf` to a callback that may *decline* the key:
/// it returns `true` when it handled the key, `false` to let the key do what
/// it normally does (e.g. a `<BS>` that only sometimes means something else).
///
/// The callback runs while Neovim evaluates the mapping, under its text lock:
/// it must not change text or windows — schedule such work
/// ([`schedule`](crate::nvim::schedule)) and just decide.
///
/// Set through Lua (`vim.keymap.set`): an expr mapping's callback returns the
/// keys to type, and nvim-oxi's keymap callbacks can't return a value.
pub fn buf_keymap_or(
    buf: Buffer,
    m: &str,
    lhs: &str,
    opts: KeymapOpts,
    callback: impl Fn() -> bool + 'static,
) -> Result<()> {
    let key = lhs.to_string();
    // Effects the callback sets off wait for the next tick: they may redraw,
    // which the text lock forbids.
    Ok(buf.set_keymap_expr(mode(m)?, lhs, &opts.to_nvim(), move || {
        let took = crate::reactive::held_until_next_tick(&callback);
        if took { String::new() } else { key.clone() }
    })?)
}

/// Bind many keys of `buf` (in `mode`) to a single Rust dispatcher: pressing
/// `lhs` calls `dispatch(code)` with the code paired with it.
///
/// This is what a [`Surface`](crate::view::Surface) uses for its key table:
/// one Rust dispatcher for the whole set.
pub fn buf_keymap_table(
    buf: Buffer,
    m: &str,
    keys: impl IntoIterator<Item = (String, i64)>,
    dispatch: impl Fn(i64) + 'static,
) -> Result<()> {
    let m = mode(m)?;
    let opts = NvimKeymapOpts { silent: true, nowait: true, ..Default::default() };
    let dispatch: Rc<dyn Fn(i64)> = Rc::new(dispatch);
    for (lhs, code) in keys {
        let dispatch = dispatch.clone();
        buf.set_keymap_fn(m, &lhs, &opts, move || batch(|| dispatch(code)))?;
    }
    Ok(())
}

/// Create an autocommand group, clearing any previous definition with the same
/// name. Returns the group id.
pub fn augroup(name: &str) -> Result<Augroup> {
    Ok(Augroup::create(name, true)?)
}

/// Create a per-instance autocommand group (`"{prefix}_{n}"` with a
/// process-unique counter), so concurrent widgets never clear each other's
/// autocmds. Returns the group id.
pub fn unique_augroup(prefix: &str) -> Result<Augroup> {
    thread_local! {
        static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    let n = NEXT.with(|c| {
        let n = c.get();
        c.set(n + 1);
        n
    });
    augroup(&format!("{prefix}_{n}"))
}

/// Delete an autocommand group and its autocommands.
pub fn del_augroup(group: Augroup) -> Result<()> {
    Ok(group.delete()?)
}

/// Register a buffer-local autocommand calling a Rust callback.
pub fn buf_autocmd(
    events: &[&str],
    buf: Buffer,
    group: Option<Augroup>,
    callback: impl Fn() + 'static,
) -> Result<AutocmdId> {
    let mut a = Autocmd::new(events.iter().copied()).buffer(buf);
    if let Some(g) = group {
        a = a.group(g);
    }
    Ok(a.create(move |_| batch(&callback))?)
}

fn pattern_autocmd(
    events: &[&str],
    pattern: Option<&str>,
    group: Option<Augroup>,
    once: bool,
    callback: impl Fn(&AutocmdArgs) + 'static,
) -> Result<AutocmdId> {
    let mut a = Autocmd::new(events.iter().copied()).pattern(pattern.unwrap_or("*"));
    if let Some(g) = group {
        a = a.group(g);
    }
    if once {
        a = a.once();
    }
    Ok(a.create(move |args| batch(|| callback(&args)))?)
}

/// Register a global autocommand calling a Rust callback with the event's
/// args. `pattern = None` matches everything (`"*"`).
pub fn autocmd(
    events: &[&str],
    pattern: Option<&str>,
    group: Option<Augroup>,
    callback: impl Fn(&AutocmdArgs) + 'static,
) -> Result<AutocmdId> {
    pattern_autocmd(events, pattern, group, false, callback)
}

/// Like [`autocmd`], but the autocommand removes itself after firing once.
pub fn autocmd_once(
    events: &[&str],
    pattern: Option<&str>,
    group: Option<Augroup>,
    callback: impl Fn(&AutocmdArgs) + 'static,
) -> Result<AutocmdId> {
    pattern_autocmd(events, pattern, group, true, callback)
}

/// Delete one autocommand.
pub fn del_autocmd(id: AutocmdId) -> Result<()> {
    Ok(id.delete()?)
}

/// Remove a keymap set with [`buf_keymap`] (or any `vim.keymap.set` map).
pub fn del_keymap(buf: Option<Buffer>, m: &str, lhs: &str) -> Result<()> {
    match buf {
        Some(b) => b.del_keymap(mode(m)?, lhs)?,
        None => wl_nvim::keymap::del(mode(m)?, lhs)?,
    }
    Ok(())
}

/// Options for a user command created with [`user_command`].
#[derive(Clone, Debug, Default)]
pub struct CommandOpts {
    /// `nargs` spec: `"0"`, `"1"`, `"*"`, `"?"`, or `"+"`. Unset means no
    /// arguments, or `"*"` when `complete` is set (Neovim rejects completion
    /// for a command that takes none).
    pub nargs: Option<&'static str>,
    pub desc: Option<String>,
    pub bang: bool,
    pub range: bool,
    /// Completion spec (e.g. `"file"`, `"buffer"`).
    pub complete: Option<String>,
    /// Complete from this fixed list of words instead (used when `complete`
    /// is unset): the ones starting with what has been typed.
    pub choices: Vec<String>,
}

/// Create a user command (`:Name ...`) backed by a Rust callback.
pub fn user_command(name: &str, opts: &CommandOpts, callback: impl Fn(CommandArgs) + 'static) -> Result<()> {
    let mut c = Command::new(name);
    if let Some(n) = opts.nargs {
        c = c.nargs(n.parse::<Nargs>()?);
    }
    if let Some(d) = &opts.desc {
        c = c.desc(d);
    }
    if opts.bang {
        c = c.bang();
    }
    if opts.range {
        c = c.range();
    }
    if let Some(spec) = &opts.complete {
        c = c.complete(Complete::Spec(spec.clone()));
    } else if !opts.choices.is_empty() {
        c = c.complete(Complete::Words(opts.choices.clone()));
    }
    Ok(c.create(move |args| batch(|| callback(args)))?)
}

/// Delete a user command by name.
pub fn del_user_command(name: &str) -> Result<()> {
    Ok(wl_nvim::command::del(name)?)
}
