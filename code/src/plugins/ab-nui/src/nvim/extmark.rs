//! Highlight namespaces and extmark decorations: range highlights, virtual
//! text, virtual lines, signs, and conceal — everything `nvim_buf_set_extmark`
//! offers that a UI needs.

use nvim_oxi::api::{
    self,
    opts::{GetExtmarksOpts, SetExtmarkOpts},
    types::{ExtmarkHlMode, ExtmarkVirtTextPosition},
};

use crate::error::Result;
use crate::nvim::buffer::Buffer;
use crate::nvim::oxi;
use crate::text::Line;

/// Where inline virtual text is placed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VirtTextPos {
    /// After the end of the line (the default).
    #[default]
    Eol,
    /// Over the text at the mark position.
    Overlay,
    /// Right-aligned in the window.
    RightAlign,
    /// Inline at the mark position, shifting the text.
    Inline,
}

impl VirtTextPos {
    fn to_oxi(self) -> ExtmarkVirtTextPosition {
        match self {
            VirtTextPos::Eol => ExtmarkVirtTextPosition::Eol,
            VirtTextPos::Overlay => ExtmarkVirtTextPosition::Overlay,
            VirtTextPos::RightAlign => ExtmarkVirtTextPosition::RightAlign,
            VirtTextPos::Inline => ExtmarkVirtTextPosition::Inline,
        }
    }
}

/// How virtual text highlights mix with the text's own highlights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HlMode {
    /// Only the virtual text's highlight (the default).
    #[default]
    Replace,
    /// Combine with the underlying highlights.
    Combine,
    /// Blend with the underlying highlights (for `blend`ed groups).
    Blend,
}

impl HlMode {
    fn to_oxi(self) -> ExtmarkHlMode {
        match self {
            HlMode::Replace => ExtmarkHlMode::Replace,
            HlMode::Combine => ExtmarkHlMode::Combine,
            HlMode::Blend => ExtmarkHlMode::Blend,
        }
    }
}

/// Options for [`Namespace::set_extmark`]. All fields optional; a [`Line`]
/// maps 1:1 onto a virt-text chunk list (`[[text, hl], ...]`).
#[derive(Clone, Debug, Default)]
pub struct ExtmarkOpts {
    /// Reuse/replace an existing mark id.
    pub id: Option<i64>,
    pub end_row: Option<i64>,
    pub end_col: Option<i64>,
    /// Highlight the marked range with this group.
    pub hl_group: Option<String>,
    /// Continue the highlight to the end of the line.
    pub hl_eol: bool,
    /// Highlight the whole line with this group.
    pub line_hl_group: Option<String>,
    /// Virtual text chunks shown at [`ExtmarkOpts::virt_text_pos`].
    pub virt_text: Option<Line>,
    pub virt_text_pos: Option<VirtTextPos>,
    /// How [`ExtmarkOpts::virt_text`] mixes with the text's highlights.
    pub hl_mode: Option<HlMode>,
    /// Whole virtual lines below (or above) the marked row.
    pub virt_lines: Option<Vec<Line>>,
    pub virt_lines_above: bool,
    /// Sign-column text (1–2 cells) and its highlight.
    pub sign_text: Option<String>,
    pub sign_hl_group: Option<String>,
    /// Conceal the marked range, showing this (possibly empty) char instead.
    pub conceal: Option<String>,
    pub priority: Option<i64>,
    /// Draw for this redraw only. Valid only inside a decoration provider's
    /// callbacks (see [`crate::nvim::decoration_provider`]).
    pub ephemeral: bool,
}

/// A [`Line`] as virt-text chunks: `(text, highlight groups)`, no group
/// being an empty list.
fn chunks(line: &Line) -> Vec<(&str, Vec<&str>)> {
    line.spans
        .iter()
        .map(|span| (span.text.as_str(), span.hl.as_deref().into_iter().collect()))
        .collect()
}

