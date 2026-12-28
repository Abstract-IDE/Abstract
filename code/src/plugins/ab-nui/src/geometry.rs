//! Layout math: sizes, rectangles, and how to place a floating window.

use crate::error::Result;
use crate::lua;

/// A length, either an absolute number of cells or a fraction of the parent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dim {
    /// Exactly this many cells.
    Cells(u32),
    /// A fraction (0.0–1.0) of the available space.
    Ratio(f64),
    /// As much as the content takes, within `min..=max` cells. The widget
    /// that has the content measures it ([`Dim::fit`]): a `Popup` its lines,
    /// a `Menu` its items, an `Input` its initial text; all of them their
    /// title too. Where nothing is measured (a `Surface`, whose view fills
    /// the size it is given), it is `min`.
    Fit { min: u32, max: u32 },
}

impl Dim {
    /// Resolve against a total length, clamped to `[1, total]`.
    pub fn resolve(self, total: u32) -> u32 {
        let raw = match self {
            Dim::Cells(n) => n,
            Dim::Ratio(r) => (total as f64 * r).round() as u32,
            Dim::Fit { min, .. } => min,
        };
        raw.clamp(1, total.max(1))
    }

    /// The length for `content` cells of content: [`Dim::Fit`] becomes that
    /// many [`Dim::Cells`], within its limits; the others stay as they are.
    pub fn fit(self, content: u32) -> Self {
        match self {
            Dim::Fit { min, max } => Dim::Cells(content.max(min).min(max)),
            fixed => fixed,
        }
    }

    fn is_fit(self) -> bool {
        matches!(self, Dim::Fit { .. })
    }
}

/// A desired width × height for a widget.
#[derive(Clone, Copy, Debug)]
pub struct Size {
    pub width: Dim,
    pub height: Dim,
}

impl Size {
    pub fn cells(width: u32, height: u32) -> Self {
        Self { width: Dim::Cells(width), height: Dim::Cells(height) }
    }

    pub fn ratio(width: f64, height: f64) -> Self {
        Self { width: Dim::Ratio(width), height: Dim::Ratio(height) }
    }

    /// As large as the content, up to `max_width` x `max_height` (and the
    /// room there is); see [`Dim::Fit`].
    pub fn fit_content(max_width: u32, max_height: u32) -> Self {
        Self { width: Dim::Fit { min: 1, max: max_width }, height: Dim::Fit { min: 1, max: max_height } }
    }

    /// [`Dim::fit`] in both directions.
    pub fn fit(self, (width, height): (u32, u32)) -> Self {
        Self { width: self.width.fit(width), height: self.height.fit(height) }
    }

    /// Whether the content decides either direction.
    pub(crate) fn is_fit(self) -> bool {
        self.width.is_fit() || self.height.is_fit()
    }
}

/// Where to anchor a floating widget.
#[derive(Clone, Copy, Debug)]
pub enum Position {
    /// Centered in the editor.
    Center,
    /// Absolute editor coordinates (top-left of the window).
    At { row: f64, col: f64 },
    /// A fraction (0.0–1.0) of the space left over once the window is placed:
    /// `0.0` hugs the top/left edge, `1.0` the bottom/right, `0.5` centers.
    /// Unlike [`Position::At`], this stays put relative to the editor when it
    /// is resized.
    Ratio { row: f64, col: f64 },
    /// Next to an editor cell (a word, a list's row, the cursor), without covering
    /// its row: the box starts right below it at `col`, or ends right above it
    /// when there is more room there; moved left as far as needed to fit.
    Beside { row: u32, col: u32 },
}

/// The part of the editor a float is laid out in: what [`Size`] ratios and
/// [`Position`]s are relative to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Bounds {
    /// The whole editor but the tabline and the command line
    /// ([`usable_area`]); a float may cover status lines.
    #[default]
    Editor,
    /// Where the windows are ([`windows_area`]): also without the status
    /// line along the bottom, so a float at the bottom sits above it.
    Windows,
}

impl Bounds {
    /// The area, in editor coordinates, for the editor as it is now.
    pub fn area(self) -> Result<Rect> {
        match self {
            Bounds::Editor => usable_area(),
            Bounds::Windows => windows_area(),
        }
    }
}

