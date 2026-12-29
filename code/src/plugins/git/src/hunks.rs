//! What to do with hunks: their signs, finding one, and taking some of them
//! (or parts) over to the other text. Rows are 0-based.

use std::ops::Range;

use wl_nvim::Hunk;

use crate::text::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sign {
    Add,
    Change,
    /// Lines are gone below this one.
    Delete,
    /// Lines are gone above the first one.
    TopDelete,
    /// Changed, and lines are gone below.
    ChangeDelete,
    Untracked,
}

/// How many lines were added, changed and removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
}

pub fn count(hunks: &[Hunk]) -> Counts {
    hunks.iter().fold(Counts::default(), |c, h| {
        let changed = h.old.len().min(h.new.len());
        Counts {
            added: c.added + h.new.len() - changed,
            changed: c.changed + changed,
            removed: c.removed + h.old.len() - changed,
        }
    })
}

/// The rows a hunk is at; one that only takes out lines, at the row above.
pub fn rows(h: &Hunk) -> Range<usize> {
    if h.new.is_empty() {
        let row = h.new.start.saturating_sub(1);
        row..row + 1
    } else {
        h.new.clone()
    }
}

/// The signs of a hunk.
pub fn signs(h: &Hunk) -> Vec<(Range<usize>, Sign)> {
    let (old, new) = (h.old.len(), h.new.len());
    let mut out = match (old, new) {
        (_, 0) if h.new.start == 0 => vec![(rows(h), Sign::TopDelete)],
        (_, 0) => vec![(rows(h), Sign::Delete)],
        (0, _) => vec![(h.new.clone(), Sign::Add)],
        _ if old > new => {
            vec![(h.new.start..h.new.end - 1, Sign::Change), (h.new.end - 1..h.new.end, Sign::ChangeDelete)]
        },
        _ => vec![(h.new.start..h.new.start + old, Sign::Change), (h.new.start + old..h.new.end, Sign::Add)],
    };
    out.retain(|(rows, _)| !rows.is_empty());
    out
}

/// The hunk at `row`.
pub fn at(hunks: &[Hunk], row: usize) -> Option<usize> {
    hunks.iter().position(|h| rows(h).contains(&row))
}

/// The row of the `count`th hunk after (or before) `row`; on from the other
/// end if `wrap`, else the last there is.
pub fn step(hunks: &[Hunk], row: usize, forward: bool, count: usize, wrap: bool) -> Option<usize> {
    let starts: Vec<usize> = hunks.iter().map(|h| rows(h).start).collect();
    let n = starts.len();
    if n == 0 {
        return None;
    }
    let count = count.max(1);
    if forward {
        let next = starts.partition_point(|s| *s <= row);
        if next == n && !wrap {
            return None;
        }
        let i = next + count - 1;
        Some(starts[if wrap { i % n } else { i.min(n - 1) }])
    } else {
        // Inside one, its start is the first before.
        let before = starts.partition_point(|s| *s < row);
        if before == 0 && !wrap {
            return None;
        }
        let i = before as isize - count as isize;
        Some(starts[if wrap { i.rem_euclid(n as isize) } else { i.max(0) } as usize])
    }
}

/// The lines of `h` with those of its rows that `take` wants as in `new`, the
/// others as in `old`.
///
/// Changed lines go in pairs, first with first; lines there are more of in
/// `new` stand alone, those there are more of in `old` go with the last.
pub fn mix<'a>(old: &'a Text, new: &'a Text, h: &Hunk, take: impl Fn(usize) -> bool) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    for k in 0..h.old.len().max(h.new.len()) {
        let row = (h.new.start + k).min(rows(h).end - 1);
        let taken = take(row);
        if taken && k < h.new.len() {
            out.push(new.line(h.new.start + k));
        } else if !taken && k < h.old.len() {
            out.push(old.line(h.old.start + k));
        }
    }
    out
}

