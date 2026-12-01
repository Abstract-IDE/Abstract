//! Window handle (floats and splits), configuration, and operations, through
//! Neovim's C API (nvim-oxi).

use nvim_oxi::api::{
    self,
    types::{
        SplitDirection, WindowAnchor, WindowBorder, WindowConfig, WindowRelativeTo, WindowStyle, WindowTitle,
        WindowTitlePosition,
    },
};
use nvim_oxi::conversion::{FromObject, ToObject};

use crate::error::Result;
use crate::geometry::Rect;
use crate::nvim::buffer::Buffer;
use crate::nvim::oxi;

/// Border styles for a floating window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Border {
    None,
    Single,
    Double,
    #[default]
    Rounded,
    Solid,
    Shadow,
}

impl Border {
    fn to_oxi(self) -> WindowBorder {
        match self {
            Border::None => WindowBorder::None,
            Border::Single => WindowBorder::Single,
            Border::Double => WindowBorder::Double,
            Border::Rounded => WindowBorder::Rounded,
            Border::Solid => WindowBorder::Solid,
            Border::Shadow => WindowBorder::Shadow,
        }
    }

    /// The cells this border adds around a float's content, as
    /// `(columns, rows)`.
    pub fn frame(self) -> (u32, u32) {
        match self {
            Border::None => (0, 0),
            // Only the right and bottom edges are drawn.
            Border::Shadow => (1, 1),
            _ => (2, 2),
        }
    }
}

/// Where the title sits on the top border.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TitlePos {
    Left,
    #[default]
    Center,
    Right,
}

impl TitlePos {
    fn to_oxi(self) -> WindowTitlePosition {
        match self {
            TitlePos::Left => WindowTitlePosition::Left,
            TitlePos::Center => WindowTitlePosition::Center,
            TitlePos::Right => WindowTitlePosition::Right,
        }
    }
}

/// What a float's `row`/`col` are measured against.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Relative {
    /// The whole editor grid.
    #[default]
    Editor,
    /// Another window (its top-left corner) — lets a float anchor to a float.
    Win(Window),
    /// The cursor in the current window.
    ///
    /// Neovim pins such a float to the window it was opened from (it reports
    /// it as `relative = "win"` afterwards), so [`Window::set_config`] leaves
    /// the position of a cursor-relative float alone instead of re-measuring
    /// from whatever cursor is current then; only its size, border, title,
    /// etc. are updated.
    Cursor,
}

/// Which corner of the float sits at `(row, col)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Anchor {
    #[default]
    NW,
    NE,
    SW,
    SE,
}

impl Anchor {
    fn to_oxi(self) -> WindowAnchor {
        match self {
            Anchor::NW => WindowAnchor::NorthWest,
            Anchor::NE => WindowAnchor::NorthEast,
            Anchor::SW => WindowAnchor::SouthWest,
            Anchor::SE => WindowAnchor::SouthEast,
        }
    }
}

/// Everything needed to open a floating window over `rect`.
#[derive(Clone, Debug)]
pub struct FloatConfig {
    pub rect: Rect,
    pub relative: Relative,
    pub anchor: Anchor,
    /// Place the float relative to this (0-based) text position in the window's
    /// buffer. Only valid with [`Relative::Win`].
    pub bufpos: Option<(i64, i64)>,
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
            relative: Relative::default(),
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