impl ExtmarkOpts {
    fn to_oxi(&self) -> SetExtmarkOpts {
        let mut b = SetExtmarkOpts::builder();
        if let Some(id) = self.id {
            b.id(id as u32);
        }
        if let Some(end_row) = self.end_row {
            b.end_row(end_row.max(0) as usize);
        }
        if let Some(end_col) = self.end_col {
            b.end_col(end_col.max(0) as usize);
        }
        if let Some(group) = &self.hl_group {
            b.hl_group(group.as_str());
        }
        if self.hl_eol {
            b.hl_eol(true);
        }
        if let Some(group) = &self.line_hl_group {
            b.line_hl_group(group.as_str());
        }
        if let Some(line) = &self.virt_text {
            b.virt_text(chunks(line));
            b.virt_text_pos(self.virt_text_pos.unwrap_or_default().to_oxi());
            if let Some(mode) = self.hl_mode {
                b.hl_mode(mode.to_oxi());
            }
        }
        if let Some(lines) = &self.virt_lines {
            b.virt_lines(lines.iter().map(chunks));
            if self.virt_lines_above {
                b.virt_lines_above(true);
            }
        }
        if let Some(sign) = &self.sign_text {
            b.sign_text(sign);
            if let Some(group) = &self.sign_hl_group {
                b.sign_hl_group(group.as_str());
            }
        }
        if let Some(conceal) = &self.conceal {
            b.conceal(conceal.chars().next());
        }
        if let Some(priority) = self.priority {
            b.priority(priority.max(0) as u32);
        }
        if self.ephemeral {
            b.ephemeral(true);
        }
        b.build()
    }
}

/// A placed extmark, as returned by [`Namespace::get_extmarks`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtmarkInfo {
    pub id: i64,
    pub row: i64,
    pub col: i64,
}

/// A highlight namespace — an isolated layer of extmarks we can clear wholesale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Namespace(pub i64);

impl Namespace {
    /// Create (or fetch) a named namespace.
    pub fn create(name: &str) -> Result<Self> {
        Ok(Namespace(api::create_namespace(name) as i64))
    }

    pub fn id(self) -> i64 {
        self.0
    }

    /// Remove all extmarks this namespace owns in `buf`.
    pub fn clear(self, buf: Buffer) -> Result<()> {
        Ok(oxi::buf(buf.id()).clear_namespace(self.0 as u32, 0..)?)
    }

    /// Place an extmark at `(row, col)` (0-based) with the given decorations.
    /// Returns the mark id.
    pub fn set_extmark(self, buf: Buffer, row: i64, col: i64, opts: &ExtmarkOpts) -> Result<i64> {
        let id =
            oxi::buf(buf.id()).set_extmark(self.0 as u32, row.max(0) as usize, col.max(0) as usize, &opts.to_oxi())?;
        Ok(id as i64)
    }

    /// Delete one extmark by id.
    pub fn del_extmark(self, buf: Buffer, id: i64) -> Result<()> {
        Ok(oxi::buf(buf.id()).del_extmark(self.0 as u32, id as u32)?)
    }

    /// List this namespace's extmarks in `buf` between two `(row, col)`
    /// positions (inclusive; use `(0, 0)` and `(-1, -1)` for all).
    pub fn get_extmarks(self, buf: Buffer, start: (i64, i64), end: (i64, i64)) -> Result<Vec<ExtmarkInfo>> {
        use nvim_oxi::api::types::ExtmarkPosition;
        // A negative position is the end of the buffer.
        const END: usize = i32::MAX as usize;
        let pos = |(row, col): (i64, i64)| {
            let at = |v: i64| if v < 0 { END } else { v as usize };
            ExtmarkPosition::ByTuple((at(row), at(col)))
        };
        let marks =
            oxi::buf(buf.id()).get_extmarks(self.0 as u32, pos(start), pos(end), &GetExtmarksOpts::default())?;
        Ok(marks
            .map(|(id, row, col, _)| ExtmarkInfo { id: id as i64, row: row as i64, col: col as i64 })
            .collect())
    }

    /// Highlight a byte range on `row` (0-based) with `group`.
    pub fn highlight(self, buf: Buffer, row: i64, start_col: i64, end_col: i64, group: &str) -> Result<()> {
        let opts = ExtmarkOpts { end_col: Some(end_col), hl_group: Some(group.to_string()), ..Default::default() };
        self.set_extmark(buf, row, start_col, &opts)?;
        Ok(())
    }
}
