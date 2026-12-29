//! Windows: [`Window`] is neovim-rs's handle (one type across Abstract).
//! [`FloatConfig`] / [`SplitConfig`] describe UI windows in layout terms
//! (a [`Rect`]) and become neovim-rs [`WinConfig`]s; [`WindowExt`] opens and
//! styles them.

pub use wl_nvim::window::{Anchor, Border, Relative, SplitDir, TitlePos, WinConfig, Window};

use crate::error::Result;
use crate::geometry::Rect;
use crate::nvim::buffer::Buffer;
use crate::nvim::extmark::Chunk;
use crate::text::Line;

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
    pub title: Option<Line>,
    pub title_pos: TitlePos,
    /// Text on the bottom border.
    pub footer: Option<Line>,
    pub footer_pos: TitlePos,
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
            footer: None,
            footer_pos: TitlePos::default(),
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
            match self.title.as_ref().filter(|t| t.width() > 0) {
                Some(title) => {
                    c.title = Some(border_text(title));
                    c.title_pos = Some(self.title_pos);
                },
                // An absent title leaves the old one in place: clear it.
                None if update => c.title = Some(Vec::new()),
                None => {},
            }
            match self.footer.as_ref().filter(|t| t.width() > 0) {
                Some(footer) => {
                    c.footer = Some(border_text(footer));
                    c.footer_pos = Some(self.footer_pos);
                },
                None if update => c.footer = Some(Vec::new()),
                None => {},
            }
        }
        c
    }
}

fn border_text(line: &Line) -> Vec<Chunk> {
    line.spans
        .iter()
        .map(|s| Chunk::new(crate::nvim::render::single_line(&s.text), s.hl.clone()))
        .collect()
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

/// Window options a popup asks for, set for the buffer it shows only (like
/// `:setlocal`, so a window it borrows gets its own values back for what it
/// shows next). A field left `None` is never touched: ab-nui sets nothing
/// it isn't asked to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowOptions {
    pub number: Option<bool>,
    pub relativenumber: Option<bool>,
    pub cursorline: Option<bool>,
    pub cursorcolumn: Option<bool>,
    pub wrap: Option<bool>,
    pub list: Option<bool>,
    pub spell: Option<bool>,
    pub foldenable: Option<bool>,
    pub signcolumn: Option<&'static str>,
    pub foldcolumn: Option<&'static str>,
    pub statuscolumn: Option<&'static str>,
    pub colorcolumn: Option<&'static str>,
    pub winbar: Option<&'static str>,
    pub sidescrolloff: Option<i64>,
    /// Keep the window's width when others are resized (`<C-w>=`).
    pub winfixwidth: Option<bool>,
    /// Keep the window's height when others are resized.
    pub winfixheight: Option<bool>,
    /// Where the cursor may go past the text (`"all"`: anywhere, so the
    /// window can scroll sideways past short lines).
    pub virtualedit: Option<&'static str>,
    /// How concealed text shows (`2`: hidden, unless it has a replacement).
    pub conceallevel: Option<i64>,
}

impl WindowOptions {
    /// Nothing around the text: no line numbers, signs, folds, cursor line or
    /// column, list characters, spell marks, color column or winbar.
    pub const fn bare() -> Self {
        Self {
            number: Some(false),
            relativenumber: Some(false),
            cursorline: Some(false),
            cursorcolumn: Some(false),
            wrap: None,
            list: Some(false),
            spell: Some(false),
            foldenable: None,
            signcolumn: Some("no"),
            foldcolumn: Some("0"),
            statuscolumn: Some(""),
            colorcolumn: Some(""),
            winbar: Some(""),
            sidescrolloff: None,
            winfixwidth: None,
            winfixheight: None,
            virtualedit: None,
            conceallevel: None,
        }
    }

    /// Set what is asked for on `win`, for the buffer it shows.
    pub fn apply(&self, win: Window) -> Result<()> {
        let flags = [
            ("number", self.number),
            ("relativenumber", self.relativenumber),
            ("cursorline", self.cursorline),
            ("cursorcolumn", self.cursorcolumn),
            ("wrap", self.wrap),
            ("list", self.list),
            ("spell", self.spell),
            ("foldenable", self.foldenable),
            ("winfixwidth", self.winfixwidth),
            ("winfixheight", self.winfixheight),
        ];
        for (name, value) in flags {
            if let Some(v) = value {
                win.set_local_option(name, v)?;
            }
        }
        let strings = [
            ("signcolumn", self.signcolumn),
            ("foldcolumn", self.foldcolumn),
            ("statuscolumn", self.statuscolumn),
            ("colorcolumn", self.colorcolumn),
            ("winbar", self.winbar),
            ("virtualedit", self.virtualedit),
        ];
        for (name, value) in strings {
            if let Some(v) = value {
                win.set_local_option(name, v)?;
            }
        }
        if let Some(n) = self.sidescrolloff {
            win.set_local_option("sidescrolloff", n)?;
        }
        if let Some(n) = self.conceallevel {
            win.set_local_option("conceallevel", n)?;
        }
        Ok(())
    }
}
