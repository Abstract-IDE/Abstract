//! Namespaces, extmarks and decoration providers.

use nvim_oxi::api::{
    self,
    opts::{DecorationProviderOpts, GetExtmarksOpts, OnEndArgs, OnRangeArgs, OnStartArgs, OnWinArgs, SetExtmarkOpts},
    types::{ExtmarkHlMode, ExtmarkPosition, ExtmarkVirtTextPosition},
};

use crate::backend::{self, CbError};
use crate::buffer::line_limits;
use crate::error::Result;
use crate::{Buffer, Window};

/// A namespace: a layer of extmarks that can be cleared at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Namespace(u32);

impl Namespace {
    /// Create (or get) the namespace named `name`.
    pub fn create(name: &str) -> Self {
        Namespace(api::create_namespace(name))
    }

    /// A new anonymous namespace.
    pub fn anonymous() -> Self {
        Namespace(api::create_namespace(""))
    }

    pub const fn from_id(id: u32) -> Self {
        Namespace(id)
    }

    pub const fn id(self) -> u32 {
        self.0
    }
}

/// Where virtual text goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VirtTextPos {
    /// After the end of the line.
    #[default]
    Eol,
    /// Over the text at the mark.
    Overlay,
    /// Right-aligned in the window.
    RightAlign,
    /// At the mark, shifting the text.
    Inline,
}

/// How virtual text highlights mix with the text's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HlMode {
    #[default]
    Replace,
    Combine,
    Blend,
}

/// A piece of virtual text and its highlight group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chunk {
    pub text: String,
    pub hl: Option<String>,
}

impl Chunk {
    pub fn new(text: impl Into<String>, hl: Option<impl Into<String>>) -> Self {
        Self { text: text.into(), hl: hl.map(Into::into) }
    }
}

impl From<&str> for Chunk {
    fn from(text: &str) -> Self {
        Chunk { text: text.into(), hl: None }
    }
}

impl From<(&str, &str)> for Chunk {
    fn from((text, hl): (&str, &str)) -> Self {
        Chunk { text: text.into(), hl: Some(hl.into()) }
    }
}

/// An extmark's decorations (`nvim_buf_set_extmark`'s options). Unset
/// fields are not sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extmark {
    /// Reuse (move/replace) the mark with this id.
    pub id: Option<u32>,
    pub end_row: Option<usize>,
    pub end_col: Option<usize>,
    /// Highlight the range with this group.
    pub hl_group: Option<String>,
    /// Continue the highlight to the end of the line.
    pub hl_eol: bool,
    /// Highlight the whole line.
    pub line_hl_group: Option<String>,
    pub virt_text: Vec<Chunk>,
    pub virt_text_pos: VirtTextPos,
    /// Put the virtual text at this screen column of the window (instead of
    /// at the mark's column).
    pub virt_text_win_col: Option<u32>,
    /// Repeat the virtual text on the continuation rows of a wrapped line.
    pub virt_text_repeat_linebreak: bool,
    pub hl_mode: Option<HlMode>,
    /// Whole virtual lines below (or above) the row.
    pub virt_lines: Vec<Vec<Chunk>>,
    pub virt_lines_above: bool,
    /// Sign-column text (1–2 cells).
    pub sign_text: Option<String>,
    pub sign_hl_group: Option<String>,
    /// Conceal the range, showing this char (`Some(None)`: nothing).
    pub conceal: Option<Option<char>>,
    pub priority: Option<u32>,
    /// Whether text put in at the mark goes before it (Neovim's default) or,
    /// `Some(false)`, after it. A cursor at the mark is after inline text of
    /// the latter.
    pub right_gravity: Option<bool>,
    /// For this redraw only: valid inside a [`DecorationProvider`]'s callbacks.
    pub ephemeral: bool,
    /// Place the mark even when its line or column is past the end
    /// (`strict = false`, clamped by Neovim).
    pub lenient: bool,
}

/// Chunks as nvim-oxi takes them: no group is an empty group list.
fn chunks(c: &[Chunk]) -> Vec<(&str, Vec<&str>)> {
    c.iter().map(|c| (c.text.as_str(), c.hl.as_deref().into_iter().collect())).collect()
}

