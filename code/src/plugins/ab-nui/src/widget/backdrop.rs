//! [`Backdrop`]: a layer over the editor that fades it while a float is in
//! front, so the float stands out.

use crate::error::Result;
use crate::geometry::{Position, Size};
use crate::lua;
use crate::nvim::Border;
use crate::theme::groups;
use crate::widget::popup::{Popup, PopupOptions};

/// A layer covering the editor behind a float, in [`groups::BACKDROP`] (the
/// editor's own background by default): the text behind fades, the
/// background keeps its colour. Clicks and scrolls on it do nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backdrop {
    /// How much of the editor shows through, in percent (`winblend`): lower
    /// fades it more. Needs true colour; without it the editor is covered.
    pub blend: u8,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self { blend: 45 }
    }
}

impl Backdrop {
    /// The layer's popup, just below `zindex` (not opened).
    pub(crate) fn layer(zindex: u32) -> Result<Popup> {
        Popup::new(PopupOptions {
            size: Size::ratio(1.0, 1.0),
            position: Position::At { row: 0.0, col: 0.0 },
            border: Border::None,
            focusable: false,
            enter: false,
            zindex: zindex.saturating_sub(1).max(1),
            // Not focusable, but catching the mouse: clicks/scrolls stop here.
            mouse: Some(true),
            ..Default::default()
        })
    }

    /// Open `layer` (made by [`Backdrop::layer`]) with this fade.
    pub(crate) fn show(self, layer: &Popup) -> Result<()> {
        layer.open()?;
        if let Some(win) = layer.window() {
            let hl = format!("Normal:{b},NormalFloat:{b}", b = groups::BACKDROP);
            win.set_option("winhighlight", hl)?;
            if lua::get_option::<bool>("termguicolors").unwrap_or(false) {
                win.set_option("winblend", self.blend.min(100) as i64)?;
            }
        }
        Ok(())
    }
}
