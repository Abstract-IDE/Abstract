//! Integration tests for neovim-rs, executed inside a real Neovim.

mod autocmd;
mod buffer;
mod command;
mod diff;
mod editor;
mod extmark;
mod highlight;
mod keymap;
mod lua;
mod operator;
mod option;
mod tabpage;
mod value;
mod vimscript;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

/// A shared, mutable log for callbacks to write into.
pub(crate) type Log<T> = Rc<RefCell<Vec<T>>>;

pub(crate) fn log<T>() -> Log<T> {
    Rc::new(RefCell::new(Vec::new()))
}

pub(crate) fn v(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// Type the keys now (`<>` notation), executing immediately.
pub(crate) fn type_keys(keys: &str) {
    wl_nvim::editor::feedkeys(&wl_nvim::editor::replace_termcodes(keys), "x", false);
}

/// Pump Neovim's main loop for up to `ms` or until `done` is true.
pub(crate) fn wait_until(ms: i64, done: impl Fn() -> bool + 'static) -> bool {
    let l = wl_nvim::lua::lua();
    let f = l.create_function(move |_, ()| Ok(done())).unwrap();
    wl_nvim::lua::vim_fn("wait").unwrap().call::<bool>((ms, f)).unwrap_or(false)
}