impl Extmark {
    fn to_backend(&self) -> SetExtmarkOpts {
        let mut b = SetExtmarkOpts::builder();
        if let Some(id) = self.id {
            b.id(id);
        }
        if let Some(r) = self.end_row {
            b.end_row(r);
        }
        if let Some(c) = self.end_col {
            b.end_col(c);
        }
        if let Some(g) = &self.hl_group {
            b.hl_group(g.as_str());
        }
        if self.hl_eol {
            b.hl_eol(true);
        }
        if let Some(g) = &self.line_hl_group {
            b.line_hl_group(g.as_str());
        }
        if !self.virt_text.is_empty() {
            b.virt_text(chunks(&self.virt_text));
            b.virt_text_pos(match self.virt_text_pos {
                VirtTextPos::Eol => ExtmarkVirtTextPosition::Eol,
                VirtTextPos::Overlay => ExtmarkVirtTextPosition::Overlay,
                VirtTextPos::RightAlign => ExtmarkVirtTextPosition::RightAlign,
                VirtTextPos::Inline => ExtmarkVirtTextPosition::Inline,
            });
        }
        if let Some(c) = self.virt_text_win_col {
            b.virt_text_win_col(c);
        }
        if self.virt_text_repeat_linebreak {
            b.virt_text_repeat_linebreak(true);
        }
        if let Some(m) = self.hl_mode {
            b.hl_mode(match m {
                HlMode::Replace => ExtmarkHlMode::Replace,
                HlMode::Combine => ExtmarkHlMode::Combine,
                HlMode::Blend => ExtmarkHlMode::Blend,
            });
        }
        if !self.virt_lines.is_empty() {
            b.virt_lines(self.virt_lines.iter().map(|l| chunks(l)));
            if self.virt_lines_above {
                b.virt_lines_above(true);
            }
        }
        if let Some(s) = &self.sign_text {
            b.sign_text(s);
        }
        if let Some(g) = &self.sign_hl_group {
            b.sign_hl_group(g.as_str());
        }
        if let Some(c) = self.conceal {
            b.conceal(c);
        }
        if let Some(right) = self.right_gravity {
            b.right_gravity(right);
        }
        if let Some(p) = self.priority {
            b.priority(p);
        }
        if self.ephemeral {
            b.ephemeral(true);
        }
        if self.lenient {
            b.strict(false);
        }
        b.build()
    }
}

/// A placed extmark: its id and 0-based position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtmarkPos {
    pub id: u32,
    pub row: usize,
    pub col: usize,
}

impl Buffer {
    /// Place an extmark at `(row, col)` (0-based, columns in bytes). Returns
    /// its id.
    pub fn set_extmark(self, ns: Namespace, row: usize, col: usize, mark: &Extmark) -> Result<u32> {
        Ok(backend::buf(self).set_extmark(ns.0, row, col, &mark.to_backend())?)
    }

    /// Highlight bytes `start_col..end_col` of `row` with `group` — the
    /// common case of [`set_extmark`](Self::set_extmark), without building
    /// an [`Extmark`].
    pub fn highlight(self, ns: Namespace, row: usize, start_col: usize, end_col: usize, group: &str) -> Result<u32> {
        let opts = SetExtmarkOpts::builder().end_col(end_col).hl_group(group).build();
        Ok(backend::buf(self).set_extmark(ns.0, row, start_col, &opts)?)
    }

    pub fn del_extmark(self, ns: Namespace, id: u32) -> Result<()> {
        Ok(backend::buf(self).del_extmark(ns.0, id)?)
    }

    /// Remove `ns`'s extmarks on the lines in `range` (`..`: all).
    pub fn clear_namespace(self, ns: Namespace, range: impl std::ops::RangeBounds<usize>) -> Result<()> {
        let mut b = backend::buf(self);
        match line_limits(range) {
            (start, Some(end)) => b.clear_namespace(ns.0, start..end)?,
            (start, None) => b.clear_namespace(ns.0, start..)?,
        }
        Ok(())
    }

    /// `ns`'s extmarks from `start` to `end` (`(row, col)`, inclusive; `None`
    /// for the buffer's start/end).
    pub fn extmarks(
        self,
        ns: Namespace,
        start: Option<(usize, usize)>,
        end: Option<(usize, usize)>,
    ) -> Result<Vec<ExtmarkPos>> {
        // Past the end is clamped by Neovim.
        const END: usize = i32::MAX as usize;
        let start = ExtmarkPosition::ByTuple(start.unwrap_or((0, 0)));
        let end = ExtmarkPosition::ByTuple(end.unwrap_or((END, END)));
        let marks = backend::buf(self).get_extmarks(ns.0, start, end, &GetExtmarksOpts::default())?;
        Ok(marks.map(|(id, row, col, _)| ExtmarkPos { id, row, col }).collect())
    }
}

// -----------------------------------------------------------------------------
// Decoration providers
// -----------------------------------------------------------------------------

/// A window about to be redrawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawWin {
    pub win: Window,
    pub buf: Buffer,
    /// First row to be drawn (0-based).
    pub toprow: usize,
    /// Last row to be drawn (0-based, inclusive).
    pub botrow: usize,
}

