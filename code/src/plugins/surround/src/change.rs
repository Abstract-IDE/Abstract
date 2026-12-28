//! The edits that add, change and delete a pair. Pure: from the text, the
//! edits to make to it.

use std::ops::Range;

use crate::text::{Edit, Indent, Text};

/// What goes before and after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delims {
    pub left: String,
    pub right: String,
}

impl Delims {
    pub fn new(left: impl Into<String>, right: impl Into<String>) -> Self {
        Self { left: left.into(), right: right.into() }
    }

    pub fn repeat(&self, n: usize) -> Self {
        Self::new(self.left.repeat(n), self.right.repeat(n))
    }
}

/// `d` around `range`.
pub fn wrap(range: Range<usize>, d: &Delims) -> Vec<Edit> {
    if range.is_empty() {
        return vec![Edit::insert(range.start, format!("{}{}", d.left, d.right))];
    }
    vec![Edit::insert(range.start, &*d.left), Edit::insert(range.end, &*d.right)]
}

/// `d` in place of the text between `outer` and `inner`, `inner` indented on
/// lines of its own between the two.
pub fn block(text: &Text, outer: Range<usize>, inner: Range<usize>, d: &Delims, indent: Indent) -> Vec<Edit> {
    let base = indent.width(text.indent_of(&text.line_of(outer.start)));
    let (left, right) = (d.left.trim_end(), d.right.trim_start());
    let open = format!("{left}\n{}", indent.blanks(base + indent.shift));
    let close = format!("\n{}{right}", indent.blanks(base));
    if inner.is_empty() {
        return vec![Edit::new(outer, open + &close)];
    }
    let mut edits = vec![Edit::new(outer.start..inner.start, open)];
    for line in text.lines_in(inner.clone()) {
        let blanks = text.indent_of(&line);
        // Blank lines stay as they are.
        if blanks.len() < line.len() {
            let width = indent.width(blanks) + indent.shift;
            edits.push(Edit::new(line.start..line.start + blanks.len(), indent.blanks(width)));
        }
    }
    edits.push(Edit::new(inner.end..outer.end, close));
    edits
}

/// `d` in place of the pair `open` and `close`. Where one is at the edge of
/// its line, `d`'s inner space there is left out.
pub fn replace(text: &Text, open: Range<usize>, close: Range<usize>, d: &Delims) -> Vec<Edit> {
    let mut left = Edit::new(open.clone(), &*d.left);
    let mut right = Edit::new(close.clone(), &*d.right);
    if !text.s[open.end..close.start].contains('\n') {
        return vec![left, right];
    }
    if text.ends_line(open.end) {
        left = Edit::new(open.start..text.line_end(open.end), d.left.trim_end());
    }
    if text.starts_line(close.start) {
        right.text = d.right.trim_start().into();
    }
    vec![left, right]
}

/// Whether the pair is on lines of its own, what is between it on others.
pub fn is_block(text: &Text, open: &Range<usize>, close: &Range<usize>) -> bool {
    text.s[open.end..close.start].contains('\n') && text.ends_line(open.end) && text.starts_line(close.start)
}

