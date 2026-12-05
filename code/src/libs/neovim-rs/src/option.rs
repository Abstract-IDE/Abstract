//! Options (`nvim_get_option_value` / `nvim_set_option_value`).
//!
//! Buffer- and window-local options are also on [`Buffer`] and [`Window`]
//! (`buf.option("filetype")`).

use nvim_oxi::api::{self, opts::OptionOpts};

use crate::backend::{self, Obj};
use crate::error::Result;
use crate::value::{FromValue, IntoValue};
use crate::{Buffer, Window};

/// Whose option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The global value (what `:set` shows outside any buffer/window).
    Global,
    Buffer(Buffer),
    Window(Window),
}

fn opts(scope: Scope) -> OptionOpts {
    match scope {
        Scope::Global => OptionOpts::default(),
        Scope::Buffer(b) => OptionOpts::builder().buf(backend::buf(b)).build(),
        Scope::Window(w) => OptionOpts::builder().win(backend::win(w)).build(),
    }
}

/// An option's value (for a local option: the current buffer's/window's).
pub fn get<T: FromValue>(name: &str) -> Result<T> {
    get_in(name, Scope::Global)
}

/// Set an option (a local one: for the current buffer/window).
pub fn set(name: &str, value: impl IntoValue) -> Result<()> {
    set_in(name, value, Scope::Global)
}

/// Set window-local option `name` of `win` for the buffer it shows only
/// (`:setlocal`): what the window shows next gets the window's usual value.
pub fn set_local(name: &str, value: impl IntoValue, win: Window) -> Result<()> {
    let opts = OptionOpts::builder().scope(api::opts::OptionScope::Local).win(backend::win(win)).build();
    Ok(api::set_option_value(name, Obj(backend::to_object(value.into_value())), &opts)?)
}

pub fn get_in<T: FromValue>(name: &str, scope: Scope) -> Result<T> {
    let v: Obj = api::get_option_value(name, &opts(scope))?;
    T::from_value(backend::from_object(v.0))
}

pub fn set_in(name: &str, value: impl IntoValue, scope: Scope) -> Result<()> {
    Ok(api::set_option_value(name, Obj(backend::to_object(value.into_value())), &opts(scope))?)
}
