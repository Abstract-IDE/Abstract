//! The editor as a whole: mode, input, messages, variables, paths.

use std::path::PathBuf;

use nvim_oxi::api::{self, opts::EchoOpts};

use crate::backend::{self, Obj};
use crate::error::Result;
use crate::value::{FromValue, IntoValue};

/// The current mode, as `mode(1)` names it (`"n"`, `"i"`, `"V"`, `"no"`, ...).
pub fn mode() -> String {
    api::get_mode().mode.to_string_lossy().into_owned()
}

/// Whether Neovim is quitting (`v:exiting` is set). Buffers are being
/// unloaded then, while scheduled callbacks and timers still run (Neovim
/// waits for language servers to stop): don't draw, don't prompt.
pub fn exiting() -> bool {
    vvar::<crate::Value>("exiting").is_ok_and(|v| !v.is_nil())
}

/// Whether Neovim is waiting for input (a pending operator, a prompt).
pub fn is_blocking() -> bool {
    api::get_mode().blocking
}

/// Queue keys as if typed (`nvim_input`): `<>` notation is understood,
/// mappings apply. Returns how many bytes were queued.
pub fn input(keys: &str) -> Result<usize> {
    Ok(api::input(keys)?)
}

/// Feed keys into the typeahead (`nvim_feedkeys`); `mode` as `feedkeys()`'s
/// flags (`"n"`: no remapping, `"x"`: execute now, ...). Raw keys: see
/// [`replace_termcodes`].
pub fn feedkeys(keys: &str, mode: &str, escape_special: bool) {
    let keys = nvim_oxi::String::from(keys);
    let mode = nvim_oxi::String::from(mode);
    api::feedkeys(&keys, &mode, escape_special);
}

/// Feed keys in `<>` notation (`"<Left>"`; `<lt>` is a `<`) into the
/// typeahead; `mode` as for [`feedkeys`].
pub fn feed(keys: &str, mode: &str) {
    // Never a Rust string in between: special keys aren't UTF-8.
    let keys = api::replace_termcodes(keys, true, true, true);
    api::feedkeys(&keys, &nvim_oxi::String::from(mode), false);
}

/// Wait for a key, and return it in `<>` notation (`"a"`, `"<Esc>"`,
/// `"<lt>"`), which [`feed`] takes; the cursor stays where it is. `None`
/// when interrupted (`<C-c>`). Redraw first to show what was just changed.
pub fn getkey() -> Option<String> {
    crate::vimscript::eval("keytrans(getcharstr(-1, {'cursor': 'keep'}))").ok()
}

/// Wait `ms` at most for a key that [`getkey`] would return at once; timers
/// and such run meanwhile. Whether there is one. 0 only looks.
pub fn wait_for_key(ms: u64) -> Result<bool> {
    crate::lua::wait_for_key(ms)
}

/// Draw what has changed now, also where Neovim wouldn't until the next key
/// (in a mapping's callback); the command line being typed stays.
pub fn flush() -> Result<()> {
    crate::lua::flush()
}

/// `<>` notation (`"<CR>"`) to the raw keys [`feedkeys`] takes. Only for
/// keys that are characters: for special ones (`<Left>`), [`feed`].
pub fn replace_termcodes(keys: &str) -> String {
    api::replace_termcodes(keys, true, false, true).to_string_lossy().into_owned()
}

/// Echo highlighted chunks (`(text, highlight group)`); `history` keeps it
/// in `:messages`.
pub fn echo<'a>(chunks: impl IntoIterator<Item = (&'a str, Option<&'a str>)>, history: bool) -> Result<()> {
    api::echo(chunks, history, &EchoOpts::default())?;
    Ok(())
}

/// Write an error message (`nvim_echo` with `err`), kept in `:messages`.
pub fn err_writeln(msg: &str) {
    // Nowhere left to report a failure to.
    let _ = api::echo([(msg, None::<&str>)], true, &EchoOpts::builder().err(true).build());
}

/// Write `data` straight to the terminal the TUI runs in (`nvim_ui_send`):
/// escape sequences Neovim doesn't know, such as terminal graphics.
pub fn ui_send(data: &str) -> Result<()> {
    Ok(api::ui_send(data)?)
}

/// The display width of `text` in cells (`nvim_strwidth`).
pub fn strwidth(text: &str) -> Result<usize> {
    Ok(api::strwidth(text)?)
}

/// A global variable (`g:name`).
pub fn var<T: FromValue>(name: &str) -> Result<T> {
    let v: Obj = api::get_var(name)?;
    T::from_value(backend::from_object(v.0))
}

pub fn set_var(name: &str, value: impl IntoValue) -> Result<()> {
    Ok(api::set_var(name, Obj(backend::to_object(value.into_value())))?)
}

pub fn del_var(name: &str) -> Result<()> {
    Ok(api::del_var(name)?)
}

/// A `v:` variable (`v:oldfiles`, `v:count1`, ...).
pub fn vvar<T: FromValue>(name: &str) -> Result<T> {
    let v: Obj = api::get_vvar(name)?;
    T::from_value(backend::from_object(v.0))
}

pub fn set_vvar(name: &str, value: impl IntoValue) -> Result<()> {
    Ok(api::set_vvar(name, Obj(backend::to_object(value.into_value())))?)
}

/// The directories of 'runtimepath', expanded.
pub fn runtime_paths() -> Result<Vec<PathBuf>> {
    Ok(api::list_runtime_paths()?.collect())
}

/// Change the current directory (`:cd`, for every window).
pub fn set_current_dir(dir: &str) -> Result<()> {
    Ok(api::set_current_dir(dir)?)
}
