//! Windows: [`Window`] is neovim-rs's handle (one type across Abstract).
//! [`FloatConfig`] / [`SplitConfig`] describe UI windows in layout terms
//! (a [`Rect`]) and become neovim-rs [`WinConfig`]s; [`WindowExt`] opens and
//! styles them.

pub use wl_nvim::window::{Anchor, Border, Relative, SplitDir, TitlePos, WinConfig, Window};

use crate::error::Result;
use crate::geometry::Rect;
use crate::nvim::buffer::Buffer;

/// Everything needed to open a floating window over `rect`.
#[derive(Clone, Debug)]
pub struct FloatConfig {
    pub rect: Rect,
    pub relative: Relative,
    pub anchor: Anchor,
    /// Place the float relative to this (0-based) text position in the window's
    /// buffer. Only valid with [`Relative::Win`].
    pub bufpos: Option<(usize, usize)>,
    pub border: Border,
    pub title: Option<String>,
    pub title_pos: TitlePos,
    pub focusable: bool,
    pub zindex: u32,
    /// Whether the cursor enters the window on open.
    pub enter: bool,
    /// Use `style = "minimal"` (no numbers/signcolumn/etc).
    pub minimal: bool,
    /// Whether mouse events stop at the window (Neovim's default: only when
    /// focusable). Sent with every config, because Neovim resets `mouse` to
    /// `focusable` whenever `focusable` is set.
    pub mouse: Option<bool>,
}

impl FloatConfig {
    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            relative: Relative::Editor,
            anchor: Anchor::default(),
            bufpos: None,
            border: Border::default(),
            title: None,
            title_pos: TitlePos::default(),
            focusable: true,
            zindex: 50,
            enter: true,
            minimal: true,
            mouse: None,
        }
    }

    /// The neovim-rs config to open (`update = false`) or reconfigure
    /// (`update = true`) the float with.
    pub fn to_config(&self, update: bool) -> WinConfig {
        // Re-sending `relative = "cursor"` would measure from the CURRENT
        // window's cursor (once the float is focused, its own), so an update
        // keeps the position Neovim already resolved.
        let keep_position = update && self.relative == Relative::Cursor;
        let mut c = WinConfig {
            width: Some(self.rect.width),
            height: Some(self.rect.height),
            focusable: Some(self.focusable),
            mouse: Some(self.mouse.unwrap_or(self.focusable)),
            zindex: Some(self.zindex),
            border: Some(self.border),
            minimal: self.minimal,
            ..Default::default()
        };
        if !keep_position {
            c.relative = Some(self.relative);
            c.anchor = Some(self.anchor);
            c.row = Some(self.rect.row);
            c.col = Some(self.rect.col);
            if matches!(self.relative, Relative::Win(_)) {
                c.bufpos = self.bufpos;
            }
        }
        // A title lives on the top border: without one there is nothing to
        // show (and Neovim rejects it).
        if self.border != Border::None {
            match self.title.as_deref().filter(|t| !t.is_empty()) {
                Some(title) => {
                    c.title = Some(crate::nvim::render::single_line(title).into_owned());
                    c.title_pos = Some(self.title_pos);
                },
                // An absent title leaves the old one in place: clear it.
                None if update => c.title = Some(String::new()),
                None => {},
            }
        }
        c
    }
}

/// Everything needed to open a split window.
#[derive(Clone, Copy, Debug)]
pub struct SplitConfig {
    pub dir: SplitDir,
    /// Split relative to this window (current window if `None`).
    pub win: Option<Window>,
    /// Width (for left/right) or height (for above/below) in cells.
    pub size: Option<u32>,
    /// Whether the cursor enters the window on open.
    pub enter: bool,
    /// Use `style = "minimal"` (no numbers/signcolumn/etc).
    pub minimal: bool,
}

impl SplitConfig {
    pub fn new(dir: SplitDir) -> Self {
        Self { dir, win: None, size: None, enter: true, minimal: true }
    }

    pub fn to_config(&self) -> WinConfig {
        let mut c = WinConfig { split: Some(self.dir), win: self.win, minimal: self.minimal, ..Default::default() };
        if let Some(size) = self.size {
            match self.dir {
                SplitDir::Left | SplitDir::Right => c.width = Some(size),
                SplitDir::Above | SplitDir::Below => c.height = Some(size),
            }
        }
        c
    }
}

/// Open a float showing `buf`.
pub fn open_float(buf: Buffer, config: &FloatConfig) -> Result<Window> {
    Ok(Window::open(buf, config.enter, &config.to_config(false))?)
}

/// Open a split showing `buf`.
pub fn open_split(buf: Buffer, config: &SplitConfig) -> Result<Window> {
    Ok(Window::open(buf, config.enter, &config.to_config())?)
}

/// UI helpers for [`Window`].
pub trait WindowExt: Copy {
    /// Move/resize/restyle an open float. An unset title clears the one
    /// shown; a [`Relative::Cursor`] float keeps its position.
    fn reconfigure(self, config: &FloatConfig) -> Result<()>;

    /// Map the window's `Normal`/`FloatBorder`/`FloatTitle` to ab-nui's
    /// groups.
    fn apply_default_highlight(self) -> Result<()>;
}

impl WindowExt for Window {
    fn reconfigure(self, config: &FloatConfig) -> Result<()> {
        Ok(self.set_config(&config.to_config(true))?)
    }

    fn apply_default_highlight(self) -> Result<()> {
        use crate::theme::groups;
        let value = format!(
            "Normal:{n},NormalFloat:{n},FloatBorder:{b},FloatTitle:{t}",
            n = groups::NORMAL,
            b = groups::BORDER,
            t = groups::TITLE,
        );
        Ok(self.set_option("winhighlight", value)?)
    }
}
