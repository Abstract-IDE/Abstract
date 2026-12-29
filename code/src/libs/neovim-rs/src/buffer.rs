//! Buffers.

use std::ops::{Bound, RangeBounds};

use nvim_oxi::api::{self, opts::BufDeleteOpts};

use crate::backend::{self, CbError};
use crate::error::Result;
use crate::option::{self, Scope};
use crate::value::{FromValue, IntoValue};

/// A buffer, by handle. `Copy` and free to pass around: it is the handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Buffer(i32);

/// Lines as `start..end` (0-based, end-exclusive) for Neovim's API, with an
/// open end meaning the last line (`-1`).
pub(crate) fn line_limits(range: impl RangeBounds<usize>) -> (usize, Option<usize>) {
    let start = match range.start_bound() {
        Bound::Included(&s) => s,
        Bound::Excluded(&s) => s + 1,
        Bound::Unbounded => 0,
    };
    let end = match range.end_bound() {
        Bound::Included(&e) => Some(e + 1),
        Bound::Excluded(&e) => Some(e),
        Bound::Unbounded => None,
    };
    (start, end)
}

impl Buffer {
    /// The buffer with Neovim's handle `id` (as Neovim's API passes it: an
    /// integer). Whether it exists is [`is_valid`](Self::is_valid).
    pub const fn from_id(id: i64) -> Self {
        Buffer(id as i32)
    }

    pub(crate) const fn from_raw(raw: i32) -> Self {
        Buffer(raw)
    }

    pub(crate) const fn raw(self) -> i32 {
        self.0
    }

    /// The handle, as Neovim's API passes it.
    pub const fn id(self) -> i64 {
        self.0 as i64
    }

    /// The current buffer.
    pub fn current() -> Self {
        backend::from_buf(&api::get_current_buf())
    }

    /// Make this the current buffer (in the current window).
    pub fn set_current(self) -> Result<()> {
        Ok(api::set_current_buf(&backend::buf(self))?)
    }

    /// Every buffer (listed or not).
    pub fn list() -> Vec<Self> {
        api::list_bufs().map(|b| backend::from_buf(&b)).collect()
    }

    /// Create a buffer: `listed` in the buffer list, `scratch` as a throwaway
    /// (`buftype=nofile`, `bufhidden=hide`, no swapfile).
    pub fn create(listed: bool, scratch: bool) -> Result<Self> {
        Ok(backend::from_buf(&api::create_buf(listed, scratch)?))
    }

    /// An unlisted scratch buffer — the right kind for UI.
    pub fn scratch() -> Result<Self> {
        Self::create(false, true)
    }

    pub fn is_valid(self) -> bool {
        backend::buf(self).is_valid()
    }

    pub fn is_loaded(self) -> bool {
        backend::buf(self).is_loaded()
    }

    pub fn line_count(self) -> Result<usize> {
        Ok(backend::buf(self).line_count()?)
    }

    /// Bumped by every change to the buffer.
    pub fn changedtick(self) -> Result<u64> {
        // An unloaded buffer (every buffer while Neovim exits) has none:
        // Neovim answers -1, which is an error here.
        Ok(backend::buf(self).get_changedtick()? as u64)
    }

    /// The lines in `range` (0-based, end-exclusive; `..` for all). Past the
    /// end is cut off, not an error.
    pub fn lines(self, range: impl RangeBounds<usize>) -> Result<Vec<String>> {
        let b = backend::buf(self);
        let (start, end) = line_limits(range);
        let count = b.line_count()?;
        let end = end.unwrap_or(count).min(count);
        if start >= end {
            return Ok(Vec::new());
        }
        Ok(b.get_lines(start..end, false)?.map(|l| l.to_string_lossy().into_owned()).collect())
    }

    /// The lines in `range` as the bytes they are, each ended by a newline:
    /// also where they aren't UTF-8.
    pub fn bytes(self, range: impl RangeBounds<usize>) -> Result<Vec<u8>> {
        let b = backend::buf(self);
        let (start, end) = line_limits(range);
        let count = b.line_count()?;
        let end = end.unwrap_or(count).min(count);
        let mut out = Vec::new();
        if start < end {
            for line in b.get_lines(start..end, false)? {
                out.extend_from_slice(line.as_bytes());
                out.push(b'\n');
            }
        }
        Ok(out)
    }