/// `old` with the rows of `new` that `take` wants.
pub fn apply(old: &Text, new: &Text, hunks: &[Hunk], take: impl Fn(usize) -> bool) -> Text {
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut done = 0;
    let mut eol = old.eol();
    for h in hunks {
        lines.extend(old.lines(done..h.old.start));
        lines.extend(mix(old, new, h, &take));
        done = h.old.end;
        if h.old.end == old.len() && h.new.end == new.len() && take(rows(h).end - 1) {
            eol = new.eol();
        }
    }
    lines.extend(old.lines(done..old.len()));
    Text::from_lines(lines, eol)
}

/// Where `row` of the old text is in the new one; `None` when a hunk is there.
pub fn forth(hunks: &[Hunk], row: usize) -> Option<usize> {
    map(hunks.iter().map(|h| (&h.old, &h.new)), row)
}

/// Where `row` of the new text is in the old one.
pub fn back(hunks: &[Hunk], row: usize) -> Option<usize> {
    map(hunks.iter().map(|h| (&h.new, &h.old)), row)
}

fn map<'a>(hunks: impl Iterator<Item = (&'a Range<usize>, &'a Range<usize>)>, row: usize) -> Option<usize> {
    let mut at = row;
    for (from, to) in hunks {
        if from.contains(&row) {
            return None;
        }
        if from.start > row {
            break;
        }
        at = row - from.end + to.end;
    }
    Some(at)
}

