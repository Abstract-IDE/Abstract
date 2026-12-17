use core::cell::OnceCell;
use core::ffi::c_char;
use core::ptr;

use libc::size_t;

thread_local! {
    static ARENA: OnceCell<Arena> = const { OnceCell::new() };
}

/// A memory arena that is passed to the C API for allocation.
#[allow(dead_code)]
#[repr(C)]
pub struct Arena {
    current_block: *mut c_char,
    pos: size_t,
    size: size_t,
}

impl Arena {
    #[inline]
    fn new() -> Self {
        Self { current_block: ptr::null_mut(), pos: 0, size: 0 }
    }
}

#[cfg(feature = "neovim-0-13")] // On 0.13 and Nightly.
#[cfg_attr(
    all(target_os = "windows", target_env = "msvc"),
    link(name = "nvim.exe", kind = "raw-dylib", modifiers = "+verbatim")
)]
unsafe extern "C" {
    fn arena_finish(arena: *mut Arena) -> *mut core::ffi::c_void;
    fn arena_mem_free(mem: *mut core::ffi::c_void);
}

/// Calls `fun` with a fresh [`Arena`], freeing everything Neovim allocated in
/// it afterwards.
///
/// For functions whose intermediate allocations would leak with a null arena.
/// Nothing that points into the arena may outlive `fun`.
#[cfg(feature = "neovim-0-13")] // On 0.13 and Nightly.
#[doc(hidden)]
pub fn with_temp_arena<R>(fun: impl FnOnce(*mut Arena) -> R) -> R {
    let mut arena = Arena::new();
    let ret = fun(&mut arena);
    unsafe { arena_mem_free(arena_finish(&mut arena)) };
    ret
}

/// Initializes the [`Arena`].
///
/// This should be called as soon as the plugin is loaded.
#[doc(hidden)]
#[inline]
pub fn arena_init() {
    ARENA.with(|arena| {
        let _ = arena.set(Arena::new());
    });
}

/// Returns a pointer to the [`Arena`] that can be passed to the C API.
///
/// # Panics
///
/// Panics if the [`Arena`] wasn't initialized by calling [`arena_init`].
#[doc(hidden)]
#[inline]
pub fn arena() -> *mut Arena {
    ptr::null_mut()
    // ARENA.with(|arena| {
    //     let Some(arena) = arena.get() else {
    //         panic!("Arena is not initialized")
    //     };
    //     arena as *const _ as *mut _
    // })
}
