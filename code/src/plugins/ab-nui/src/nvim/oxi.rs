//! Handles for nvim-oxi, Neovim's C API: ab-nui keeps plain ids, these turn
//! them into nvim-oxi's handle types (free: a handle is the id).

use nvim_oxi::api::opts::OptionOpts;
use nvim_oxi::api::{Buffer, Window};

pub(crate) fn buf(id: i64) -> Buffer {
    Buffer::from(id as i32)
}

pub(crate) fn win(id: i64) -> Window {
    Window::from(id as i32)
}

/// Call a vimscript function (`nvim_call_function`).
pub(crate) fn call<R: nvim_oxi::conversion::FromObject>(
    func: &str,
    args: impl IntoIterator<Item = nvim_oxi::Object>,
) -> crate::Result<R> {
    Ok(nvim_oxi::api::call_function(func, nvim_oxi::Array::from_iter(args))?)
}

/// Whether window `win` is on the current tab page.
pub(crate) fn on_current_tab(win: i64) -> bool {
    self::win(win).get_tabpage().is_ok_and(|t| t == nvim_oxi::api::get_current_tabpage())
}

/// Option scope: buffer `id`.
pub(crate) fn buf_scope(id: i64) -> OptionOpts {
    OptionOpts::builder().buf(buf(id)).build()
}

/// Option scope: window `id`.
pub(crate) fn win_scope(id: i64) -> OptionOpts {
    OptionOpts::builder().win(win(id)).build()
}
