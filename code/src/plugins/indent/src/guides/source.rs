//! Lines to measure, 1-based like Vim's line numbers, and the measures
//! scope detection takes from them (Vim's `indent()`, `prevnonblank()`,
//! `nextnonblank()`, `virtcol()`).

use std::cell::RefCell;
use std::collections::HashMap;

use wl_nvim::Buffer;

/// Lines by number (1-based).
pub trait Source {
    fn line_count(&self) -> usize;
    /// Line `lnum`, `None` past either end.
    fn line(&self, lnum: usize) -> Option<String>;
    /// Cells a tab takes (`tabstop`).
    fn tabstop(&self) -> usize;

    /// The indentation of line `lnum` in cells; `None` past either end (a
    /// blank line has the width of its whitespace, like `indent()`).
    fn indent(&self, lnum: usize) -> Option<usize> {
        self.line(lnum).map(|l| leading_width(&l, self.tabstop()))
    }

    /// Whether line `lnum` has nothing but whitespace (past the ends: yes).
    fn blank(&self, lnum: usize) -> bool {
        self.line(lnum).is_none_or(|l| is_blank(&l))
    }

    /// The last non-blank line at or above `lnum`; 0 when there is none.
    fn prev_nonblank(&self, lnum: usize) -> usize {
        let mut l = lnum.min(self.line_count());
        while l > 0 && self.blank(l) {
            l -= 1;
        }
        l
    }

    /// The first non-blank line at or below `lnum`; 0 when there is none.
    fn next_nonblank(&self, lnum: usize) -> usize {
        let count = self.line_count();
        let mut l = lnum.max(1);
        while l <= count && self.blank(l) {
            l += 1;
        }
        if l > count { 0 } else { l }
    }

    /// Cells before byte `col` (0-based) of line `lnum`: `virtcol([lnum,
    /// col])`, the cell where the character before `col` ends.
    fn virtcol(&self, lnum: usize, col: usize) -> usize {
        self.line(lnum).map_or(0, |l| width(&l[..floor_char(&l, col)], self.tabstop()))
    }
}

/// Only whitespace (or nothing).
pub fn is_blank(line: &str) -> bool {
    line.bytes().all(|b| b == b' ' || b == b'\t')
}

/// Cells taken by the leading whitespace (tabs to the next tab stop).
pub fn leading_width(line: &str, tabstop: usize) -> usize {
    let lead = line.len() - line.trim_start_matches([' ', '\t']).len();
    width(&line[..lead], tabstop)
}

/// The byte where the first non-blank character is (the line's length when
/// there is none).
pub fn first_nonblank(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Cells `text` takes from the line's start: tabs to the next tab stop,
/// every other character one cell (wide characters are rare where it
/// matters: in indentation).
fn width(text: &str, tabstop: usize) -> usize {
    let ts = tabstop.max(1);
    text.chars().fold(0, |w, c| if c == '\t' { w + ts - w % ts } else { w + 1 })
}

/// `col` moved back to a character boundary of `line`, at most its length.
fn floor_char(line: &str, col: usize) -> usize {
    let mut c = col.min(line.len());
    while !line.is_char_boundary(c) {
        c -= 1;
    }
    c
}

/// Lines read from a buffer at a time.
const CHUNK: usize = 256;

/// A buffer's lines, read a chunk at a time, each chunk once.
pub struct BufSource {
    buf: Buffer,
    count: usize,
    tabstop: usize,
    chunks: RefCell<HashMap<usize, Vec<String>>>,
}

impl BufSource {
    pub fn new(buf: Buffer) -> Self {
        let count = buf.line_count().unwrap_or(0);
        let tabstop = buf.option::<i64>("tabstop").unwrap_or(8).max(1) as usize;
        Self { buf, count, tabstop, chunks: RefCell::default() }
    }

    /// `f` on line `lnum`, without copying it; `None` past either end.
    fn with_line<R>(&self, lnum: usize, f: impl FnOnce(&str) -> R) -> Option<R> {
        if lnum == 0 || lnum > self.count {
            return None;
        }
        let (chunk, i) = ((lnum - 1) / CHUNK, (lnum - 1) % CHUNK);
        let mut chunks = self.chunks.borrow_mut();
        let lines = chunks.entry(chunk).or_insert_with(|| {
            let start = chunk * CHUNK;
            self.buf.lines(start..(start + CHUNK).min(self.count)).unwrap_or_default()
        });
        lines.get(i).map(|l| f(l))
    }
}

impl Source for BufSource {
    fn line_count(&self) -> usize {
        self.count
    }

    fn line(&self, lnum: usize) -> Option<String> {
        self.with_line(lnum, str::to_string)
    }

    fn tabstop(&self) -> usize {
        self.tabstop
    }

    fn indent(&self, lnum: usize) -> Option<usize> {
        self.with_line(lnum, |l| leading_width(l, self.tabstop))
    }

    fn blank(&self, lnum: usize) -> bool {
        self.with_line(lnum, is_blank).unwrap_or(true)
    }
}

/// Lines in memory, for tests.
#[cfg(test)]
pub struct Lines(pub Vec<&'static str>, pub usize);

#[cfg(test)]
impl Source for Lines {
    fn line_count(&self) -> usize {
        self.0.len()
    }

    fn line(&self, lnum: usize) -> Option<String> {
        lnum.checked_sub(1).and_then(|i| self.0.get(i)).map(|s| s.to_string())
    }

    fn tabstop(&self) -> usize {
        self.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_follow_tabstops() {
        assert_eq!(leading_width("    x", 4), 4);
        assert_eq!(leading_width("\tx", 4), 4);
        assert_eq!(leading_width("  \tx", 4), 4);
        assert_eq!(leading_width("\t  x", 8), 10);
        assert_eq!(leading_width("x", 4), 0);
    }

    #[test]
    fn nonblank_search() {
        let s = Lines(vec!["a", "", "  ", "b", ""], 4);
        assert_eq!(s.prev_nonblank(3), 1);
        assert_eq!(s.next_nonblank(2), 4);
        assert_eq!(s.next_nonblank(5), 0);
        assert_eq!(s.prev_nonblank(0), 0);
        assert!(s.blank(3));
        assert!(s.blank(9));
    }

    #[test]
    fn virtcol_is_cells_before() {
        let s = Lines(vec!["\tab"], 4);
        assert_eq!(s.virtcol(1, 0), 0);
        assert_eq!(s.virtcol(1, 1), 4);
        assert_eq!(s.virtcol(1, 2), 5);
    }
}
