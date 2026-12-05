//! The scope the cursor is in, by indentation, and how any scope (by
//! indentation or treesitter) grows to a useful size.

use super::source::Source;

/// Lines `from..=to` (1-based), whose guide is drawn at `indent` cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub from: usize,
    pub to: usize,
    pub indent: usize,
}

impl Scope {
    pub fn size(&self) -> usize {
        self.to + 1 - self.from
    }
}

/// A scope that knows the scope around it.
pub trait Nested: Sized {
    fn scope(&self) -> Scope;
    /// The scope around this one.
    fn parent(&self) -> Option<Self>;
    /// This scope with its edges (the lines that open and close it).
    fn with_edge(&self) -> Self;
}

/// Grow `found` to the smallest scope of at least two lines (edges
/// included), then take its edges in.
pub fn settle<N: Nested>(found: N) -> Scope {
    const MIN_SIZE: usize = 2;
    let mut scope = found;
    loop {
        if scope.with_edge().scope().size() >= MIN_SIZE {
            break;
        }
        match scope.parent() {
            Some(p) => scope = p,
            None => break,
        }
    }
    scope.with_edge().scope()
}

/// A scope by indentation: the lines around one that are indented at least
/// as far.
pub struct IndentScope<'s, S: Source> {
    src: &'s S,
    scope: Scope,
}

impl<'s, S: Source> IndentScope<'s, S> {
    /// The scope around the cursor (`lnum` 1-based, `col` 0-based byte). The
    /// cursor in the indentation narrows it to the scope of its column; a
    /// blank line belongs to the deeper of its neighbours; a line opening or
    /// closing a block belongs to that block.
    pub fn find(src: &'s S, lnum: usize, col: usize) -> Option<Self> {
        let indent_of = |l: usize| if l == 0 { None } else { src.indent(l) };
        let around = |l: usize| {
            let prev = src.prev_nonblank(l.saturating_sub(1));
            let next = if l >= src.line_count() { 0 } else { src.next_nonblank(l + 1) };
            (indent_of(prev).map_or(-1, |i| i as i64), prev, indent_of(next).map_or(-1, |i| i as i64), next)
        };

        let mut line = lnum;
        let mut indent = indent_of(line)? as i64;
        let (mut prev_i, mut prev_l, mut next_i, mut next_l) = around(line);
        if src.blank(line) {
            line = if prev_i > next_i { prev_l } else { next_l };
            if line == 0 {
                return None;
            }
            indent = indent_of(line)? as i64;
            (prev_i, prev_l, next_i, next_l) = around(line);
        }

        if prev_i <= indent && next_i > indent {
            // Opening a block: the block.
            (line, indent) = (next_l, next_i);
        } else if next_i <= indent && prev_i > indent {
            // Closing a block: the block.
            (line, indent) = (prev_l, prev_i);
        } else if next_i > indent && prev_i > indent {
            // Between two blocks: the one below.
            (line, indent) = (next_l, next_i);
        }
        let indent = (indent.max(0) as usize).min(src.virtcol(lnum, col) + 1);

        let scope = Scope { from: expand(src, line, indent, true), to: expand(src, line, indent, false), indent };
        Some(Self { src, scope })
    }
}

/// From `line`, take in the lines above (`up`) or below indented at least
/// `indent`, blank lines skipped; stop at a line with no indentation.
fn expand(src: &impl Source, mut line: usize, indent: usize, up: bool) -> usize {
    loop {
        let l = if up {
            src.prev_nonblank(line.saturating_sub(1))
        } else if line >= src.line_count() {
            0
        } else {
            src.next_nonblank(line + 1)
        };
        if l == 0 {
            return line;
        }
        let i = src.indent(l).unwrap_or(0);
        if i == 0 || i < indent {
            return line;
        }
        line = l;
    }
}

impl<S: Source> Nested for IndentScope<'_, S> {
    fn scope(&self) -> Scope {
        self.scope
    }

    fn parent(&self) -> Option<Self> {
        let s = self.scope;
        (1..s.indent).rev().find_map(|i| {
            let (from, to) = (expand(self.src, s.from, i, true), expand(self.src, s.to, i, false));
            (from != s.from || to != s.to).then_some(Self { src: self.src, scope: Scope { from, to, indent: i } })
        })
    }

    /// The lines just above and below with less indentation: the block's
    /// header and end.
    fn with_edge(&self) -> Self {
        let s = self.scope;
        if s.indent == 0 {
            return Self { src: self.src, scope: s };
        }
        let before_l = self.src.prev_nonblank(s.from.saturating_sub(1));
        let after_l = if s.to >= self.src.line_count() { 0 } else { self.src.next_nonblank(s.to + 1) };
        let before_i = (before_l > 0).then(|| self.src.indent(before_l)).flatten();
        let after_i = (after_l > 0).then(|| self.src.indent(after_l)).flatten();
        let indent = before_i.unwrap_or(s.indent).max(after_i.unwrap_or(s.indent)).min(s.indent);
        let from = if before_i == Some(indent) { before_l } else { s.from };
        let to = if after_i == Some(indent) { after_l } else { s.to };
        Self { src: self.src, scope: Scope { from, to, indent } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guides::source::Lines;

    fn code() -> Lines {
        Lines(
            vec![
                "fn main() {",     // 1
                "    let a = 1;",  // 2
                "    if a {",      // 3
                "        run();",  // 4
                "",                // 5
                "        stop();", // 6
                "    }",           // 7
                "}",               // 8
            ],
            4,
        )
    }

    fn scope_at(src: &Lines, lnum: usize, col: usize) -> Scope {
        settle(IndentScope::find(src, lnum, col).unwrap())
    }

    #[test]
    fn inside_a_block_with_its_edges() {
        let src = code();
        // In the `if` body: lines 3..=7, the guide at the `if`'s indent.
        assert_eq!(scope_at(&src, 4, 8), Scope { from: 3, to: 7, indent: 4 });
        // A blank line, the cursor in its first column: the outer block.
        assert_eq!(scope_at(&src, 5, 0), Scope { from: 1, to: 8, indent: 0 });
    }

    #[test]
    fn a_header_belongs_to_its_block() {
        let src = code();
        assert_eq!(scope_at(&src, 3, 4), Scope { from: 3, to: 7, indent: 4 });
    }

    #[test]
    fn the_function_body() {
        let src = code();
        assert_eq!(scope_at(&src, 2, 4), Scope { from: 1, to: 8, indent: 0 });
    }

    #[test]
    fn the_cursor_in_the_indentation_narrows_to_its_column() {
        let src = code();
        // Cursor at column 2 of line 4: the outer block (indent <= 3).
        assert_eq!(scope_at(&src, 4, 2), Scope { from: 1, to: 8, indent: 0 });
    }
}
