//! The popup: the rows in columns, along the bottom of the screen.

use wl_nvim::window::{Border, Relative, TitlePos, WinConfig, Window};
use wl_nvim::{Buffer, Chunk, Namespace, editor, option, vimscript};
use wp_ui::Result;
use wp_ui::nvim::render::{Renderer, Row as Painted};
use wp_ui::text::{Line, Span, display_width, truncate_line};
use wp_ui::theme::groups;

use crate::keys::look_all;
use crate::tree::Row;

pub const KEY: &str = "AbstractKeysKey";
pub const ARROW: &str = "AbstractKeysArrow";
pub const DESC: &str = "AbstractKeysDesc";
pub const GROUP: &str = "AbstractKeysGroup";
pub const VALUE: &str = "AbstractKeysValue";

const MIN_COLUMN: usize = 24;
const MAX_COLUMN: usize = 44;
/// With values to read.
const MAX_WIDE_COLUMN: usize = 90;
const GAP: usize = 3;
const MAX_HEIGHT: usize = 20;
/// The hint and the empty line above it.
const HINT_LINES: usize = 2;
/// Above Seek's and ab-nui's.
const ZINDEX: u32 = 1000;

/// How many columns there are, and how wide one may be.
fn columns(rows: usize, widest: usize, wide: bool, width: usize) -> (usize, usize) {
    let max = if wide { MAX_WIDE_COLUMN } else { MAX_COLUMN };
    let column = widest.clamp(MIN_COLUMN, max).min(width.max(1));
    let n = ((width + GAP) / (column + GAP)).clamp(1, rows.max(1));
    (n, ((width + GAP) / n - GAP).min(max))
}

/// The first line of the window and its lines, in `free` lines of the
/// screen (with the border's two): at the bottom, unless the cursor is
/// there and there is more room above it.
fn place(height: usize, free: usize, cursor: usize) -> (usize, usize) {
    let below = free.saturating_sub(cursor + 1);
    let fits = |room: usize| height.min(room.saturating_sub(2)).max(1);
    if height + 2 <= below || below >= cursor {
        let height = fits(below.max(3));
        (free.saturating_sub(height + 2), height)
    } else {
        // Right above it: near where one looks.
        let height = fits(cursor);
        (cursor.saturating_sub(height + 2), height)
    }
}

fn cell(row: &Row, keys: &str, keys_width: usize, width: usize) -> Line {
    let mut spans = vec![
        Span::raw(" ".repeat(keys_width.saturating_sub(display_width(keys) as usize))),
        Span::hl(keys, KEY),
        Span::hl(" \u{279c} ", ARROW),
    ];
    let desc = if row.group { format!("+{}", row.desc) } else { row.desc.clone() };
    let room = !desc.is_empty() && !row.value.is_empty();
    spans.push(Span::hl(desc, if row.group { GROUP } else { DESC }));
    spans.push(Span::hl(format!("{}{}", if room { "  " } else { "" }, row.value), VALUE));
    truncate_line(&Line::from_spans(spans), width as u16)
}

/// The rows, down each column and then the next; each column as wide as
/// what is in it.
fn lines(rows: &[Row], width: usize) -> Vec<Line> {
    let keys: Vec<String> = rows.iter().map(|r| look_all(&r.keys)).collect();
    let text = |r: &Row| display_width(&r.desc) as usize + display_width(&r.value) as usize + 3;
    let widest = |of: &[String]| of.iter().map(|k| display_width(k) as usize).max().unwrap_or(0);
    let widest_row = widest(&keys) + 3 + rows.iter().map(text).max().unwrap_or(0);
    let (n, column) = columns(rows.len(), widest_row, rows.iter().any(|r| !r.value.is_empty()), width);
    let height = rows.len().div_ceil(n).max(1);
    let mut out = vec![Line::empty(); height.min(rows.len())];
    for (x, (rows, keys)) in rows.chunks(height).zip(keys.chunks(height)).enumerate() {
        let start = out.iter().map(|l| l.width() as usize).max().unwrap_or(0) + if x > 0 { GAP } else { 0 };
        for ((line, row), key) in out.iter_mut().zip(rows).zip(keys) {
            let pad = start - line.width() as usize;
            line.spans.push(Span::raw(" ".repeat(pad)));
            line.spans.extend(cell(row, key, widest(keys), column).spans);
        }
    }
    out
}

/// What the popup's own keys do.
fn hint(scrolls: bool) -> Line {
    let mut spans = vec![Span::hl("<Esc>", KEY), Span::hl(" close  ", VALUE), Span::hl("<BS>", KEY)];
    spans.push(Span::hl(" back", VALUE));
    if scrolls {
        spans.extend([Span::hl("  <C-d>/<C-u>", KEY), Span::hl(" more", VALUE)]);
    }
    Line::from_spans(spans)
}

fn indent(line: &Line, by: usize) -> Line {
    let mut spans = vec![Span::raw(" ".repeat(by))];
    spans.extend(line.spans.iter().cloned());
    Line::from_spans(spans)
}

pub struct Popup {
    buf: Buffer,
    win: Option<Window>,
    renderer: Renderer,
    lines: Vec<Line>,
    /// The first line shown, and how many are.
    first: usize,
    height: usize,
    /// Inside the border.
    width: usize,
    /// Whether there is room for the hint.
    hint: bool,
}

