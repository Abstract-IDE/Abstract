//! Which guides a line gets. Pure: no Neovim here.

use std::collections::{HashMap, HashSet};

use super::source::Source;

/// The indentation lines are drawn with, worked out once per buffer change
/// (kept while the buffer's `changedtick` stays the same).
#[derive(Default)]
pub struct Levels {
    indents: HashMap<usize, usize>,
    blanks: HashSet<usize>,
    /// The last run of blank lines met: the non-blank lines around it (0:
    /// none) — the blank lines of one run share them, found once.
    gap: Option<(usize, usize)>,
}

impl Levels {
    /// The indentation line `lnum` is drawn with. A blank line takes the
    /// smaller of the non-blank lines around it, one level more when they
    /// differ: so a blank line inside a block keeps the block's guides.
    pub fn indent(&mut self, src: &impl Source, lnum: usize, shiftwidth: usize) -> usize {
        if let Some(&i) = self.indents.get(&lnum) {
            return i;
        }
        let indent = if src.blank(lnum) {
            self.blanks.insert(lnum);
            let (prev, next) = match self.gap {
                Some((p, n)) if p < lnum && (n == 0 || lnum < n) && (p > 0 || n > 0) => (p, n),
                _ => (src.prev_nonblank(lnum), src.next_nonblank(lnum)),
            };
            self.gap = Some((prev, next));
            let (prev, next) = (self.real(src, prev), self.real(src, next));
            let low = prev.min(next);
            if prev != next && low > 0 { low + shiftwidth } else { low }
        } else {
            src.indent(lnum).unwrap_or(0)
        };
        self.indents.insert(lnum, indent);
        indent
    }

    /// Whether `lnum` was blank (known once its indent was asked for).
    pub fn is_blank(&self, lnum: usize) -> bool {
        self.blanks.contains(&lnum)
    }

    /// The drawn indent of `lnum` when it was asked for.
    pub fn known(&self, lnum: usize) -> Option<usize> {
        self.indents.get(&lnum).copied()
    }

    /// A non-blank line's own indentation (line 0, none: 0).
    fn real(&mut self, src: &impl Source, lnum: usize) -> usize {
        if lnum == 0 {
            return 0;
        }
        *self.indents.entry(lnum).or_insert_with(|| src.indent(lnum).unwrap_or(0))
    }
}

/// Lines drawn from the top of the view down: a line gets at most one level
/// more than the run of lines before it, so a continuation aligned far to
/// the right doesn't get a guide for every level it skipped.
#[derive(Default)]
pub struct Clamp {
    parent: Option<usize>,
    current: Option<usize>,
}

impl Clamp {
    pub fn apply(&mut self, indent: usize, shiftwidth: usize) -> usize {
        if self.current != Some(indent) {
            self.parent = Some(self.current.unwrap_or(indent));
            self.current = Some(indent);
        }
        indent.min(self.parent.unwrap_or(indent) + shiftwidth)
    }
}

/// The window columns of the guides for `indent` cells: one per full level,
/// skipping the first `offset` cells' levels and what is scrolled off to the
/// left (`leftcol`).
pub fn guide_cols(indent: usize, shiftwidth: usize, leftcol: usize, offset: usize) -> impl Iterator<Item = u32> {
    let sw = shiftwidth.max(1);
    let first = offset / sw;
    (first + 1..=indent / sw).filter_map(move |level| ((level - 1) * sw).checked_sub(leftcol).map(|c| c as u32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guides::source::Lines;

    #[test]
    fn a_column_per_level() {
        assert_eq!(guide_cols(8, 4, 0, 0).collect::<Vec<_>>(), vec![0, 4]);
        assert_eq!(guide_cols(7, 4, 0, 0).collect::<Vec<_>>(), vec![0]);
        assert_eq!(guide_cols(0, 4, 0, 0).count(), 0);
    }

    #[test]
    fn scrolled_and_offset_columns() {
        // Scrolled 4 cells: the first guide is off screen.
        assert_eq!(guide_cols(12, 4, 4, 0).collect::<Vec<_>>(), vec![0, 4]);
        // Inside a scope at 4: guides from the second level.
        assert_eq!(guide_cols(12, 4, 0, 4).collect::<Vec<_>>(), vec![4, 8]);
    }

    #[test]
    fn blank_lines_inside_a_block() {
        let src = Lines(vec!["fn x() {", "    a", "", "    b", "}"], 4);
        let mut levels = Levels::default();
        assert_eq!(levels.indent(&src, 3, 4), 4);
        assert!(levels.is_blank(3));
        // Between a deeper line and its block's end: one level in.
        let src = Lines(vec!["if x", "        a", "", "    b"], 4);
        let mut levels = Levels::default();
        assert_eq!(levels.indent(&src, 3, 4), 8);
        // At the top level: none.
        let src = Lines(vec!["a", "", "b"], 4);
        assert_eq!(Levels::default().indent(&src, 2, 4), 0);
    }

    #[test]
    fn blank_runs_share_their_neighbours() {
        let src = Lines(vec!["if a", "    b", "", "", "    c", "d", "", "", "e"], 4);
        let mut levels = Levels::default();
        // Inside the block, then (another run) at the top level.
        assert_eq!([3, 4, 7, 8].map(|l| levels.indent(&src, l, 4)), [4, 4, 0, 0]);
        // Asked in another order: the same.
        let mut levels = Levels::default();
        assert_eq!([8, 3, 7, 4].map(|l| levels.indent(&src, l, 4)), [0, 4, 0, 4]);
    }

    #[test]
    fn clamp_keeps_one_level_more_than_the_run_before() {
        let mut c = Clamp::default();
        assert_eq!(c.apply(4, 4), 4);
        // An alignment at 16 after a run at 4: drawn at 8.
        assert_eq!(c.apply(16, 4), 8);
        assert_eq!(c.apply(16, 4), 8);
        assert_eq!(c.apply(4, 4), 4);
    }
}