/// The pair `open` and `close` gone. A line it leaves blank goes with it;
/// when both do, what was between them goes back a level.
pub fn delete(text: &Text, open: Range<usize>, close: Range<usize>, indent: Indent) -> Vec<Edit> {
    if !text.s[open.end..close.start].contains('\n') {
        return vec![Edit::new(open, ""), Edit::new(close, "")];
    }
    let (first, last) = (text.line_of(open.start), text.line_of(close.end));
    let opens = text.ends_line(open.end);
    let first_goes = opens && text.starts_line(open.start);
    let last_goes = text.starts_line(close.start) && text.ends_line(close.end);

    let mut edits = Vec::new();
    edits.push(if first_goes {
        // With its newline: there is another line below.
        Edit::new(first.start..text.line_end(open.end) + 1, "")
    } else if opens {
        let kept = text.s[..open.start].trim_end_matches([' ', '\t']).len();
        Edit::new(kept..text.line_end(open.end), "")
    } else {
        Edit::new(open.clone(), "")
    });

    // The lines between, the closing one's left out.
    let between = text.lines_in(open.end..text.line_start(close.start) - 1);
    if first_goes && last_goes {
        let base = indent.width(text.indent_of(&first));
        let filled = between.iter().filter(|l| !text.ends_line(l.start));
        let widths = filled.map(|l| (l, indent.width(text.indent_of(l))));
        let back = widths.clone().map(|(_, w)| w).min().unwrap_or(0).saturating_sub(base);
        for (line, width) in widths.filter(|_| back > 0) {
            let blanks = line.start..line.start + text.indent_of(line).len();
            edits.push(Edit::new(blanks, indent.blanks(width - back)));
        }
    }

    edits.push(if last_goes {
        // With the newline before it, unless that one is gone already.
        let gone = edits[0].range.end;
        let line = text.line_start(close.start);
        if line - 1 < gone && first_goes {
            // Nothing between them: the opening line's newline went.
            let end = (last.end + 1).min(text.s.len());
            Edit::new(line..end, "")
        } else {
            Edit::new(line - 1..last.end, "")
        }
    } else {
        Edit::new(close, "")
    });
    edits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::tests::{apply, text};

    const FOUR: Indent = Indent { shift: 4, tabstop: 4, spaces: true };

    fn at(t: &Text, s: &str) -> Range<usize> {
        let i = t.s.find(s).unwrap();
        i..i + s.len()
    }

    #[test]
    fn around() {
        let t = text("|a b c");
        let d = Delims::new("( ", " )");
        assert_eq!(apply(&t, &wrap(2..3, &d)), "a ( b ) c");
        assert_eq!(apply(&t, &wrap(2..3, &d.repeat(2))), "a ( ( b ) ) c");
        assert_eq!(apply(&t, &wrap(5..5, &d)), "a b c(  )");
    }

    #[test]
    fn on_lines_of_its_own() {
        let t = text("|  x = a;\n");
        let d = Delims::new("{ ", " }");
        let a = at(&t, "a");
        assert_eq!(apply(&t, &block(&t, a.clone(), a, &d, FOUR)), "  x = {\n      a\n  };\n");
        let t = text("|a\n\n  b\nc");
        assert_eq!(apply(&t, &block(&t, 0..6, 0..6, &d, FOUR)), "{\n    a\n\n      b\n}\nc");
        assert_eq!(apply(&t, &block(&t, 2..2, 2..2, &d, FOUR)), "a\n{\n    \n}\n  b\nc");
    }

    #[test]
    fn in_place_of_another() {
        let t = text("|f(a)");
        assert_eq!(apply(&t, &replace(&t, 1..2, 3..4, &Delims::new("{ ", " }"))), "f{ a }");
        let t = text("|f( \n  a\n  )");
        let close = at(&t, ")");
        assert_eq!(apply(&t, &replace(&t, 1..2, close, &Delims::new("{ ", " }"))), "f{\n  a\n  }");
    }

    fn deleted(s: &str, open: &str, close: &str) -> String {
        let t = text(s);
        let (open, close) = (at(&t, open), at(&t, close));
        apply(&t, &delete(&t, open, close, FOUR))
    }

    #[test]
    fn gone() {
        assert_eq!(deleted("|f(a)", "(", ")"), "fa");
        // A block undoes `block`.
        assert_eq!(deleted("|  {\n      a\n\n        b\n  }\nc", "{", "}"), "  a\n\n    b\nc");
        assert_eq!(deleted("|{\n    a\n}", "{", "}"), "a");
        // Something else on its lines: those stay.
        assert_eq!(deleted("|x = f(\n    a\n);", "f(", ")"), "x =\n    a\n;");
        assert_eq!(deleted("|x = f(\n    a\n)\ny", "f(", ")"), "x =\n    a\ny");
        assert_eq!(deleted("|f(a,\n  b)", "f(", ")"), "a,\n  b");
        // Nothing between.
        assert_eq!(deleted("|a\n{\n}\nb", "{", "}"), "a\nb");
        assert_eq!(deleted("|a\n{\n\n}\nb", "{", "}"), "a\n\nb");
        assert_eq!(deleted("|(\n)", "(", ")"), "");
    }
}
