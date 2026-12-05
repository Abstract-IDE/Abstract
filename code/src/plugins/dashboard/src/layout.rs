//! Where everything goes in a window of a given size (no Neovim calls, so
//! it is unit-tested).

use wp_ui::text::{Line, Span, display_width};

use crate::config::Item;
use crate::hl;

/// Blank rows between the logo and the menu.
const GAP_HEADER: usize = 1;
/// Blank rows between the menu and the footer.
const GAP_FOOTER: usize = 4;

/// A laid-out dashboard.
#[derive(Debug, Default)]
pub struct Frame {
    pub lines: Vec<Line>,
    /// Each item's cursor spot: 1-based row, 0-based byte column (its
    /// description's first letter).
    pub spots: Vec<(usize, usize)>,
}

fn pad(n: u16) -> String {
    " ".repeat(n as usize)
}

/// How the menu is spaced.
#[derive(Clone, Copy, Debug)]
pub struct Menu {
    /// Width in cells (narrowed to fit the window).
    pub width: u16,
    /// Blank rows between items.
    pub gap: usize,
}

/// Lay out `header`, `items` (spaced by `menu`) and `footer`, centred in a
/// `cols` × `rows` window.
pub fn layout(header: &[String], items: &[Item], menu: Menu, footer: &[Line], cols: u16, rows: u16) -> Frame {
    let mut lines = Vec::new();

    // The logo is centred as a block, so its lines stay aligned.
    let logo_w = header.iter().map(|l| display_width(l)).max().unwrap_or(0);
    let logo_left = cols.saturating_sub(logo_w) / 2;
    for l in header {
        lines.push(Line::from_spans([Span::raw(pad(logo_left)), Span::hl(l.clone(), hl::HEADER)]));
    }
    if !header.is_empty() {
        lines.extend((0..GAP_HEADER).map(|_| Line::empty()));
    }

    let width = menu.width.min(cols);
    let left = cols.saturating_sub(width) / 2;
    let mut spots = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            lines.extend((0..menu.gap).map(|_| Line::empty()));
        }
        let icon = format!("{}  ", item.icon);
        let used = display_width(&icon) + display_width(&item.desc) + display_width(&item.key);
        let fill = width.saturating_sub(used).max(1);
        let lead = pad(left);
        spots.push((lines.len() + 1, lead.len() + icon.len()));
        lines.push(Line::from_spans([
            Span::raw(lead),
            Span::hl(icon, hl::ICON),
            Span::hl(item.desc.clone(), hl::DESC),
            Span::raw(pad(fill)),
            Span::hl(item.key.clone(), hl::KEY),
        ]));
    }

    if !footer.is_empty() {
        lines.extend((0..GAP_FOOTER).map(|_| Line::empty()));
        for l in footer {
            let mut spans = vec![Span::raw(pad(cols.saturating_sub(l.width()) / 2))];
            spans.extend(l.spans.iter().cloned());
            lines.push(Line::from_spans(spans));
        }
    }

    // Centre vertically.
    let top = (rows as usize).saturating_sub(lines.len()) / 2;
    if top > 0 {
        lines.splice(0..0, (0..top).map(|_| Line::empty()));
        for spot in &mut spots {
            spot.0 += top;
        }
    }
    Frame { lines, spots }
}

/// Which item the cursor lands on after moving to `row` from item `from`:
/// the item on that row; past the menu (`G`, `gg`), the last or first;
/// else the next one in the direction it moved.
pub fn snap(spots: &[(usize, usize)], from: usize, row: usize) -> usize {
    if let Some(i) = spots.iter().position(|s| s.0 == row) {
        return i;
    }
    match (spots.first(), spots.last()) {
        (Some(first), _) if row < first.0 => return 0,
        (_, Some(last)) if row > last.0 => return spots.len() - 1,
        _ => {},
    }
    let Some(&(at, _)) = spots.get(from) else { return 0 };
    if row > at { (from + 1).min(spots.len().saturating_sub(1)) } else { from.saturating_sub(1) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Action;

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.text.as_str()).collect()
    }

    fn items() -> Vec<Item> {
        vec![
            Item::new("N", "New File", "n", Action::command("ene")),
            Item::new("Q", "Quit", "q", Action::command("qa")),
        ]
    }

    #[test]
    fn centres_everything() {
        let header = vec!["AAAA".to_string(), "AA".to_string()];
        let footer = vec![Line::raw("foot")];
        let f = layout(&header, &items(), Menu { width: 20, gap: 0 }, &footer, 40, 30);
        // 2 header + 1 gap + 2 items + 4 gap + 1 footer = 10 rows, 10 above.
        assert_eq!(f.lines.len(), 20);
        assert_eq!(text(&f.lines[10]), format!("{}AAAA", " ".repeat(18)));
        assert_eq!(text(&f.lines[11]), format!("{}AA", " ".repeat(18)));
        assert_eq!(text(&f.lines[13]), format!("{}N  New File{}n", " ".repeat(10), " ".repeat(8)));
        assert_eq!(text(&f.lines[19]), format!("{}foot", " ".repeat(18)));
        assert_eq!(f.spots, vec![(14, 13), (15, 13)]);
    }

    #[test]
    fn narrow_window_shrinks_the_menu() {
        let f = layout(&[], &items(), Menu { width: 50, gap: 0 }, &[], 13, 2);
        assert_eq!(text(&f.lines[0]), "N  New File n");
        assert_eq!(f.spots[0], (1, 3));
    }

    #[test]
    fn gap_spaces_the_items() {
        let f = layout(&[], &items(), Menu { width: 20, gap: 1 }, &[], 20, 3);
        assert_eq!(f.lines.len(), 3);
        assert_eq!(text(&f.lines[1]), "");
        assert_eq!(f.spots, vec![(1, 3), (3, 3)]);
    }

    #[test]
    fn snapping_skips_blank_rows() {
        let spots = [(5, 0), (6, 0), (8, 0)];
        assert_eq!(snap(&spots, 0, 6), 1);
        assert_eq!(snap(&spots, 1, 7), 2);
        assert_eq!(snap(&spots, 2, 7), 1);
        assert_eq!(snap(&spots, 0, 1), 0);
        assert_eq!(snap(&spots, 2, 20), 2);
        assert_eq!(snap(&spots, 0, 20), 2);
        assert_eq!(snap(&spots, 2, 1), 0);
    }
}
