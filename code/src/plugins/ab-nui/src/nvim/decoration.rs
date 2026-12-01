//! Decoration providers: draw extmarks while Neovim redraws, instead of
//! keeping them in the buffer.
//!
//! The callbacks run during redraw, for the windows and lines about to be
//! drawn, so decorations that depend on the moment (the mode, the visual
//! selection, the cursor) are always current and cost nothing off screen.
//! Marks placed from them should be [`ExtmarkOpts::ephemeral`].
//!
//! [`ExtmarkOpts::ephemeral`]: crate::nvim::ExtmarkOpts::ephemeral

use mlua::Value;

use crate::error::Result;
use crate::lua;
use crate::nvim::{Buffer, Namespace, Window};

/// A window about to be redrawn, as the provider's `on_win` sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecorWin {
    pub win: Window,
    pub buf: Buffer,
    /// First row to be drawn (0-based).
    pub toprow: i64,
    /// Last row to be drawn (0-based, inclusive).
    pub botrow: i64,
}

/// Decorate redraws with `ns`'s marks (`nvim_set_decoration_provider`).
///
/// `on_win` runs once per window being redrawn; returning `false` skips that
/// window's lines. `on_line` then runs for each of its lines (0-based row).
/// Calling it again for the same namespace replaces the callbacks.
///
/// Neovim restricts what may run during redraw: read state and place
/// ephemeral marks, but don't change buffers or windows.
pub fn decoration_provider(
    ns: Namespace,
    on_win: impl Fn(&DecorWin) -> bool + 'static,
    on_line: impl Fn(Window, Buffer, i64) + 'static,
) -> Result<()> {
    let l = lua::lua()?;
    let on_win = l.create_function(move |_, (_, win, buf, toprow, botrow): (Value, i64, i64, i64, i64)| {
        Ok(on_win(&DecorWin { win: Window(win), buf: Buffer(buf), toprow, botrow }))
    })?;
    let on_line = l.create_function(move |_, (_, win, buf, row): (Value, i64, i64, i64)| {
        on_line(Window(win), Buffer(buf), row);
        Ok(())
    })?;

    let opts = l.create_table()?;
    opts.set("on_win", on_win)?;
    opts.set("on_line", on_line)?;
    lua::call_api::<()>("nvim_set_decoration_provider", (ns.id(), opts))
}
