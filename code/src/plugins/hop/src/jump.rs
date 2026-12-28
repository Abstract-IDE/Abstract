//! Showing the labels, reading the one typed, and going there.

use wl_nvim::extmark::{Chunk, Extmark, HlMode, Namespace, VirtTextPos};
use wl_nvim::{Buffer, Window, editor, vimscript};
use wp_ui::Result;

use crate::labels::{labels, word_starts};
use crate::setup::config;

/// A label's only key.
pub const KEY: &str = "HopNextKey";
/// The first of several, and the rest.
pub const FIRST: &str = "HopNextKey1";
pub const REST: &str = "HopNextKey2";
/// The text meanwhile.
pub const DIM: &str = "HopUnmatched";

/// Above everything drawn on the text.
const PRIORITY: u32 = 65_000;

/// A row counts as this many columns: what is on the cursor's line is near.
const ROW: usize = 10;

/// `(row, col)`: 1-based row, 0-based byte column, as cursors are.
type Place = (usize, usize);

struct Hint {
    label: String,
    at: Place,
}

/// Jump to a word of the current window.
pub fn words() -> Result<()> {
    let (win, buf, config) = (Window::current(), Buffer::current(), config());
    let places = places(win, buf)?;
    if places.is_empty() {
        return Ok(());
    }
    if let ([only], true) = (&places[..], config.jump_to_only_one) {
        return go(win, *only);
    }
    let hints = labels(&config.keys, places.len()).into_iter().zip(places);
    let mut hints: Vec<Hint> = hints.map(|(label, at)| Hint { label, at }).collect();

    let marks = Marks { buf, ns: Namespace::create("abstract_hop"), dim: Namespace::create("abstract_hop_dim") };
    if config.dim {
        marks.dim(win)?;
    }
    let chosen = loop {
        marks.show(&hints)?;
        vimscript::command("redraw")?;
        let Some(key) = editor::getkey() else { break None };
        let typed = if key == "<lt>" { "<" } else { &key };
        hints.retain_mut(|h| match h.label.strip_prefix(typed) {
            Some(rest) => {
                h.label = rest.into();
                true
            },
            None => false,
        });
        match &hints[..] {
            // Not a label: it means what it always does. `<Esc>` is over
            // with.
            [] => {
                if key != "<Esc>" {
                    editor::feed(&key, "i");
                }
                break None;
            },
            [hint, ..] if hint.label.is_empty() => break Some(hint.at),
            _ => {},
        }
    };
    drop(marks);
    match chosen {
        Some(at) => go(win, at),
        None => Ok(()),
    }
}

/// The words on the screen, the nearest to the cursor first.
fn places(win: Window, buf: Buffer) -> Result<Vec<Place>> {
    let cursor = win.cursor()?;
    let from = win.cell_of(cursor.0, cursor.1)?.unwrap_or_default();
    let (first, last) = win.visible_lines()?;
    let mut places = Vec::new();
    for (i, line) in buf.lines(first - 1..last)?.iter().enumerate() {
        let row = first + i;
        // In a closed fold: its text isn't on the screen.
        if vimscript::call::<i64>("foldclosed", (row as i64,))? != -1 {
            continue;
        }
        for col in word_starts(line) {
            // Scrolled out sideways otherwise.
            if let Some((r, c)) = win.cell_of(row, col)?
                && (row, col) != cursor
            {
                let far = r.abs_diff(from.0) as usize * ROW + c.abs_diff(from.1) as usize;
                places.push((far, (row, col)));
            }
        }
    }
    places.sort_unstable();
    Ok(places.into_iter().map(|(_, at)| at).collect())
}

/// Go to `at`; `<C-o>` comes back.
fn go(win: Window, (row, col): Place) -> Result<()> {
    vimscript::command("normal! m'")?;
    Ok(win.set_cursor(row, col)?)
}

/// What is drawn while choosing, gone when dropped.
struct Marks {
    buf: Buffer,
    ns: Namespace,
    dim: Namespace,
}

impl Marks {
    fn dim(&self, win: Window) -> Result<()> {
        let (first, last) = win.visible_lines()?;
        let end = last.min(self.buf.line_count()?);
        for row in first - 1..end {
            let len = self.buf.line(row)?.unwrap_or_default().len();
            let mark = Extmark {
                end_row: Some(row),
                end_col: Some(len),
                hl_group: Some(DIM.into()),
                priority: Some(PRIORITY - 1),
                ..Default::default()
            };
            self.buf.set_extmark(self.dim, row, 0, &mark)?;
        }
        Ok(())
    }

    fn show(&self, hints: &[Hint]) -> Result<()> {
        self.buf.clear_namespace(self.ns, ..)?;
        for Hint { label, at: (row, col) } in hints {
            let first = label.chars().next().map_or(0, char::len_utf8);
            let virt_text = if first == label.len() {
                vec![Chunk::from((label.as_str(), KEY))]
            } else {
                vec![Chunk::from((&label[..first], FIRST)), Chunk::from((&label[first..], REST))]
            };
            let mark = Extmark {
                virt_text,
                virt_text_pos: VirtTextPos::Overlay,
                hl_mode: Some(HlMode::Combine),
                priority: Some(PRIORITY),
                ..Default::default()
            };
            self.buf.set_extmark(self.ns, row - 1, *col, &mark)?;
        }
        Ok(())
    }
}

impl Drop for Marks {
    fn drop(&mut self) {
        for ns in [self.ns, self.dim] {
            let _ = self.buf.clear_namespace(ns, ..);
        }
    }
}