    /// Build the `nvim_open_win` (`update = false`) or `nvim_win_set_config`
    /// (`update = true`) config.
    fn to_oxi(&self, update: bool) -> WindowConfig {
        let mut c = WindowConfig::builder();
        // Re-sending `relative = "cursor"` would measure from the CURRENT
        // window's cursor (once the float is focused, its own), so an update
        // keeps the position Neovim already resolved.
        let keep_position = update && self.relative == Relative::Cursor;
        if !keep_position {
            match self.relative {
                Relative::Editor => c.relative(WindowRelativeTo::Editor),
                Relative::Cursor => c.relative(WindowRelativeTo::Cursor),
                Relative::Win(win) => {
                    c.relative(WindowRelativeTo::Window(oxi::win(win.id())));
                    if let Some((row, col)) = self.bufpos {
                        c.bufpos(row.max(0) as usize, col.max(0) as usize);
                    }
                    &mut c
                },
            };
            c.anchor(self.anchor.to_oxi()).row(self.rect.row).col(self.rect.col);
        }
        c.width(self.rect.width).height(self.rect.height).focusable(self.focusable).zindex(self.zindex);
        c.border(self.border.to_oxi());
        if self.minimal {
            c.style(WindowStyle::Minimal);
        }
        // A title lives on the top border: without one there is nothing to
        // show (and Neovim rejects it).
        if self.border != Border::None {
            match self.title.as_deref().filter(|t| !t.is_empty()) {
                Some(title) => {
                    c.title(WindowTitle::SimpleString(crate::nvim::render::single_line(title).as_ref().into()));
                    c.title_pos(self.title_pos.to_oxi());
                },
                // An absent key leaves the old title in place: clear it.
                None if update => {
                    c.title(WindowTitle::SimpleString("".into()));
                },
                None => {},
            }
        }
        let mut config = c.build();
        // nvim-oxi always sends `mouse`; Neovim's own default is `focusable`.
        config.mouse = self.mouse.unwrap_or(self.focusable);
        config
    }
}

/// Which side of the reference window a split opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDir {
    Left,
    Right,
    Above,
    Below,
}

impl SplitDir {
    fn to_oxi(self) -> SplitDirection {
        match self {
            SplitDir::Left => SplitDirection::Left,
            SplitDir::Right => SplitDirection::Right,
            SplitDir::Above => SplitDirection::Above,
            SplitDir::Below => SplitDirection::Below,
        }
    }
}

/// Everything needed to open a split window (`nvim_open_win` with `split`;
/// requires Neovim ≥ 0.10).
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

    fn to_oxi(self) -> WindowConfig {
        let mut c = WindowConfig::builder();
        c.split(self.dir.to_oxi());
        if let Some(size) = self.size {
            match self.dir {
                SplitDir::Left | SplitDir::Right => c.width(size),
                SplitDir::Above | SplitDir::Below => c.height(size),
            };
        }
        if self.minimal {
            c.style(WindowStyle::Minimal);
        }
        let mut config = c.build();
        // The window to split: `win` alone (`relative` would make a float).
        config.win = self.win.map(|w| oxi::win(w.id()));
        config.mouse = true;
        config
    }
}

/// A window's live configuration, read back via `nvim_win_get_config`.
#[derive(Clone, Debug, Default)]
pub struct WinConfigInfo {
    /// `"editor"`, `"win"`, `"cursor"`, or `""` for non-floating windows.
    pub relative: String,
    pub anchor: String,
    pub row: f64,
    pub col: f64,
    pub width: i64,
    pub height: i64,
    pub zindex: Option<i64>,
    /// The reference window for `relative = "win"`.
    pub win: Option<i64>,
}

/// A Neovim window, identified by its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window(pub i64);

impl Window {
    /// Open a floating window showing `buf` with the given config.
    pub fn open_float(buf: Buffer, config: &FloatConfig) -> Result<Self> {
        let win = api::open_win(&oxi::buf(buf.id()), config.enter, &config.to_oxi(false))?;
        Ok(Window(win.handle() as i64))
    }

    /// The current window.
    pub fn current() -> Result<Self> {
        Ok(Window(api::get_current_win().handle() as i64))
    }

    /// Open a split window showing `buf` with the given config.
    pub fn open_split(buf: Buffer, config: &SplitConfig) -> Result<Self> {
        let win = api::open_win(&oxi::buf(buf.id()), config.enter, &config.to_oxi())?;
        Ok(Window(win.handle() as i64))
    }

    /// The raw window id.
    pub fn id(self) -> i64 {
        self.0
    }

    fn oxi(self) -> api::Window {
        oxi::win(self.0)
    }

