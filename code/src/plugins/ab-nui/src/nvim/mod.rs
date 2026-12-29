//! The Neovim side of the UI layer. Neovim itself is reached through
//! neovim-rs (its handles and types are re-exported here, so there is one
//! `Buffer`/`Window` across Abstract); this module adds what UI code needs:
//! float/split configs in layout terms, writes through locked buffers,
//! frame painting, and callbacks run inside a reactive `batch`.

pub mod buffer;
pub mod event;
pub mod extmark;
pub mod render;
pub mod timer;
pub mod window;

pub use buffer::{Buffer, BufferExt};
pub use event::{
    Augroup, AutocmdArgs, AutocmdId, CommandArgs, CommandOpts, KeymapOpts, augroup, autocmd, autocmd_once, buf_autocmd,
    buf_keymap, buf_keymap_or, buf_keymap_table, del_augroup, del_autocmd, del_keymap, del_user_command,
    unique_augroup, user_command,
};
pub use extmark::{Chunk, DecorationProvider, DrawRange, DrawWin, Extmark, ExtmarkPos, HlMode, Namespace, VirtTextPos, chunks};
pub use render::{LINE_BREAK, Mark, Renderer, Row, render, single_line};
pub use timer::{Timer, defer, schedule};
pub use window::{
    Anchor, Border, FloatConfig, Relative, SplitConfig, SplitDir, TitlePos, WinConfig, Window, WindowExt,
    WindowOptions, open_float, open_split,
};

/// The current mode, as `mode(1)` names it (`"n"`, `"i"`, `"no"`, ...).
pub fn mode() -> String {
    wl_nvim::editor::mode()
}

/// Type `lhs` as if unmapped (`nvim_feedkeys` with `n`). Through Lua: its
/// key codes aren't valid UTF-8.
pub fn feed_unmapped(lhs: &str) -> crate::error::Result<()> {
    let keys: mlua::String = crate::lua::vim_fn("keycode")?.call(lhs)?;
    crate::lua::call_api::<()>("nvim_feedkeys", (keys, "n", false))
}

/// `v:count1`: the count typed before the key being handled (1 without one).
pub fn count1() -> usize {
    wl_nvim::editor::vvar::<usize>("count1").unwrap_or(1).max(1)
}
