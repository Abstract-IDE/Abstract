//! Painting styled rows into a buffer — with diffing.
//!
//! A frame is a list of [`Row`]s: the row's text plus the byte ranges to
//! highlight. A [`Renderer`] remembers the last frame it painted into its
//! buffer and, for the next one, sends Neovim only the rows that changed,
//! straight through its C API (nvim-oxi): no Lua in between.
//!
//! For a typical interaction (moving a selection, ticking a spinner, typing a
//! character) that is one or two rows instead of the whole buffer, which also
//! means Neovim only has to redraw those rows.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use nvim_oxi::api::{self, opts::SetExtmarkOpts};

use crate::error::{Error, Result};
use crate::nvim::buffer::Buffer;
use crate::nvim::extmark::Namespace;
use crate::nvim::oxi;
use crate::text::Line;

/// A highlighted byte range `[start, end)` of a row.
#[derive(Clone, Debug)]
pub struct Mark {
    pub start: u32,
    pub end: u32,
    pub hl: Rc<str>,
}

impl PartialEq for Mark {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && self.end == other.end && (Rc::ptr_eq(&self.hl, &other.hl) || self.hl == other.hl)
    }
}

/// One buffer line of a frame: its text and its highlights (in column order).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub text: String,
    pub marks: Vec<Mark>,
}

/// What a line break inside one row of a frame is shown as.
pub const LINE_BREAK: char = '↵';

/// `s` as a single buffer line: every line break (`\r\n`, `\n` or `\r`)
/// becomes one [`LINE_BREAK`] (a buffer line cannot hold a `\n`, and a `\r`
/// would show as a two-cell `^M`). Borrows when there is nothing to replace.
pub fn single_line(s: &str) -> Cow<'_, str> {
    if !s.contains(['\n', '\r']) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 2);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push(LINE_BREAK);
            },
            '\n' => out.push(LINE_BREAK),
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

impl Row {
    /// Flatten a styled [`Line`]: concatenate the span texts and turn each
    /// highlighted span into a [`Mark`] (adjacent spans sharing a group merge).
    /// Line breaks inside a span are shown as [`LINE_BREAK`] (see
    /// [`single_line`]).
    pub fn from_line(line: &Line) -> Self {
        let mut row =
            Row { text: String::with_capacity(line.spans.iter().map(|s| s.text.len()).sum()), marks: Vec::new() };
        for span in &line.spans {
            let start = row.text.len() as u32;
            row.text.push_str(&single_line(&span.text));
            let end = row.text.len() as u32;
            let Some(hl) = &span.hl else { continue };
            if start == end {
                continue;
            }
            match row.marks.last_mut() {
                Some(last) if last.end == start && *last.hl == **hl => last.end = end,
                _ => row.marks.push(Mark { start, end, hl: Rc::from(hl.as_str()) }),
            }
        }
        row
    }
}

/// What a [`Renderer`] knows about its buffer.
struct State {
    /// The frame currently in the buffer.
    rows: Vec<Row>,
    /// The buffer's `changedtick` after that frame was painted; `None` when
    /// the buffer's contents are unknown (nothing painted yet, or it was
    /// changed behind our back).
    tick: Option<i64>,
}

/// Paints frames into one buffer/namespace, diffing against the previous one.
pub struct Renderer {
    buf: Buffer,
    ns: Namespace,
    state: RefCell<State>,
}

impl Renderer {
    pub fn new(buf: Buffer, ns: Namespace) -> Self {
        Self { buf, ns, state: RefCell::new(State { rows: Vec::new(), tick: None }) }
    }

    /// Forget the last frame, so the next [`render`](Self::render) repaints
    /// the whole buffer. Needed after writing to the buffer by other means.
    pub fn invalidate(&self) {
        if let Ok(mut state) = self.state.try_borrow_mut() {
            state.tick = None;
        }
    }