    /// Read back the window's live configuration.
    pub fn config(self) -> Result<WinConfigInfo> {
        let c = self.oxi().get_config()?;
        let relative = match &c.relative {
            None => String::new(),
            Some(WindowRelativeTo::Editor) => "editor".into(),
            Some(WindowRelativeTo::Cursor) => "cursor".into(),
            Some(WindowRelativeTo::Mouse) => "mouse".into(),
            Some(WindowRelativeTo::Laststatus) => "laststatus".into(),
            Some(WindowRelativeTo::Tabline) => "tabline".into(),
            Some(WindowRelativeTo::Window(_)) => "win".into(),
            Some(_) => String::new(),
        };
        let anchor = match c.anchor {
            Some(WindowAnchor::NorthWest) => "NW",
            Some(WindowAnchor::NorthEast) => "NE",
            Some(WindowAnchor::SouthWest) => "SW",
            Some(WindowAnchor::SouthEast) => "SE",
            _ => "",
        };
        Ok(WinConfigInfo {
            relative,
            anchor: anchor.into(),
            row: c.row.unwrap_or(0.0),
            col: c.col.unwrap_or(0.0),
            width: c.width.unwrap_or(0) as i64,
            height: c.height.unwrap_or(0) as i64,
            zindex: c.zindex.map(i64::from),
            win: c.win.map(|w| w.handle() as i64),
        })
    }

    /// The window's width in cells.
    pub fn width(self) -> Result<i64> {
        Ok(self.oxi().get_width()? as i64)
    }

    /// The window's height in cells.
    pub fn height(self) -> Result<i64> {
        Ok(self.oxi().get_height()? as i64)
    }

    /// Set the window's width in cells.
    pub fn set_width(self, width: i64) -> Result<()> {
        Ok(self.oxi().set_width(width.max(0) as u32)?)
    }

    /// Set the window's height in cells.
    pub fn set_height(self, height: i64) -> Result<()> {
        Ok(self.oxi().set_height(height.max(0) as u32)?)
    }

    /// The buffer displayed in this window.
    pub fn buffer(self) -> Result<Buffer> {
        Ok(Buffer(self.oxi().get_buf()?.handle() as i64))
    }

    /// Read a window-local option.
    pub fn get_option<R: FromObject>(self, name: &str) -> Result<R> {
        Ok(api::get_option_value(name, &oxi::win_scope(self.0))?)
    }

    /// Whether the window still exists.
    pub fn is_valid(self) -> bool {
        self.oxi().is_valid()
    }

    /// Reposition/reconfigure an open float. An unset title clears the one
    /// shown; a [`Relative::Cursor`] float keeps its position.
    pub fn set_config(self, config: &FloatConfig) -> Result<()> {
        Ok(self.oxi().set_config(&config.to_oxi(true))?)
    }

    /// Set a window-local option (e.g. `"winhighlight"`, `"cursorline"`).
    pub fn set_option(self, name: &str, value: impl ToObject) -> Result<()> {
        Ok(api::set_option_value(name, value, &oxi::win_scope(self.0))?)
    }

    /// Map this window's `Normal`/`FloatBorder`/`FloatTitle` to ab-nui groups.
    pub fn apply_default_highlight(self) -> Result<()> {
        use crate::theme::groups;
        let value = format!(
            "Normal:{n},NormalFloat:{n},FloatBorder:{b},FloatTitle:{t}",
            n = groups::NORMAL,
            b = groups::BORDER,
            t = groups::TITLE,
        );
        self.set_option("winhighlight", value)
    }

    /// Move the cursor to `(row, col)` (1-based row, 0-based col).
    pub fn set_cursor(self, row: i64, col: i64) -> Result<()> {
        Ok(self.oxi().set_cursor(row.max(1) as usize, col.max(0) as usize)?)
    }

    /// Current cursor as `(row, col)`.
    pub fn cursor(self) -> Result<(i64, i64)> {
        let (row, col) = self.oxi().get_cursor()?;
        Ok((row as i64, col as i64))
    }