/// A resolved rectangle in editor cells.
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub row: f64,
    pub col: f64,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    /// Resolve a [`Size`] + [`Position`] for a window without a border; see
    /// [`Rect::resolve_framed`].
    pub fn resolve(size: Size, position: Position) -> Result<Self> {
        Self::resolve_framed(size, position, (0, 0))
    }

    /// Resolve a [`Size`] + [`Position`] for a float whose border adds
    /// `frame = (columns, rows)` cells around its content, against the
    /// [`usable_area`] of the editor.
    ///
    /// `size` is the CONTENT size: the returned `width`/`height` are what the
    /// window's text area gets (what `nvim_open_win` takes), clamped so that
    /// content + border fits in the usable area. `row`/`col` are the top-left
    /// of the whole box, border included (what `nvim_open_win` takes too);
    /// centering and [`Position::Ratio`] place the whole box.
    pub fn resolve_framed(size: Size, position: Position, frame: (u32, u32)) -> Result<Self> {
        Self::resolve_in(Bounds::Editor, size, position, frame)
    }

    /// [`Rect::resolve_framed`] within `bounds`.
    pub fn resolve_in(bounds: Bounds, size: Size, position: Position, frame: (u32, u32)) -> Result<Self> {
        Ok(Self::layout_in(bounds.area()?, size, position, frame))
    }

    /// [`Rect::resolve_framed`] against an explicit `area` (no Neovim calls).
    pub fn layout_in(area: Rect, size: Size, position: Position, frame: (u32, u32)) -> Self {
        let (frame_w, frame_h) = frame;
        let width = size.width.resolve(area.width).min(area.width.saturating_sub(frame_w).max(1));
        let height = size.height.resolve(area.height).min(area.height.saturating_sub(frame_h).max(1));
        let (outer_w, outer_h) = (width + frame_w, height + frame_h);
        let free = |total: u32, used: u32, r: f64| (total.saturating_sub(used) as f64 * r.clamp(0.0, 1.0)).floor();
        let (row, col) = match position {
            Position::Center => (area.row + free(area.height, outer_h, 0.5), area.col + free(area.width, outer_w, 0.5)),
            Position::At { row, col } => (row, col),
            Position::Ratio { row, col } => {
                (area.row + free(area.height, outer_h, row), area.col + free(area.width, outer_w, col))
            },
            Position::Beside { row, col } => {
                let (top, left) = (area.row as u32, area.col as u32);
                let (bottom, right) = (top + area.height, left + area.width);
                let below = bottom.saturating_sub(row + 1);
                let above = row.saturating_sub(top);
                let r = if outer_h <= below || below >= above { row + 1 } else { row.saturating_sub(outer_h) };
                // In the area whatever the cell (then over its row, if it must).
                let r = r.min(bottom.saturating_sub(outer_h)).max(top);
                let c = col.min(right.saturating_sub(outer_w)).max(left);
                (r as f64, c as f64)
            },
        };
        Rect { row, col, width, height }
    }

    /// Split this rect into two columns: `(left, right)`, separated by `gap`
    /// cells. `left_width` is taken from the left.
    pub fn split_h(self, left_width: u32, gap: u32) -> (Rect, Rect) {
        let left_width = left_width.min(self.width);
        let right_width = self.width.saturating_sub(left_width + gap);
        let left = Rect { width: left_width, ..self };
        let right = Rect { col: self.col + (left_width + gap) as f64, width: right_width, ..self };
        (left, right)
    }

    /// Split this rect into two rows: `(top, bottom)`, separated by `gap` cells.
    pub fn split_v(self, top_height: u32, gap: u32) -> (Rect, Rect) {
        let top_height = top_height.min(self.height);
        let bottom_height = self.height.saturating_sub(top_height + gap);
        let top = Rect { height: top_height, ..self };
        let bottom = Rect { row: self.row + (top_height + gap) as f64, height: bottom_height, ..self };
        (top, bottom)
    }
}

/// Current editor size as `(columns, lines)`.
pub fn editor_size() -> Result<(u32, u32)> {
    let cols: i64 = lua::get_option("columns")?;
    let lines: i64 = lua::get_option("lines")?;
    Ok((cols.max(1) as u32, lines.max(1) as u32))
}