    /// Make the buffer show `rows`.
    pub fn render(&self, rows: Vec<Row>) -> Result<()> {
        // Take the previous frame out instead of holding a borrow across the
        // call into Neovim: should that call re-enter this renderer, the
        // nested render simply sees an unknown buffer and paints in full.
        let (prev, tick) = {
            let Ok(mut state) = self.state.try_borrow_mut() else {
                return Err(Error::invalid("re-entrant render"));
            };
            (std::mem::take(&mut state.rows), state.tick.take())
        };

        let mut painted = None;
        if let Some(tick) = tick
            && prev.len() == rows.len()
        {
            let runs = changed_runs(&prev, &rows);
            painted = if runs.is_empty() {
                Some(tick)
            } else {
                // None: the buffer is not what we diffed against → repaint.
                self.paint(&rows, &runs, Some(tick))?
            };
        }

        let tick = match painted {
            Some(tick) => tick,
            None => {
                let whole = Run { start: 0, len: rows.len(), text_changed: true };
                self.paint(&rows, &[whole], None)?.ok_or_else(|| Error::invalid("buffer is no longer valid"))?
            },
        };

        if let Ok(mut state) = self.state.try_borrow_mut() {
            // If a nested render already recorded a frame, the buffer is a mix
            // of both: leave it marked unknown so the next frame repaints.
            if state.tick.is_none() && state.rows.is_empty() {
                state.rows = rows;
                state.tick = Some(tick);
            } else {
                state.tick = None;
                state.rows.clear();
            }
        }
        Ok(())
    }
}

impl Renderer {
    /// Paint `runs` of `rows` into the buffer; `expect` is the changedtick of
    /// the frame they were diffed against, `None` to replace the whole buffer.
    /// Returns the changedtick afterwards, or `None` without touching anything
    /// when the buffer is not in the state the diff expected (someone else
    /// edited it).
    fn paint(&self, rows: &[Row], runs: &[Run], expect: Option<i64>) -> Result<Option<i64>> {
        let mut buf = oxi::buf(self.buf.id());
        if !buf.is_valid() {
            return Err(Error::invalid("buffer is no longer valid"));
        }
        if let Some(tick) = expect
            && (buf.get_changedtick()? as i64 != tick || buf.line_count()? != rows.len())
        {
            return Ok(None);
        }

        let scope = oxi::buf_scope(self.buf.id());
        let modifiable: bool = api::get_option_value("modifiable", &scope)?;
        let readonly: bool = api::get_option_value("readonly", &scope)?;
        if !modifiable {
            api::set_option_value("modifiable", true, &scope)?;
        }
        if readonly {
            api::set_option_value("readonly", false, &scope)?;
        }

        let ns = self.ns.id() as u32;
        let result = (|| -> Result<()> {
            for run in runs {
                let slice = &rows[run.start..run.start + run.len];
                let range = if expect.is_none() { 0..usize::MAX } else { run.start..run.start + run.len };
                if run.text_changed {
                    // A line break would make Neovim reject the whole frame.
                    // Rows from `Row::from_line` never have one; for hand-built
                    // rows, blank it (byte-for-byte, so the marks stay valid).
                    let lines = slice.iter().map(|r| {
                        if r.text.contains(['\n', '\r']) {
                            Cow::Owned(r.text.replace(['\n', '\r'], " "))
                        } else {
                            Cow::Borrowed(r.text.as_str())
                        }
                    });
                    if expect.is_none() {
                        buf.set_lines(.., false, lines)?;
                    } else {
                        buf.set_lines(range.clone(), false, lines)?;
                    }
                }
                if expect.is_none() {
                    buf.clear_namespace(ns, ..)?;
                } else {
                    buf.clear_namespace(ns, range)?;
                }
                for (offset, row) in slice.iter().enumerate() {
                    for mark in &row.marks {
                        let opts = SetExtmarkOpts::builder().end_col(mark.end as usize).hl_group(&*mark.hl).build();
                        buf.set_extmark(ns, run.start + offset, mark.start as usize, &opts)?;
                    }
                }
            }
            Ok(())
        })();

        if !modifiable {
            api::set_option_value("modifiable", false, &scope)?;
        }
        if readonly {
            api::set_option_value("readonly", true, &scope)?;
        }
        result?;
        Ok(Some(buf.get_changedtick()? as i64))
    }
}

