use core::ops::{Bound, RangeBounds};

use types::Integer;

#[inline]
pub(crate) fn range_to_limits<R>(range: R) -> (Integer, Integer)
where
    R: RangeBounds<usize>,
{
    let start = match range.start_bound() {
        Bound::Unbounded => 0,
        Bound::Excluded(&n) => (n + 1) as Integer,
        Bound::Included(&n) => n as Integer,
    };

    let end = match range.end_bound() {
        // The Neovim API generally uses -1 to indicate "until the end".
        Bound::Unbounded => -1,
        Bound::Excluded(&n) => n as Integer,
        Bound::Included(&n) => (n + 1) as Integer,
    };

    (start, end)
}

#[cfg(feature = "neovim-0-13")] // On 0.13 and Nightly.
#[cfg_attr(
    all(target_os = "windows", target_env = "msvc"),
    link(name = "nvim.exe", kind = "raw-dylib", modifiers = "+verbatim")
)]
unsafe extern "C" {
    /// The Lua thread Neovim runs callbacks on.
    static active_lstate: *mut luajit::ffi::State;
}

/// Calls an API function that leaves its callback's return values on the Lua
/// stack (`kRetMultiStack`), returning the first one, or nil if there are none.
///
/// The stack is restored to its original height, also when `fun` fails (then
/// Neovim leaves the error message on it).
#[cfg(feature = "neovim-0-13")] // On 0.13 and Nightly.
pub(crate) fn call_on_lua_stack(
    fun: impl FnOnce(*mut luajit::ffi::State) -> types::Object,
) -> crate::Result<types::Object> {
    use luajit::{Poppable, ffi};

    unsafe {
        let lstate = active_lstate;
        let top = ffi::lua_gettop(lstate);
        let _nil = fun(lstate);
        let obj = if ffi::lua_gettop(lstate) > top {
            ffi::lua_settop(lstate, top + 1);
            types::Object::pop(lstate).map_err(crate::Error::custom)
        } else {
            Ok(types::Object::nil())
        };
        ffi::lua_settop(lstate, top);
        obj
    }
}