/// The part of the editor floats are laid out in, in editor coordinates:
/// every row except the command line (`cmdheight`) and, when it is shown, the
/// tabline. Floats may cover statuslines, so those are not subtracted.
pub fn usable_area() -> Result<Rect> {
    let (cols, lines) = editor_size()?;
    let cmdheight: i64 = lua::get_option("cmdheight")?;
    let tabline = match lua::get_option::<i64>("showtabline")? {
        0 => false,
        1 => wl_nvim::TabPage::count() > 1,
        _ => true,
    };
    let top = u32::from(tabline);
    let rows = lines.saturating_sub(cmdheight.max(0) as u32 + top).max(1);
    Ok(Rect { row: top as f64, col: 0.0, width: cols, height: rows })
}

/// The area the windows take: the [`usable_area`] less the status line
/// along the bottom, when there is one — always with `laststatus` 2 (the
/// bottom windows have one) and 3 (the global one), with 1 only when the
/// tab page has more than one window.
pub fn windows_area() -> Result<Rect> {
    let area = usable_area()?;
    let statusline = match lua::get_option::<i64>("laststatus")? {
        0 => false,
        1 => wl_nvim::TabPage::current().windows()?.iter().filter(|w| !w.is_float()).count() > 1,
        _ => true,
    };
    Ok(Rect { height: area.height.saturating_sub(u32::from(statusline)).max(1), ..area })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { row: 0.0, col: 0.0, width: 80, height: 23 };

    #[test]
    fn full_size_content_leaves_room_for_the_border() {
        let r = Rect::layout_in(AREA, Size::ratio(1.0, 1.0), Position::Center, (2, 2));
        assert_eq!((r.width, r.height, r.row, r.col), (78, 21, 0.0, 0.0));
        let r = Rect::layout_in(AREA, Size::cells(500, 500), Position::Center, (0, 0));
        assert_eq!((r.width, r.height), (80, 23));
    }

    #[test]
    fn center_places_the_whole_box() {
        let r = Rect::layout_in(AREA, Size::cells(20, 6), Position::Center, (2, 2));
        assert_eq!((r.row, r.col), (7.0, 29.0));
        let top = Rect { row: 1.0, ..AREA };
        let r = Rect::layout_in(top, Size::cells(20, 6), Position::Center, (2, 2));
        assert_eq!(r.row, 8.0);
    }

    #[test]
    fn ratio_position_uses_the_free_space_around_the_box() {
        let r = Rect::layout_in(AREA, Size::cells(20, 5), Position::Ratio { row: 1.0, col: 1.0 }, (2, 2));
        assert_eq!((r.row, r.col), (16.0, 58.0));
    }

    #[test]
    fn fit_takes_the_content_within_its_limits() {
        let fit = Dim::Fit { min: 10, max: 30 };
        assert_eq!(fit.fit(4), Dim::Cells(10));
        assert_eq!(fit.fit(20), Dim::Cells(20));
        assert_eq!(fit.fit(99), Dim::Cells(30));
        assert_eq!(fit.resolve(80), 10);
        assert_eq!(Dim::Ratio(0.5).fit(99), Dim::Ratio(0.5));
    }

    #[test]
    fn beside_goes_below_the_cell_or_above_and_stays_in_the_area() {
        let at = |row, col| {
            let r = Rect::layout_in(AREA, Size::cells(20, 2), Position::Beside { row, col }, (2, 2));
            (r.row, r.col)
        };
        assert_eq!(at(5, 3), (6.0, 3.0));
        // The last row it fits below, then above.
        assert_eq!(at(18, 3), (19.0, 3.0));
        assert_eq!(at(19, 3), (15.0, 3.0));
        assert_eq!(at(22, 70), (18.0, 58.0));
        // No room on either side: in the area all the same.
        let small = Rect { row: 1.0, height: 5, ..AREA };
        let r = Rect::layout_in(small, Size::cells(20, 2), Position::Beside { row: 3, col: 0 }, (2, 2));
        assert_eq!(r.row, 2.0);
    }
}