/// A maximal range of consecutive rows that differ from the previous frame.
struct Run {
    start: usize,
    len: usize,
    /// Whether any row's text (not just its highlights) changed.
    text_changed: bool,
}

fn changed_runs(prev: &[Row], next: &[Row]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for (i, (old, new)) in prev.iter().zip(next).enumerate() {
        let text_changed = old.text != new.text;
        if !text_changed && old.marks == new.marks {
            continue;
        }
        match runs.last_mut() {
            Some(run) if run.start + run.len == i => {
                run.len += 1;
                run.text_changed |= text_changed;
            },
            _ => runs.push(Run { start: i, len: 1, text_changed }),
        }
    }
    runs
}

/// Render styled [`Line`]s into `buf`, painting span highlights via `ns`.
///
/// This is the stateless form: it replaces the whole buffer and every extmark
/// of the namespace. Anything that repaints the same buffer repeatedly should
/// keep a [`Renderer`] instead, so only changes are sent.
pub fn render(buf: Buffer, ns: Namespace, lines: &[Line]) -> Result<()> {
    Renderer::new(buf, ns).render(lines.iter().map(Row::from_line).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Span;

    fn row(text: &str, marks: &[(u32, u32, &str)]) -> Row {
        Row {
            text: text.into(),
            marks: marks.iter().map(|&(start, end, hl)| Mark { start, end, hl: Rc::from(hl) }).collect(),
        }
    }

    #[test]
    fn from_line_uses_byte_offsets_and_merges_neighbours() {
        let line = Line::from_spans([
            Span::raw("é "),
            Span::hl("ab", "A"),
            Span::hl("cd", "A"),
            Span::hl("", "B"),
            Span::hl("ef", "B"),
            Span::raw("gh"),
        ]);
        assert_eq!(Row::from_line(&line), row("é abcdefgh", &[(3, 7, "A"), (7, 9, "B")]));
    }

    #[test]
    fn line_breaks_become_one_visible_cell() {
        assert_eq!(single_line("plain"), "plain");
        assert_eq!(single_line("a\nb\r\nc\rd"), "a↵b↵c↵d");
        let line = Line::from_spans([Span::raw("x\n"), Span::hl("y", "A")]);
        assert_eq!(Row::from_line(&line), row("x↵y", &[(4, 5, "A")]));
    }

    #[test]
    fn identical_frames_have_no_runs() {
        let a = vec![row("one", &[(0, 3, "A")]), row("two", &[])];
        assert!(changed_runs(&a, &a.clone()).is_empty());
    }

    #[test]
    fn runs_group_consecutive_changes() {
        let prev = vec![row("a", &[]), row("b", &[]), row("c", &[]), row("d", &[]), row("e", &[])];
        let mut next = prev.clone();
        next[1].text = "B".into();
        next[2].marks.push(Mark { start: 0, end: 1, hl: Rc::from("X") });
        next[4].marks.push(Mark { start: 0, end: 1, hl: Rc::from("X") });
        let runs = changed_runs(&prev, &next);
        assert_eq!(runs.len(), 2);
        assert_eq!((runs[0].start, runs[0].len, runs[0].text_changed), (1, 2, true));
        // Only a highlight changed here: the text need not be resent.
        assert_eq!((runs[1].start, runs[1].len, runs[1].text_changed), (4, 1, false));
    }

    #[test]
    fn marks_compare_by_group_name() {
        let a = Mark { start: 0, end: 1, hl: Rc::from("Same") };
        let b = Mark { start: 0, end: 1, hl: Rc::from("Same") };
        assert_eq!(a, b);
        assert_ne!(a, Mark { start: 0, end: 1, hl: Rc::from("Other") });
    }
}
