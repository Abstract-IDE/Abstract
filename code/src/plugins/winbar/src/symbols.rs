//! The symbols of a text, as a tree, and which of them the cursor is in. No
//! Neovim here.

use crate::kinds::Kind;

/// Row and column, 0-based. The column is in the unit the source counts in,
/// which only matters where two symbols share a line.
pub type Pos = (usize, usize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: Kind,
    /// All of it; the end isn't part of it.
    pub start: Pos,
    pub end: Pos,
    /// Where its name is.
    pub at: Pos,
    pub children: Vec<Symbol>,
}

impl Symbol {
    fn contains(&self, pos: Pos) -> bool {
        // At the end too: that is where the cursor is after typing it.
        self.start <= pos && pos <= self.end
    }
}

/// Which symbol of each level `pos` is in, from the outermost: indices, each
/// into the children of the one before.
pub fn path(symbols: &[Symbol], pos: Pos) -> Vec<usize> {
    let mut out = Vec::new();
    let mut level = symbols;
    // The last that has it: of two that touch, the one that begins here.
    while let Some(i) = level.iter().rposition(|s| s.contains(pos)) {
        out.push(i);
        level = &level[i].children;
    }
    out
}

/// The symbols of `path`, from the outermost.
pub fn along<'a>(symbols: &'a [Symbol], path: &[usize]) -> Vec<&'a Symbol> {
    let mut level = symbols;
    path.iter()
        .map_while(|&i| {
            let symbol = level.get(i)?;
            level = &symbol.children;
            Some(symbol)
        })
        .collect()
}

/// The symbols beside the last one of `path`, itself included.
pub fn siblings<'a>(symbols: &'a [Symbol], path: &[usize]) -> &'a [Symbol] {
    match path.split_last() {
        Some((_, [])) | None => symbols,
        Some((_, parents)) => along(symbols, parents).last().map_or(&[], |s| &s.children),
    }
}

/// A tree of a flat list, each in the smallest that has all of it.
pub fn nest(mut flat: Vec<Symbol>) -> Vec<Symbol> {
    // The outer before those in it.
    flat.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut open: Vec<Symbol> = Vec::new();
    let mut out = Vec::new();
    fn close(open: &mut Vec<Symbol>, out: &mut Vec<Symbol>) {
        if let Some(done) = open.pop() {
            open.last_mut().map_or(out, |parent| &mut parent.children).push(done);
        }
    }
    for symbol in flat {
        while open.last().is_some_and(|o| symbol.end > o.end || symbol.start >= o.end) {
            close(&mut open, &mut out);
        }
        open.push(symbol);
    }
    while !open.is_empty() {
        close(&mut open, &mut out);
    }
    out
}

/// The headings of a Markdown text, each with what is below it.
pub fn headings<S: AsRef<str>>(lines: &[S]) -> Vec<Symbol> {
    let mut fence: Option<(char, usize)> = None;
    let mut flat: Vec<(usize, Symbol)> = Vec::new();
    for (row, line) in lines.iter().enumerate() {
        let line = line.as_ref();
        let text = line.trim_start_matches(' ');
        if line.len() - text.len() > 3 {
            continue;
        }
        let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = mark.map_or(0, |m| text.chars().take_while(|&c| c == m).count());
        match (fence, mark) {
            (Some((open, len)), Some(m)) if m == open && run >= len && text[run..].trim().is_empty() => fence = None,
            (None, Some(m)) if run >= 3 => fence = Some((m, run)),
            _ => {},
        }
        let level = text.bytes().take_while(|&b| b == b'#').count();
        let name = &text[level..];
        if fence.is_some() || !(1..=6).contains(&level) || !(name.is_empty() || name.starts_with([' ', '\t'])) {
            continue;
        }
        // Everything above of its level, or deeper, ends here.
        for (l, above) in flat.iter_mut().filter(|(l, s)| *l >= level && s.end.0 == usize::MAX) {
            debug_assert!(*l >= level);
            above.end = (row, 0);
        }
        let name = name.trim().trim_end_matches('#').trim_end().to_string();
        let at = (row, 0);
        let end = (usize::MAX, 0);
        flat.push((level, Symbol { name, kind: Kind::Heading, start: at, end, at, children: Vec::new() }));
    }
    nest(flat.into_iter().map(|(_, s)| s).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kinds::FUNCTION;

    fn symbol(name: &str, start: Pos, end: Pos) -> Symbol {
        Symbol { name: name.into(), kind: FUNCTION, start, end, at: start, children: Vec::new() }
    }

    fn names(symbols: &[Symbol], pos: Pos) -> Vec<&str> {
        along(symbols, &path(symbols, pos)).iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn a_flat_list_becomes_a_tree() {
        let tree = nest(vec![
            symbol("b", (6, 0), (8, 1)),
            symbol("inner", (2, 4), (3, 5)),
            symbol("a", (0, 0), (5, 1)),
            symbol("deep", (2, 10), (2, 20)),
            symbol("next", (4, 4), (4, 9)),
        ]);
        assert_eq!(names(&tree, (2, 12)), ["a", "inner", "deep"]);
        assert_eq!(names(&tree, (4, 5)), ["a", "next"]);
        assert_eq!(names(&tree, (7, 0)), ["b"]);
        assert_eq!(names(&tree, (5, 4)), [""; 0]);
        let beside: Vec<_> = siblings(&tree, &path(&tree, (4, 5))).iter().map(|s| s.name.as_str()).collect();
        assert_eq!(beside, ["inner", "next"]);
        assert_eq!(siblings(&tree, &path(&tree, (7, 0))).len(), 2);
    }

    #[test]
    fn of_two_that_touch_it_is_in_the_second() {
        let symbols = [symbol("a", (0, 0), (1, 0)), symbol("b", (1, 0), (2, 0))];
        assert_eq!(names(&symbols, (1, 0)), ["b"]);
        assert_eq!(names(&symbols, (2, 0)), ["b"]);
    }

    #[test]
    fn headings_have_what_is_below_them() {
        let text = [
            "# Top",
            "",
            "## One ##",
            "```sh",
            "# no",
            "```",
            "text",
            "### Deep",
            "## Two",
            "#no",
            "    # code",
            "# End",
        ];
        let tree = headings(&text);
        assert_eq!(names(&tree, (4, 0)), ["Top", "One"]);
        assert_eq!(names(&tree, (7, 3)), ["Top", "One", "Deep"]);
        assert_eq!(names(&tree, (10, 0)), ["Top", "Two"]);
        assert_eq!(names(&tree, (50, 0)), ["End"]);
        assert_eq!(tree.len(), 2);
    }
}
