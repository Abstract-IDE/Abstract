//! Buffers: [`Buffer`] is neovim-rs's handle (one type across Abstract);
//! [`BufferExt`] adds what UI code needs on top.

use std::ops::RangeBounds;

pub use wl_nvim::Buffer;

use crate::error::Result;

/// UI helpers for [`Buffer`].
pub trait BufferExt: Copy {
    /// Replace the lines in `range` even when the buffer is locked
    /// (`nomodifiable`/`readonly`, as UI buffers are); the lock is restored.
    fn write_lines<S: AsRef<str>>(
        self,
        range: impl RangeBounds<usize>,
        lines: impl IntoIterator<Item = S>,
    ) -> Result<()>;

    /// Replace the whole buffer, even when locked.
    fn write_all<S: AsRef<str>>(self, lines: impl IntoIterator<Item = S>) -> Result<()>;

    /// [`Buffer::set_text`], even when locked.
    fn write_text<S: AsRef<str>>(
        self,
        start: (usize, usize),
        end: (usize, usize),
        lines: impl IntoIterator<Item = S>,
    ) -> Result<()>;

    /// The first line (empty when there is none).
    fn first_line(self) -> Result<String>;

    /// Lock the buffer against the user's edits (display-only widgets).
    fn lock(self) -> Result<()>;

    /// Highlight the text as `filetype`'s (treesitter when there is a parser,
    /// else regex syntax), without giving the buffer that filetype: nothing
    /// attaches. `""` turns it off.
    fn set_syntax(self, filetype: &str) -> Result<()>;
}

/// Run `f` with `buf` writable, restoring `modifiable` and `readonly` after
/// (writing a `readonly` buffer would warn, W10).
pub(crate) fn unlocked<R>(buf: Buffer, f: impl FnOnce() -> Result<R>) -> Result<R> {
    let modifiable: bool = buf.option("modifiable")?;
    let readonly: bool = buf.option("readonly")?;
    if !modifiable {
        buf.set_option("modifiable", true)?;
    }
    if readonly {
        buf.set_option("readonly", false)?;
    }
    let result = f();
    if !modifiable {
        buf.set_option("modifiable", false)?;
    }
    if readonly {
        buf.set_option("readonly", true)?;
    }
    result
}

impl BufferExt for Buffer {
    fn write_lines<S: AsRef<str>>(
        self,
        range: impl RangeBounds<usize>,
        lines: impl IntoIterator<Item = S>,
    ) -> Result<()> {
        unlocked(self, || Ok(self.set_lines(range, lines)?))
    }

    fn write_all<S: AsRef<str>>(self, lines: impl IntoIterator<Item = S>) -> Result<()> {
        self.write_lines(.., lines)
    }

    fn write_text<S: AsRef<str>>(
        self,
        start: (usize, usize),
        end: (usize, usize),
        lines: impl IntoIterator<Item = S>,
    ) -> Result<()> {
        unlocked(self, || Ok(self.set_text(start, end, lines)?))
    }

    fn first_line(self) -> Result<String> {
        Ok(self.line(0)?.unwrap_or_default())
    }

    fn lock(self) -> Result<()> {
        self.set_option("modifiable", false)?;
        Ok(self.set_option("readonly", true)?)
    }

    fn set_syntax(self, filetype: &str) -> Result<()> {
        Ok(crate::lua::driver_fn("set_syntax")?.call((self.id(), filetype))?)
    }
}
