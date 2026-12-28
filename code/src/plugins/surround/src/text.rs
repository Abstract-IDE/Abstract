//! The text around the cursor as one string, and the edits made to it.
//! Everything is a byte offset; no Neovim here.

use std::ops::Range;

/// Lines of a buffer, joined with `\n`, and the cursor in them.
pub struct Text {
    pub s: String,
    pub cursor: usize,
}

impl Text {
    /// Where the line holding `at` starts.
    pub fn line_start(&self, at: usize) -> usize {
        self.s[..at].rfind('\n').map_or(0, |i| i + 1)
    }

    /// Where the line holding `at` ends, its `\n` left out.
    pub fn line_end(&self, at: usize) -> usize {
        self.s[at..].find('\n').map_or(self.s.len(), |i| at + i)
    }

    pub fn line_of(&self, at: usize) -> Range<usize> {
        self.line_start(at)..self.line_end(at)
    }

    /// Whether only blanks are between `at` and the end of its line.
    pub fn ends_line(&self, at: usize) -> bool {
        blank(&self.s[at..self.line_end(at)])
    }

    /// Whether only blanks are before `at` on its line.
    pub fn starts_line(&self, at: usize) -> bool {
        blank(&self.s[self.line_start(at)..at])
    }

    /// `range` without the blanks (and newlines) at its ends.
    pub fn trim(&self, range: Range<usize>) -> Range<usize> {
        let s = &self.s[range.clone()];
        let trimmed = s.trim_start();
        // All blank: nothing is left, at its end.
        range.end - trimmed.len()..range.start + s.trim_end().len().max(s.len() - trimmed.len())
    }

    /// The blanks a line starts with.
    pub fn indent_of(&self, line: &Range<usize>) -> &str {
        let s = &self.s[line.clone()];
        &s[..s.len() - s.trim_start_matches([' ', '\t']).len()]
    }

    /// The lines that start within `range`.
    pub fn lines_in(&self, range: Range<usize>) -> Vec<Range<usize>> {
        self.s[range.clone()].match_indices('\n').map(|(i, _)| self.line_of(range.start + i + 1)).collect()
    }
}

pub fn blank(s: &str) -> bool {
    s.chars().all(|c| c == ' ' || c == '\t')
}

/// `range` of the text becomes `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self { range, text: text.into() }
    }

    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self::new(at..at, text)
    }
}

/// Where `at` is once `edits` (in order, not overlapping) are made. What is
/// inserted right there goes before it.
pub fn moved(edits: &[Edit], at: usize) -> usize {
    let mut shift = 0isize;
    for e in edits {
        if at < e.range.start {
            break;
        }
        if at < e.range.end {
            // Replaced: as far into the new text as it was in the old one.
            let into = (at - e.range.start).min(e.text.len().saturating_sub(1));
            return (e.range.start + into).saturating_add_signed(shift);
        }
        shift += e.text.len() as isize - e.range.len() as isize;
    }
    at.saturating_add_signed(shift)
}

/// How the buffer indents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indent {
    /// Columns per level.
    pub shift: usize,
    pub tabstop: usize,
    /// With spaces, not tabs.
    pub spaces: bool,
}

impl Indent {
    pub fn width(&self, blanks: &str) -> usize {
        blanks.chars().fold(0, |w, c| if c == '\t' { (w / self.tabstop + 1) * self.tabstop } else { w + 1 })
    }

    pub fn blanks(&self, width: usize) -> String {
        if self.spaces {
            return " ".repeat(width);
        }
        "\t".repeat(width / self.tabstop) + &" ".repeat(width % self.tabstop)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// `|` is the cursor.
    pub fn text(s: &str) -> Text {
        let cursor = s.find('|').expect("no cursor");
        Text { s: s.replacen('|', "", 1), cursor }
    }

    pub fn apply(text: &Text, edits: &[Edit]) -> String {
        let mut s = text.s.clone();
        for e in edits.iter().rev() {
            s.replace_range(e.range.clone(), &e.text);
        }
        s
    }

    #[test]
    fn trimmed_ranges() {
        let t = text("|  ab \n");
        assert_eq!(t.trim(0..6), 2..4);
        assert_eq!(t.trim(2..4), 2..4);
        assert_eq!(t.trim(0..2), 2..2);
        assert_eq!(t.trim(3..3), 3..3);
    }

    #[test]
    fn positions_follow_the_edits() {
        let edits = [Edit::insert(2, "(("), Edit::new(4..6, "")];
        assert_eq!([0, 1, 2, 3, 4, 5, 6, 7].map(|at| moved(&edits, at)), [0, 1, 4, 5, 6, 6, 6, 7]);
    }

    #[test]
    fn indentation() {
        let tabs = Indent { shift: 4, tabstop: 4, spaces: false };
        assert_eq!(tabs.width(" \t  "), 6);
        assert_eq!(tabs.blanks(6), "\t  ");
        assert_eq!(Indent { spaces: true, ..tabs }.blanks(3), "   ");
    }
}