    /// Scroll back to the first line and column if the view moved (a mouse
    /// wheel, a touchpad swipe, `zl`, `<C-e>`…). Returns whether it moved.
    pub fn reset_view(self) -> Result<bool> {
        let info: Vec<nvim_oxi::Dictionary> = api::call_function("getwininfo", nvim_oxi::Array::from_iter([self.0]))?;
        let Some(t) = info.first() else { return Ok(false) };
        let int = |key: &str| t.get(key).and_then(|o| i64::try_from(o.clone()).ok());
        if int("topline").unwrap_or(1) == 1 && int("leftcol").unwrap_or(0) == 0 {
            return Ok(false);
        }
        let args = nvim_oxi::Array::from_iter([
            nvim_oxi::Object::from(self.0),
            nvim_oxi::Object::from("call winrestview({'topline': 1, 'leftcol': 0})"),
        ]);
        api::call_function::<_, nvim_oxi::Object>("win_execute", args)?;
        Ok(true)
    }

    /// Run `f` with this window current (`nvim_win_call`); nothing when the
    /// window is gone.
    fn in_window(self, f: impl FnOnce() -> nvim_oxi::Result<()> + 'static) -> Result<()> {
        if !self.is_valid() {
            return Ok(());
        }
        self.oxi().call::<_, _, ()>(move |()| f())?;
        Ok(())
    }

    /// Put the cursor on line `lnum` (clamped) and centre it; line 1 shows
    /// the top (first line and column).
    pub fn view_line(self, lnum: Option<usize>) -> Result<()> {
        let count = self.buffer()?.line_count()?.max(1) as usize;
        let target = lnum.unwrap_or(1).clamp(1, count);
        self.in_window(move || {
            api::get_current_win().set_cursor(target, 0)?;
            if lnum.is_some_and(|l| l > 1) {
                api::command("normal! zz")?;
            } else {
                api::command("call winrestview({'topline': 1, 'leftcol': 0})")?;
            }
            Ok(())
        })
    }

    /// Scroll the view by `delta` lines (negative: up), keeping the cursor
    /// in view.
    pub fn scroll_lines(self, delta: i64) -> Result<()> {
        self.in_window(move || {
            let last: i64 = api::call_function("line", nvim_oxi::Array::from_iter(["$"]))?;
            let mut view: nvim_oxi::Dictionary = api::call_function("winsaveview", nvim_oxi::Array::new())?;
            let int =
                |v: &nvim_oxi::Dictionary, k: &str| v.get(k).and_then(|o| i64::try_from(o.clone()).ok()).unwrap_or(1);
            let top = (int(&view, "topline") + delta).clamp(1, last.max(1));
            let lnum = int(&view, "lnum").max(top);
            view.insert("topline", top);
            view.insert("lnum", lnum);
            api::call_function::<_, nvim_oxi::Object>("winrestview", nvim_oxi::Array::from_iter([view]))?;
            Ok(())
        })
    }

    /// Scroll like the mouse wheel: `rows` down (negative: up), `cols` right
    /// (negative: left).
    pub fn scroll_wheel(self, rows: i64, cols: i64) -> Result<()> {
        self.in_window(move || {
            match rows {
                r if r > 0 => api::command(&format!("normal! {r}\x05"))?,
                r if r < 0 => api::command(&format!("normal! {}\x19", -r))?,
                _ => {},
            }
            match cols {
                c if c > 0 => api::command(&format!("normal! {c}zl"))?,
                c if c < 0 => api::command(&format!("normal! {}zh", -c))?,
                _ => {},
            }
            Ok(())
        })
    }

    /// The last line in view (1-based).
    pub fn bottom_line(self) -> Result<usize> {
        let l: i64 =
            api::call_function("line", nvim_oxi::Array::from_iter([nvim_oxi::Object::from("w$"), self.0.into()]))?;
        Ok(l.max(0) as usize)
    }

    /// Show `buf` in this window.
    pub fn set_buffer(self, buf: Buffer) -> Result<()> {
        Ok(self.oxi().set_buf(&oxi::buf(buf.id()))?)
    }

    /// Make this the current window.
    pub fn focus(self) -> Result<()> {
        Ok(api::set_current_win(&self.oxi())?)
    }

    /// Close the window (`force = true`).
    pub fn close(self) -> Result<()> {
        Ok(self.oxi().close(true)?)
    }
}
