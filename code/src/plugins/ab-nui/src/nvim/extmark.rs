//! Extmarks: neovim-rs's types, plus [`chunks`] to show a styled [`Line`]
//! as virtual text.

pub use wl_nvim::extmark::{Chunk, DecorationProvider, DrawRange, DrawWin, Extmark, ExtmarkPos, HlMode, Namespace, VirtTextPos};

use crate::text::Line;

/// A [`Line`] as virtual-text chunks (one per span).
pub fn chunks(line: &Line) -> Vec<Chunk> {
    line.spans.iter().map(|s| Chunk { text: s.text.clone(), hl: s.hl.clone() }).collect()
}