impl Popup {
    pub fn new() -> Result<Self> {
        let buf = Buffer::scratch()?;
        buf.set_option("bufhidden", "hide")?;
        let renderer = Renderer::new(buf, Namespace::create("abstract_keys"));
        Ok(Self { buf, win: None, renderer, lines: Vec::new(), first: 0, height: 0, width: 0, hint: false })
    }

    /// Show `rows`, now.
    pub fn show(&mut self, title: &str, rows: &[Row]) -> Result<()> {
        let screen = |name| option::get::<u32>(name).map(|n| n as usize);
        let (width, free) = (screen("columns")?, screen("lines")? - screen("cmdheight")?);
        let free = free - usize::from(screen("laststatus")? > 0);
        // Most of it; the rest is margins and the border.
        let most = (width * 9 / 10).saturating_sub(4).max(1);
        let lines = lines(rows, most);
        let cursor: i64 = vimscript::call("screenrow", ())?;
        let wanted = lines.len().min(MAX_HEIGHT) + HINT_LINES;
        let (row, height) = place(wanted, free, (cursor.max(1) - 1) as usize);
        self.hint = height > HINT_LINES;
        self.height = if self.hint { height - HINT_LINES } else { height };
        (self.lines, self.first) = (lines, 0);
        // As wide as what it says.
        let text = self.lines.iter().map(|l| l.width() as usize).max().unwrap_or(0);
        let hint = hint(self.can_scroll()).width() as usize;
        let inner = text.max(hint).max(display_width(title) as usize + 2).min(most);
        self.width = inner + 2;
        self.paint()?;
        let config = WinConfig {
            relative: Some(Relative::Editor),
            row: Some(row as f64),
            col: Some(((width - inner.min(width)).saturating_sub(4) / 2) as f64),
            width: Some(self.width as u32),
            height: Some(height as u32),
            border: Some(Border::Rounded),
            title: Some(vec![Chunk::from((format!(" {title} ").as_str(), groups::TITLE))]),
            title_pos: Some(TitlePos::Center),
            focusable: Some(false),
            zindex: Some(ZINDEX),
            minimal: true,
            ..Default::default()
        };
        match self.win.filter(|w| w.is_valid()) {
            Some(win) => win.set_config(&config)?,
            None => {
                let win = Window::open(self.buf, false, &WinConfig { noautocmd: true, ..config })?;
                self.win = Some(win);
                win.set_option("wrap", false)?;
                let ui = format!("Normal:{},NormalFloat:{0},FloatBorder:{}", groups::NORMAL, groups::BORDER);
                win.set_option("winhighlight", ui)?;
            },
        }
        Ok(editor::flush()?)
    }

    /// The lines in view, and the hint in the middle under them.
    fn paint(&mut self) -> Result<()> {
        let shown = self.lines.iter().skip(self.first).take(self.height);
        let mut out: Vec<Line> = shown.map(|l| indent(l, 1)).collect();
        if self.hint {
            let hint = hint(self.can_scroll());
            out.push(Line::empty());
            out.push(indent(&hint, self.width.saturating_sub(hint.width() as usize) / 2));
        }
        self.renderer.render(out.iter().map(Painted::from_line).collect())?;
        Ok(())
    }

    pub fn can_scroll(&self) -> bool {
        self.lines.len() > self.height
    }

    pub fn scroll(&mut self, down: bool) -> Result<()> {
        let half = (self.height / 2).max(1);
        self.first = match down {
            true => (self.first + half).min(self.lines.len().saturating_sub(self.height)),
            false => self.first.saturating_sub(half),
        };
        self.paint()?;
        Ok(editor::flush()?)
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        if let Some(win) = self.win.take().filter(|w| w.is_valid()) {
            let _ = win.close(true);
        }
        if self.buf.is_valid() {
            let _ = self.buf.delete(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::split;
    use crate::tree::{Entry, Kind, rows};

    #[test]
    fn columns_fit_the_width() {
        assert_eq!(columns(30, 10, false, 100), (3, 31));
        // A few rows: no wider than they may be.
        assert_eq!(columns(2, 10, false, 100), (2, 44));
        assert_eq!(columns(1, 10, false, 100), (1, 44));
        assert_eq!(columns(30, 500, true, 100), (1, 90));
        assert_eq!(columns(30, 500, true, 20), (1, 20));
    }

    #[test]
    fn it_stays_off_the_cursor() {
        // Of 40 lines; five and the border.
        assert_eq!(place(5, 40, 10), (33, 5));
        assert_eq!(place(5, 40, 32), (33, 5));
        assert_eq!(place(5, 40, 33), (26, 5));
        assert_eq!(place(5, 40, 38), (31, 5));
        // No room on either side: shorter, where there is more.
        assert_eq!(place(20, 24, 14), (0, 12));
        assert_eq!(place(20, 24, 5), (6, 16));
        assert_eq!(place(20, 4, 3), (0, 1));
    }

    #[test]
    fn rows_go_down_and_then_right() {
        let map = |k: &str, d: &str| Entry::new(split(k), d, Kind::Mapping { local: false, nowait: false });
        let entries = [map("a", "one"), map("b", "two"), map("cx", "three")];
        let lines: Vec<String> = lines(&rows(&entries, &[], false), 60).iter().map(Line::text).collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("a \u{279c} one") && lines[0].contains("cx \u{279c} three"), "{lines:?}");
        assert!(lines[1].starts_with("b \u{279c} two"));
        // No wider than what is in them.
        assert_eq!(lines[0], "a \u{279c} one   cx \u{279c} three");
    }
}
