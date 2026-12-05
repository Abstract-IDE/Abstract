//! [`Backdrop`]: a layer over the editor that fades it while a float is in
//! front, so the float stands out.
//!
//! Neovim shows the editor's text through a blended float, but not another
//! float's: a layer over one of ab-nui's floats would blank it out. So the
//! layer always goes under ab-nui's floats (fading the editor), and the
//! floats below the new one are faded by colour instead: their windows get a
//! highlight namespace holding faded copies of every group, until the float
//! in front goes away.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::error::Result;
use crate::geometry::{Position, Size};
use crate::lua;
use crate::nvim::Border;
use crate::nvim::Window;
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

    /// Open `layer` (made by [`Backdrop::layer`]) with this fade, for a float
    /// at `zindex`: under it and under ab-nui's other floats; those below
    /// `zindex` fade by colour (see the module doc).
    pub(crate) fn show(self, layer: &Popup, zindex: u32) -> Result<()> {
        let below: Vec<(Window, u32)> = crate::widget::popup::open_floats()
            .into_iter()
            .filter(|(w, z)| *z < zindex && !is_layer(*w))
            .collect();
        let lowest = below.iter().map(|(_, z)| *z).min().unwrap_or(zindex).min(zindex);
        layer.set_zindex(lowest.saturating_sub(1).max(1));
        layer.open()?;
        let true_colour = lua::get_option::<bool>("termguicolors").unwrap_or(false);
        if let Some(win) = layer.window() {
            LAYERS.with(|l| l.borrow_mut().insert(win.id(), Vec::new()));
            let hl = format!("Normal:{b},NormalFloat:{b}", b = groups::BACKDROP);
            win.set_option("winhighlight", hl)?;
            if true_colour {
                win.set_option("winblend", self.blend.min(100) as i64)?;
                let dimmed: Vec<Window> = below.into_iter().map(|(w, _)| w).collect();
                if !dimmed.is_empty() {
                    let ns = faded_namespace(self.blend)?;
                    for w in &dimmed {
                        dim(*w, ns);
                    }
                    LAYERS.with(|l| l.borrow_mut().insert(win.id(), dimmed));
                }
            }
        }
        Ok(())
    }

    /// Hide `layer` (shown by [`Backdrop::show`]), the floats it faded back
    /// to their colours.
    pub(crate) fn hide_layer(layer: &Popup) {
        if let Some(win) = layer.window() {
            let dimmed = LAYERS.with(|l| l.borrow_mut().remove(&win.id())).unwrap_or_default();
            for w in dimmed {
                undim(w);
            }
        }
        layer.hide();
    }

    /// Close `layer` for good (see [`Backdrop::hide_layer`]).
    pub(crate) fn close_layer(layer: &Popup) {
        Self::hide_layer(layer);
        layer.close();
    }
}

thread_local! {
    /// Each open layer's window → the floats it faded.
    static LAYERS: RefCell<HashMap<i64, Vec<Window>>> = RefCell::new(HashMap::new());
    /// How many layers fade each window (it fades while any does).
    static FADED: RefCell<HashMap<Window, u32>> = RefCell::new(HashMap::new());
}

fn is_layer(win: Window) -> bool {
    LAYERS.with(|l| l.borrow().contains_key(&win.id()))
}

fn dim(win: Window, ns: i64) {
    let n = FADED.with(|f| {
        let mut f = f.borrow_mut();
        let n = f.entry(win).or_insert(0);
        *n += 1;
        *n
    });
    if n == 1 && win.is_valid() {
        let _ = lua::call_api::<()>("nvim_win_set_hl_ns", (win.id(), ns));
    }
}

fn undim(win: Window) {
    let left = FADED.with(|f| {
        let mut f = f.borrow_mut();
        match f.get_mut(&win) {
            Some(n) if *n > 1 => {
                *n -= 1;
                *n
            },
            _ => {
                f.remove(&win);
                0
            },
        }
    });
    if left == 0 && win.is_valid() {
        let _ = lua::call_api::<()>("nvim_win_set_hl_ns", (win.id(), 0));
    }
}

/// Builds (again: the colorscheme may have changed) the namespace where
/// every highlight group's colours are faded toward the backdrop's
/// background, keeping `blend` percent of them — what the editor looks like
/// behind a layer of that blend.
const FADE_LUA: &str = r#"
return function(blend, backdrop)
  local ns = vim.api.nvim_create_namespace("ab_nui_faded_" .. blend)
  local get = vim.api.nvim_get_hl
  local base = get(0, { name = backdrop, link = false }).bg or get(0, { name = "Normal", link = false }).bg or 0
  local keep = blend / 100
  local function fade(c)
    if not c then return nil end
    local out = 0
    for _, shift in ipairs({ 65536, 256, 1 }) do
      local a, b = math.floor(c / shift) % 256, math.floor(base / shift) % 256
      out = out + math.floor(a * keep + b * (1 - keep) + 0.5) * shift
    end
    return out
  end
  for name, hl in pairs(get(0, { link = false })) do
    local f = vim.deepcopy(hl)
    f.fg, f.bg, f.sp = fade(hl.fg), fade(hl.bg), fade(hl.sp)
    f.default, f.link = nil, nil
    pcall(vim.api.nvim_set_hl, ns, name, f)
  end
  return ns
end
"#;

fn faded_namespace(blend: u8) -> Result<i64> {
    let build: mlua::Function = lua::lua()?.load(FADE_LUA).set_name("ab-nui/fade").eval()?;
    Ok(build.call((blend.min(100) as i64, groups::BACKDROP))?)
}
