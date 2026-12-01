//! Which glyph goes where on one line. Pure: no Neovim here.

use crate::config::Glyphs;

/// No-break space.
const NBSP: char = '\u{a0}';

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | NBSP)
}

/// The byte columns of a line to decorate: `start..=end` (0-based). An `end`
/// at or past the line's length takes in the line end too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    /// The whole line, its end included.
    pub const WHOLE: Span = Span { start: 0, end: usize::MAX };
}

/// The glyphs to overlay on `line` within `span`, as `(byte column, glyph)`.
/// `fileformat` picks the line-end glyph (`unix`, `dos` or `mac`).
pub fn marks<'g>(line: &str, span: Span, fileformat: &str, glyphs: &'g Glyphs) -> Vec<(usize, &'g str)> {
    // Spaces before `lead_end` lead the line, from `trail_start` on they trail it.
    let lead_end = line.find(|c| !is_blank(c)).unwrap_or(line.len());
    let trail_start =
        line.rfind(|c| !is_blank(c)).map_or(0, |i| i + line[i..].chars().next().map_or(1, char::len_utf8));

    let mut out = Vec::new();
    for (col, c) in line.char_indices() {
        if col < span.start {
            continue;
        }
        if col > span.end {
            break;
        }
        let glyph = match c {
            '\t' => &glyphs.tab,
            NBSP => &glyphs.nbsp,
            ' ' if col < lead_end => &glyphs.lead,
            ' ' if col >= trail_start => &glyphs.trail,
            ' ' => &glyphs.space,
            _ => continue,
        };
        out.push((col, glyph.as_str()));
    }
    if span.end >= line.len() {
        let eol = match fileformat {
            "dos" => &glyphs.eol_dos,
            "mac" => &glyphs.eol_mac,
            _ => &glyphs.eol_unix,
        };
        out.push((line.len(), eol.as_str()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyphs() -> Glyphs {
        Glyphs {
            space: "s".into(),
            tab: "t".into(),
            nbsp: "n".into(),
            lead: "l".into(),
            trail: "r".into(),
            eol_unix: "U".into(),
            eol_dos: "D".into(),
            eol_mac: "M".into(),
        }
    }

    fn render(line: &str, span: Span, ff: &str) -> Vec<(usize, String)> {
        let g = glyphs();
        marks(line, span, ff, &g).into_iter().map(|(c, s)| (c, s.to_string())).collect()
    }

    fn at(v: &[(usize, &str)]) -> Vec<(usize, String)> {
        v.iter().map(|&(c, s)| (c, s.to_string())).collect()
    }

    #[test]
    fn leading_inner_and_trailing_spaces() {
        assert_eq!(
            render("  a b  ", Span::WHOLE, "unix"),
            at(&[(0, "l"), (1, "l"), (3, "s"), (5, "r"), (6, "r"), (7, "U")])
        );
    }

    #[test]
    fn tabs_and_nbsp() {
        // The no-break space is two bytes: the next column is 4, not 3.
        assert_eq!(render("\ta\u{a0}b", Span::WHOLE, "unix"), at(&[(0, "t"), (2, "n"), (5, "U")]));
    }

    #[test]
    fn line_end_follows_fileformat() {
        assert_eq!(render("x", Span::WHOLE, "dos"), at(&[(1, "D")]));
        assert_eq!(render("x", Span::WHOLE, "mac"), at(&[(1, "M")]));
        assert_eq!(render("", Span::WHOLE, "unix"), at(&[(0, "U")]));
    }

    #[test]
    fn blank_line_is_all_leading() {
        assert_eq!(render("   ", Span::WHOLE, "unix"), at(&[(0, "l"), (1, "l"), (2, "l"), (3, "U")]));
    }

    #[test]
    fn span_limits_columns_and_line_end() {
        // Columns 2..=4 of "a b c d": the space at 3 only, no line end.
        assert_eq!(render("a b c d", Span { start: 2, end: 4 }, "unix"), at(&[(3, "s")]));
        // Reaching the line's length takes in the line end.
        assert_eq!(render("a b", Span { start: 1, end: 3 }, "unix"), at(&[(1, "s"), (3, "U")]));
    }

    #[test]
    fn trailing_after_multibyte_text() {
        assert_eq!(render("é ", Span::WHOLE, "unix"), at(&[(2, "r"), (3, "U")]));
    }
}
