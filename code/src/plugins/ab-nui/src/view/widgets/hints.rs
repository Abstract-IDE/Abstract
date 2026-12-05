//! `KeyHints` — the ubiquitous "Tab focus · CR select · q quit" footer line.

use std::rc::Rc;

use crate::text::{Line, Span, Wrap, display_width};
use crate::theme::groups;
use crate::view::canvas::Canvas;
use crate::view::widget::{Area, Constraints, Cx, Size, Widget};
use crate::view::widgets::text::Text;

/// A row of `key label` pairs separated by `·`, keys accented, labels muted.
/// Wraps onto extra rows when the area is narrow. With [`KeyHints::grid`],
/// the pairs line up in columns instead.
pub struct KeyHints {
    text: Text,
    pairs: Vec<(String, String)>,
    grid: bool,
}

/// Cells between grid columns.
const GAP: u16 = 3;

impl KeyHints {
    pub fn new(pairs: Vec<(&str, &str)>) -> Self {
        let mut line = Line::empty();
        for (i, (key, label)) in pairs.iter().enumerate() {
            if i > 0 {
                line.spans.push(Span::hl(" · ", groups::MUTED));
            }
            line.spans.push(Span::hl(key.to_string(), groups::ACCENT));
            line.spans.push(Span::hl(format!(" {label}"), groups::MUTED));
        }
        Self {
            text: Text::from_line(line).wrap(Wrap::Word),
            pairs: pairs.into_iter().map(|(k, l)| (k.to_owned(), l.to_owned())).collect(),
            grid: false,
        }
    }

    /// Lay the pairs out in aligned columns, as many as fit: keys in one
    /// width, labels in another, row by row. Off by default.
    pub fn grid(mut self, on: bool) -> Self {
        self.grid = on;
        self
    }

    /// (key width, cell width) of the grid.
    fn cell(&self) -> (u16, u16) {
        let key_w = self.pairs.iter().map(|(k, _)| display_width(k)).max().unwrap_or(0);
        let label_w = self.pairs.iter().map(|(_, l)| display_width(l)).max().unwrap_or(0);
        (key_w, key_w + 1 + label_w)
    }

    /// Columns and rows of the grid in `width` cells.
    fn shape(&self, width: u16) -> (usize, usize) {
        let (_, cell) = self.cell();
        let cols = ((width.saturating_add(GAP)) / (cell + GAP).max(1)).max(1) as usize;
        let cols = cols.min(self.pairs.len().max(1));
        (cols, self.pairs.len().div_ceil(cols))
    }
}

impl Widget for KeyHints {
    fn measure(&self, c: Constraints) -> Size {
        if !self.grid {
            return self.text.measure(c);
        }
        let (_, cell) = self.cell();
        let (cols, rows) = self.shape(c.max_w);
        let w = (cols as u16).saturating_mul(cell + GAP).saturating_sub(GAP);
        c.clamp(Size::new(w, rows as u16))
    }

    fn paint(&self, cx: &mut Cx, area: Area, canvas: &mut Canvas) {
        if !self.grid {
            return self.text.paint(cx, area, canvas);
        }
        let (key_w, cell) = self.cell();
        let (cols, _) = self.shape(area.w);
        for (i, (key, label)) in self.pairs.iter().enumerate() {
            let (row, col) = ((i / cols) as u16, (i % cols) as u16);
            if row >= area.h {
                break;
            }
            let x = area.x + col * (cell + GAP);
            let y = area.y + row;
            let room = (area.x + area.w).saturating_sub(x);
            canvas.put_str_clipped(x, y, room, key, Some(Rc::from(groups::ACCENT)));
            let lx = x + key_w + 1;
            canvas.put_str_clipped(lx, y, (area.x + area.w).saturating_sub(lx), label, Some(Rc::from(groups::MUTED)));
        }
    }
}