/// The part of two lines that differs, in bytes: `None` when nothing is in
/// common, or nothing differs.
pub fn differing(a: &str, b: &str) -> Option<(Range<usize>, Range<usize>)> {
    let same = |(x, y): &(char, char)| x == y;
    let head: usize = a.chars().zip(b.chars()).take_while(same).map(|(c, _)| c.len_utf8()).sum();
    let tail: usize = a[head..]
        .chars()
        .rev()
        .zip(b[head..].chars().rev())
        .take_while(same)
        .map(|(c, _)| c.len_utf8())
        .sum();
    // The indentation alone is nothing in common.
    let common = |s: &str| s[..head].trim().len() + s[s.len() - tail..].trim().len();
    (a != b && common(a) > 0).then(|| (head..a.len() - tail, head..b.len() - tail))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(old: Range<usize>, new: Range<usize>) -> Hunk {
        Hunk { old, new }
    }

    fn text(s: &str) -> Text {
        Text::new(s.as_bytes().to_vec())
    }

    fn show(t: &Text) -> &str {
        std::str::from_utf8(t.bytes()).unwrap()
    }

    #[test]
    fn signs_of_each_kind() {
        use Sign::*;
        assert_eq!(signs(&h(2..2, 2..4)), [(2..4, Add)]);
        assert_eq!(signs(&h(2..4, 2..2)), [(1..2, Delete)]);
        assert_eq!(signs(&h(0..1, 0..0)), [(0..1, TopDelete)]);
        assert_eq!(signs(&h(2..4, 2..4)), [(2..4, Change)]);
        assert_eq!(signs(&h(2..3, 2..5)), [(2..3, Change), (3..5, Add)]);
        assert_eq!(signs(&h(2..5, 2..4)), [(2..3, Change), (3..4, ChangeDelete)]);
        assert_eq!(signs(&h(2..5, 2..3)), [(2..3, ChangeDelete)]);
        assert_eq!(
            count(&[h(2..3, 2..5), h(8..9, 10..10), h(20..23, 21..22)]),
            Counts { added: 2, changed: 2, removed: 3 }
        );
    }

    #[test]
    fn the_next_and_the_one_before() {
        let hunks = [h(2..3, 2..4), h(10..11, 11..11), h(20..20, 20..21)];
        assert_eq!(at(&hunks, 3), Some(0));
        assert_eq!(at(&hunks, 10), Some(1));
        assert_eq!(at(&hunks, 11), None);
        assert_eq!(step(&hunks, 0, true, 1, true), Some(2));
        assert_eq!(step(&hunks, 2, true, 1, true), Some(10));
        assert_eq!(step(&hunks, 2, true, 2, true), Some(20));
        assert_eq!(step(&hunks, 20, true, 1, true), Some(2));
        assert_eq!(step(&hunks, 20, true, 1, false), None);
        assert_eq!(step(&hunks, 0, true, 9, false), Some(20));
        assert_eq!(step(&hunks, 3, false, 1, true), Some(2));
        assert_eq!(step(&hunks, 2, false, 1, true), Some(20));
        assert_eq!(step(&hunks, 2, false, 1, false), None);
        assert_eq!(step(&hunks, 30, false, 9, false), Some(2));
        assert_eq!(step(&[], 2, true, 1, true), None);
    }

    #[test]
    fn whole_hunks_are_applied() {
        let (old, new) = (text("a\nb\nc\nd\n"), text("n\na\nB\nd\n"));
        let hunks = [h(0..0, 0..1), h(1..3, 2..3)];
        assert_eq!(show(&apply(&old, &new, &hunks, |_| true)), show(&new));
        assert_eq!(show(&apply(&old, &new, &hunks, |_| false)), show(&old));
        assert_eq!(show(&apply(&old, &new, &hunks, |r| r == 0)), "n\na\nb\nc\nd\n");
        assert_eq!(show(&apply(&old, &new, &hunks, |r| r == 2)), "a\nB\nd\n");
        // Taken out, by the row above.
        let (old, new) = (text("a\nb\nc\n"), text("a\nc\n"));
        assert_eq!(show(&apply(&old, &new, &[h(1..2, 1..1)], |r| r == 0)), "a\nc\n");
        assert_eq!(show(&apply(&old, &new, &[h(1..2, 1..1)], |r| r == 1)), "a\nb\nc\n");
        assert_eq!(show(&apply(&text("a\n"), &text(""), &[h(0..1, 0..0)], |_| true)), "");
        assert_eq!(show(&apply(&text(""), &text("a"), &[h(0..0, 0..1)], |_| true)), "a");
    }

    #[test]
    fn parts_of_a_hunk_are_applied() {
        let (old, new) = (text("a\nb\n"), text("A\nB\nC\nD\n"));
        let hunks = [h(0..2, 0..4)];
        assert_eq!(show(&apply(&old, &new, &hunks, |r| r == 1)), "a\nB\n");
        assert_eq!(show(&apply(&old, &new, &hunks, |r| r == 2)), "a\nb\nC\n");
        // What is gone goes with the last line.
        let (old, new) = (text("a\nb\nc\nd\n"), text("A\nB\n"));
        let hunks = [h(0..4, 0..2)];
        assert_eq!(show(&apply(&old, &new, &hunks, |r| r == 0)), "A\nb\nc\nd\n");
        assert_eq!(show(&apply(&old, &new, &hunks, |r| r == 1)), "a\nB\n");
        // The other way round: what is left of the new text.
        let left = mix(&old, &new, &hunks[0], |r| r != 1);
        assert_eq!(left, [&b"A"[..], b"b", b"c", b"d"]);
    }

    #[test]
    fn the_last_newline_goes_with_the_last_line() {
        let (old, new) = (text("a\nb\nc"), text("A\nb\nc\n"));
        let hunks = [h(0..1, 0..1), h(2..3, 2..3)];
        assert_eq!(show(&apply(&old, &new, &hunks, |r| r == 0)), "A\nb\nc");
        assert_eq!(show(&apply(&old, &new, &hunks, |r| r == 2)), "a\nb\nc\n");
    }

    #[test]
    fn rows_from_one_text_to_the_other() {
        let hunks = [h(1..1, 1..3), h(4..6, 6..7), h(8..9, 9..9)];
        let there: Vec<_> = (0..10).map(|r| forth(&hunks, r)).collect();
        assert_eq!(there, [Some(0), Some(3), Some(4), Some(5), None, None, Some(7), Some(8), None, Some(9)]);
        for (old, new) in there.iter().enumerate().filter_map(|(o, n)| Some((o, (*n)?))) {
            assert_eq!(back(&hunks, new), Some(old));
        }
        assert_eq!(back(&hunks, 1), None);
    }

    #[test]
    fn what_differs_within_a_line() {
        assert_eq!(differing("let a = 1;", "let bc = 1;"), Some((4..5, 4..6)));
        assert_eq!(differing("  abc", "  xyz"), None);
        assert_eq!(differing("same", "same"), None);
        assert_eq!(differing("aa", "aaa"), Some((2..2, 2..3)));
        assert_eq!(differing("xéy", "xèy"), Some((1..3, 1..3)));
    }
}