    /// [`set_lines`](Self::set_lines) with lines that may not be UTF-8.
    pub fn set_line_bytes<S: AsRef<[u8]>>(
        self,
        range: impl RangeBounds<usize>,
        lines: impl IntoIterator<Item = S>,
    ) -> Result<()> {
        let mut b = backend::buf(self);
        let (start, end) = line_limits(range);
        let lines = lines.into_iter().map(|l| nvim_oxi::String::from_bytes(l.as_ref()));
        match end {
            Some(end) => b.set_lines(start..end, false, lines)?,
            None => b.set_lines(start.., false, lines)?,
        }
        Ok(())
    }

    /// One line (0-based); `None` past the end.
    pub fn line(self, row: usize) -> Result<Option<String>> {
        Ok(self.lines(row..row + 1)?.into_iter().next())
    }

    /// Replace the lines in `range` (0-based, end-exclusive; `n..n` inserts
    /// before line `n`, `count..` appends, `..` replaces everything).
    pub fn set_lines<S: AsRef<str>>(
        self,
        range: impl RangeBounds<usize>,
        lines: impl IntoIterator<Item = S>,
    ) -> Result<()> {
        let mut b = backend::buf(self);
        let (start, end) = line_limits(range);
        let lines = lines.into_iter().map(|l| nvim_oxi::String::from(l.as_ref()));
        match end {
            Some(end) => b.set_lines(start..end, false, lines)?,
            None => b.set_lines(start.., false, lines)?,
        }
        Ok(())
    }

    /// Replace text from `start` to `end` (`(row, col)`, 0-based, columns in
    /// bytes, end-exclusive) with `lines`.
    pub fn set_text<S: AsRef<str>>(
        self,
        start: (usize, usize),
        end: (usize, usize),
        lines: impl IntoIterator<Item = S>,
    ) -> Result<()> {
        let lines = lines.into_iter().map(|l| nvim_oxi::String::from(l.as_ref()));
        backend::buf(self).set_text(start.0..end.0, start.1, end.1, lines)?;
        Ok(())
    }

    /// The buffer's name (its file's full path, for a file).
    pub fn name(self) -> Result<String> {
        Ok(backend::buf(self).get_name()?.to_string_lossy().into_owned())
    }

    pub fn set_name(self, name: &str) -> Result<()> {
        Ok(backend::buf(self).set_name(name)?)
    }

    /// Mark `name` as `(row, col)`: 1-based row, 0-based byte column;
    /// `(0, 0)` when it isn't set (`'"'` is where the cursor last was).
    pub fn mark(self, name: char) -> Result<(usize, usize)> {
        Ok(backend::buf(self).get_mark(name)?)
    }

    /// A buffer-local option.
    pub fn option<T: FromValue>(self, name: &str) -> Result<T> {
        option::get_in(name, Scope::Buffer(self))
    }

    pub fn set_option(self, name: &str, value: impl IntoValue) -> Result<()> {
        option::set_in(name, value, Scope::Buffer(self))
    }

    /// A buffer variable (`b:name`).
    pub fn var<T: FromValue>(self, name: &str) -> Result<T> {
        let v: backend::Obj = backend::buf(self).get_var(name)?;
        T::from_value(backend::from_object(v.0))
    }

    pub fn set_var(self, name: &str, value: impl IntoValue) -> Result<()> {
        Ok(backend::buf(self).set_var(name, backend::Obj(backend::to_object(value.into_value())))?)
    }

    pub fn del_var(self, name: &str) -> Result<()> {
        Ok(backend::buf(self).del_var(name)?)
    }

    /// Run `f` with this buffer current (`nvim_buf_call`); nothing when the
    /// buffer is gone.
    pub fn call(self, f: impl FnOnce() -> Result<()> + 'static) -> Result<()> {
        if !self.is_valid() {
            return Ok(());
        }
        let out = std::rc::Rc::new(std::cell::RefCell::new(Ok(())));
        let slot = out.clone();
        backend::buf(self).call::<_, _, ()>(move |()| {
            *slot.borrow_mut() = f();
            Ok::<_, CbError>(())
        })?;
        std::rc::Rc::try_unwrap(out).map_or(Ok(()), |r| r.into_inner())
    }

    /// Delete the buffer; `force` discards unsaved changes.
    pub fn delete(self, force: bool) -> Result<()> {
        Ok(backend::buf(self).delete(&BufDeleteOpts::builder().force(force).build())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_become_limits() {
        assert_eq!(line_limits(..), (0, None));
        assert_eq!(line_limits(2..5), (2, Some(5)));
        assert_eq!(line_limits(2..=5), (2, Some(6)));
        assert_eq!(line_limits(3..), (3, None));
    }

    #[test]
    fn handles_are_their_ids() {
        assert_eq!(Buffer::from_id(7).id(), 7);
        assert_eq!(std::mem::size_of::<Buffer>(), 4);
    }
}
