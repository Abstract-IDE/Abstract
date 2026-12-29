//! "[1/3]" beside a match, until the cursor leaves it.

use std::cell::Cell;

use wl_nvim::{Buffer, Chunk, Extmark, Namespace, Window, vimscript};
use wp_ui::Result;

pub const HL: &str = "AbstractSearchCount";

/// What it was shown for.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Shown {
    buf: Buffer,
    cursor: (usize, usize),
}

thread_local! {
    static SHOWN: Cell<Option<Shown>> = const { Cell::new(None) };
}

fn ns() -> Namespace {
    Namespace::create("abstract_messages_search")
}

fn here() -> Result<Shown> {
    let win = Window::current();
    Ok(Shown { buf: win.buffer()?, cursor: win.cursor()? })
}

/// Show `text` ("/pattern   [1/3]") at the end of the cursor's line.
pub fn show(text: &str) {
    clear();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let _ = here().and_then(|shown| {
        let mark = Extmark { virt_text: vec![Chunk::new(text, Some(HL))], ..Default::default() };
        shown.buf.set_extmark(ns(), shown.cursor.0.saturating_sub(1), 0, &mark)?;
        SHOWN.set(Some(shown));
        Ok(())
    });
}

pub fn clear() {
    if let Some(shown) = SHOWN.take()
        && shown.buf.is_valid()
    {
        let _ = shown.buf.clear_namespace(ns(), ..);
    }
}

/// Gone with the match: the cursor is elsewhere, or nothing is highlighted
/// (`:nohlsearch`).
pub fn check() {
    let Some(shown) = SHOWN.get() else { return };
    let highlighted = vimscript::eval::<i64>("v:hlsearch").is_ok_and(|on| on != 0);
    if !highlighted || here().ok() != Some(shown) {
        clear();
    }
}