/// A range of text about to be drawn, as handed to
/// [`DecorationProvider::on_range`]: positions are 0-based `(row, byte
/// column)`, the end is exclusive. `(row, 0)` as the end includes the line end
/// of the row before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawRange {
    pub win: Window,
    pub buf: Buffer,
    pub start: (usize, usize),
    pub end: (usize, usize),
}

impl DrawRange {
    /// The rows it touches.
    pub fn rows(&self) -> std::ops::Range<usize> {
        self.start.0..self.end.0 + usize::from(self.end.1 > 0)
    }

    /// Whether `(row, col)` is in it (a line's end is at its length).
    pub fn contains(&self, row: usize, col: usize) -> bool {
        (self.start..self.end).contains(&(row, col))
    }
}

type OnStart = Box<dyn FnMut(u32) -> bool>;
type OnWin = Box<dyn FnMut(DrawWin) -> bool>;
type OnRange = Box<dyn FnMut(DrawRange)>;
type OnEnd = Box<dyn FnMut(u32)>;

/// Draw extmarks while Neovim redraws (`nvim_set_decoration_provider`),
/// instead of keeping them in the buffer: always current, and nothing is
/// done off screen. Place [`Extmark::ephemeral`] marks from the callbacks.
///
/// Neovim restricts what may run during redraw: read state and place
/// ephemeral marks; don't change buffers or windows.
#[derive(Default)]
#[must_use = "attach it to a namespace"]
pub struct DecorationProvider {
    on_start: Option<OnStart>,
    on_win: Option<OnWin>,
    on_range: Option<OnRange>,
    on_end: Option<OnEnd>,
}

impl DecorationProvider {
    pub fn new() -> Self {
        Self::default()
    }

    /// At the start of a redraw cycle (with the display tick); `false` skips
    /// this cycle.
    pub fn on_start(mut self, f: impl FnMut(u32) -> bool + 'static) -> Self {
        self.on_start = Some(Box::new(f));
        self
    }

    /// For each window being redrawn; `false` skips its lines.
    pub fn on_win(mut self, f: impl FnMut(DrawWin) -> bool + 'static) -> Self {
        self.on_win = Some(Box::new(f));
        self
    }

    /// For each range of text drawn. It may span lines, and a line may come in
    /// several ranges.
    pub fn on_range(mut self, f: impl FnMut(DrawRange) + 'static) -> Self {
        self.on_range = Some(Box::new(f));
        self
    }

    /// At the end of the redraw cycle.
    pub fn on_end(mut self, f: impl FnMut(u32) + 'static) -> Self {
        self.on_end = Some(Box::new(f));
        self
    }

    /// Install for `ns`, replacing any provider it had.
    pub fn attach(self, ns: Namespace) -> Result<()> {
        let mut o = DecorationProviderOpts::builder();
        if let Some(mut f) = self.on_start {
            o.on_start(move |(_, tick): OnStartArgs| Ok::<_, CbError>(f(tick)));
        }
        if let Some(mut f) = self.on_win {
            o.on_win(move |(_, win, buf, toprow, botrow): OnWinArgs| {
                let w = DrawWin {
                    win: backend::from_win(&win),
                    buf: backend::from_buf(&buf),
                    toprow: toprow as usize,
                    botrow: botrow as usize,
                };
                Ok::<_, CbError>(f(w))
            });
        }
        if let Some(mut f) = self.on_range {
            o.on_range(move |(_, win, buf, row, col, end_row, end_col): OnRangeArgs| {
                f(DrawRange {
                    win: backend::from_win(&win),
                    buf: backend::from_buf(&buf),
                    start: (row, col),
                    end: (end_row, end_col),
                });
                // `false` would skip the window's other ranges.
                Ok::<_, CbError>(true)
            });
        }
        if let Some(mut f) = self.on_end {
            o.on_end(move |(_, tick): OnEndArgs| {
                f(tick);
                Ok::<_, CbError>(())
            });
        }
        api::set_decoration_provider(ns.0, &o.build())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(start: (usize, usize), end: (usize, usize)) -> DrawRange {
        DrawRange { win: Window::from_raw(1), buf: Buffer::from_raw(1), start, end }
    }

    #[test]
    fn draw_range_rows_and_positions() {
        // Whole lines 1 and 2: their line ends are in, row 3 isn't.
        let r = range((1, 0), (3, 0));
        assert_eq!(r.rows(), 1..3);
        assert!(r.contains(1, 0) && r.contains(2, 999));
        assert!(!r.contains(0, 5) && !r.contains(3, 0));
        // Part of one line.
        let r = range((4, 2), (4, 6));
        assert_eq!(r.rows(), 4..5);
        assert!(r.contains(4, 2) && r.contains(4, 5));
        assert!(!r.contains(4, 1) && !r.contains(4, 6));
    }
}
