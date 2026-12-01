//! Buffer handle and operations, through Neovim's C API (nvim-oxi).

use nvim_oxi::api::{self, opts::BufDeleteOpts};
use nvim_oxi::conversion::{FromObject, ToObject};

use crate::error::Result;
use crate::nvim::oxi;

/// A Neovim buffer, identified by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Buffer(pub i64);

/// `[start, end)` with Neovim's negative indexing (`-1` = past the last line)
/// as the usize range nvim-oxi takes.
fn line_range(buf: &api::Buffer, start: i64, end: i64) -> Result<std::ops::Range<usize>> {
    let count = buf.line_count()? as i64;
    let at = |i: i64| if i < 0 { (count + 1 + i).max(0) } else { i.min(count) } as usize;
    Ok(at(start)..at(end).max(at(start)))
}

impl Buffer {
    /// Create a scratch buffer (`nvim_create_buf(false, true)`): unlisted and
    /// throwaway — the right kind for UI.
    pub fn scratch() -> Result<Self> {
        Ok(Buffer(api::create_buf(false, true)?.handle() as i64))
    }

    /// The raw buffer number.
    pub fn id(self) -> i64 {
        self.0
    }

    fn oxi(self) -> api::Buffer {
        oxi::buf(self.0)
    }

    /// Whether the buffer still exists.
    pub fn is_valid(self) -> bool {
        self.oxi().is_valid()
    }

    /// Number of lines in the buffer.
    pub fn line_count(self) -> Result<i64> {
        Ok(self.oxi().line_count()? as i64)
    }

    /// Replace lines in `[start, end)` (end-exclusive; `-1` means last).
    pub fn set_lines<S: Into<String>>(self, start: i64, end: i64, lines: impl IntoIterator<Item = S>) -> Result<()> {
        let lines: Vec<String> = lines.into_iter().map(Into::into).collect();
        self.with_modifiable(|| {
            let mut b = self.oxi();
            let range = line_range(&b, start, end)?;
            b.set_lines(range, false, lines)?;
            Ok(())
        })
    }

    /// Replace the entire buffer contents.
    pub fn set_all<S: Into<String>>(self, lines: impl IntoIterator<Item = S>) -> Result<()> {
        self.set_lines(0, -1, lines)
    }

    /// Read lines in `[start, end)` (end-exclusive; `-1` means last).
    pub fn get_lines(self, start: i64, end: i64) -> Result<Vec<String>> {
        let b = self.oxi();
        let range = line_range(&b, start, end)?;
        Ok(b.get_lines(range, false)?.map(|l| l.to_string_lossy().into_owned()).collect())
    }

    /// The first line, or empty string if none.
    pub fn first_line(self) -> Result<String> {
        Ok(self.get_lines(0, 1)?.into_iter().next().unwrap_or_default())
    }

    /// Replace text within a line range, character-precise (`nvim_buf_set_text`;
    /// `(row, col)` are 0-based, end-exclusive, cols in bytes).
    pub fn set_text<S: Into<String>>(
        self,
        start_row: i64,
        start_col: i64,
        end_row: i64,
        end_col: i64,
        lines: impl IntoIterator<Item = S>,
    ) -> Result<()> {
        let lines: Vec<String> = lines.into_iter().map(Into::into).collect();
        self.with_modifiable(|| {
            let mut b = self.oxi();
            b.set_text(start_row as usize..end_row as usize, start_col as usize, end_col as usize, lines)?;
            Ok(())
        })
    }

    /// The buffer's full name (path).
    pub fn name(self) -> Result<String> {
        Ok(self.oxi().get_name()?.to_string_lossy().into_owned())
    }

    /// Set the buffer's name.
    pub fn set_name(self, name: &str) -> Result<()> {
        Ok(self.oxi().set_name(name)?)
    }

    /// Set a buffer-local option (e.g. `"modifiable"`, `"filetype"`).
    pub fn set_option(self, name: &str, value: impl ToObject) -> Result<()> {
        Ok(api::set_option_value(name, value, &oxi::buf_scope(self.0))?)
    }

    /// Read a buffer-local option.
    pub fn get_option<R: FromObject>(self, name: &str) -> Result<R> {
        Ok(api::get_option_value(name, &oxi::buf_scope(self.0))?)
    }

    /// Run `f` with the buffer temporarily writable, restoring `modifiable` and
    /// `readonly` afterwards. UI buffers are usually locked; this lets writes
    /// through transparently without tripping the `W10` readonly warning.
    fn with_modifiable<R>(self, f: impl FnOnce() -> Result<R>) -> Result<R> {
        let was_modifiable: bool = self.get_option("modifiable")?;
        let was_readonly: bool = self.get_option("readonly")?;
        if !was_modifiable {
            self.set_option("modifiable", true)?;
        }
        if was_readonly {
            self.set_option("readonly", false)?;
        }
        let result = f();
        if !was_modifiable {
            self.set_option("modifiable", false)?;
        }
        if was_readonly {
            self.set_option("readonly", true)?;
        }
        result
    }

    /// Lock the buffer against user edits (used by display-only widgets).
    pub fn lock(self) -> Result<()> {
        self.set_option("modifiable", false)?;
        self.set_option("readonly", true)
    }

    /// Delete the buffer (`force = true`).
    pub fn delete(self) -> Result<()> {
        Ok(self.oxi().delete(&BufDeleteOpts::builder().force(true).build())?)
    }
}
