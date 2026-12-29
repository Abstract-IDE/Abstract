//! Windows: handles, opening (floats and splits), configuration, view.

use nvim_oxi::api::{
    self,
    types::{
        SplitDirection, WindowAnchor, WindowBorder, WindowConfig, WindowRelativeTo, WindowStyle, WindowTitle,
        WindowTitlePosition,
    },
};

use crate::backend::{self, CbError, Obj};
use crate::error::Result;
use crate::extmark::Chunk;
use crate::option::{self, Scope};
use crate::value::{Dict, FromValue, IntoValue};
use crate::{Buffer, TabPage, vimscript};

/// A window, by handle. `Copy` and free to pass around: it is the handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Window(i32);

// -----------------------------------------------------------------------------
// Configuration
// -----------------------------------------------------------------------------

/// What a float's `row`/`col` are measured from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relative {
    Editor,
    /// Another window's top-left corner (or text position, with `bufpos`).
    Win(Window),
    Cursor,
    Mouse,
    /// The statusline (or last row).
    Laststatus,
    /// The tabline (or first row).
    Tabline,
}

/// Which corner of a float sits at `(row, col)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Anchor {
    #[default]
    NW,
    NE,
    SW,
    SE,
}

/// A float's border.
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
    /// The cells this border adds around a float's content: `(columns, rows)`.
    pub fn frame(self) -> (u32, u32) {
        match self {
            Border::None => (0, 0),
            // Only the right and bottom edges are drawn.
            Border::Shadow => (1, 1),
            _ => (2, 2),
        }
    }
}

/// Where a title (or footer) sits on the border.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TitlePos {
    Left,
    #[default]
    Center,
    Right,
}

/// Which side of the reference window a split opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDir {
    Left,
    Right,
    Above,
    Below,
}

/// A window's configuration (`nvim_open_win` / `nvim_win_set_config` /
/// `nvim_win_get_config`). Unset fields are not sent: on
/// [`Window::set_config`] they keep their current value — except that
/// Neovim wants `row` and `col` whenever `relative` is set.
///
/// Read back, a cursor-relative float reports [`Relative::Win`] (Neovim
/// pins it to the window it was opened from).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WinConfig {
    /// A float, measured from this. `None` (with `split`): a split.
    pub relative: Option<Relative>,
    pub anchor: Option<Anchor>,
    pub row: Option<f64>,
    pub col: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// With [`Relative::Win`]: place at this (0-based) text position.
    pub bufpos: Option<(usize, usize)>,
    /// A split, on this side of `win` (or the current window).
    pub split: Option<SplitDir>,
    /// The window a split is made from.
    pub win: Option<Window>,
    pub focusable: Option<bool>,
    /// Whether mouse events stop at the window. Unset: as `focusable`
    /// (Neovim's own default).
    pub mouse: Option<bool>,
    pub zindex: Option<u32>,
    /// `style = "minimal"`: no numbers, sign column, ... .
    pub minimal: bool,
    pub border: Option<Border>,
    /// The title on the top border; an empty one clears it.
    pub title: Option<Vec<Chunk>>,
    pub title_pos: Option<TitlePos>,
    /// The text on the bottom border, likewise.
    pub footer: Option<Vec<Chunk>>,
    pub footer_pos: Option<TitlePos>,
    pub hide: Option<bool>,
    pub fixed: Option<bool>,
    /// Fire no buffer events (`BufEnter`, ...) when opening.
    pub noautocmd: bool,
}

impl WinConfig {
    /// Whether this is a float.
    pub fn is_float(&self) -> bool {
        self.relative.is_some()
    }

    fn to_backend(&self) -> WindowConfig {
        let mut c = WindowConfig::builder();
        if let Some(rel) = self.relative {
            c.relative(match rel {
                Relative::Editor => WindowRelativeTo::Editor,
                Relative::Win(w) => WindowRelativeTo::Window(backend::win(w)),
                Relative::Cursor => WindowRelativeTo::Cursor,
                Relative::Mouse => WindowRelativeTo::Mouse,
                Relative::Laststatus => WindowRelativeTo::Laststatus,
                Relative::Tabline => WindowRelativeTo::Tabline,
            });
        }
        if let Some(a) = self.anchor {
            c.anchor(match a {
                Anchor::NW => WindowAnchor::NorthWest,
                Anchor::NE => WindowAnchor::NorthEast,
                Anchor::SW => WindowAnchor::SouthWest,
                Anchor::SE => WindowAnchor::SouthEast,
            });
        }
        if let Some(r) = self.row {
            c.row(r);
        }
        if let Some(col) = self.col {
            c.col(col);
        }
        if let Some(w) = self.width {
            c.width(w);
        }
        if let Some(h) = self.height {
            c.height(h);
        }
        if let Some((line, col)) = self.bufpos {
            c.bufpos(line, col);
        }
        if let Some(dir) = self.split {
            c.split(match dir {
                SplitDir::Left => SplitDirection::Left,
                SplitDir::Right => SplitDirection::Right,
                SplitDir::Above => SplitDirection::Above,
                SplitDir::Below => SplitDirection::Below,
            });
        }
        if let Some(f) = self.focusable {
            c.focusable(f);
        }
        if let Some(z) = self.zindex {
            c.zindex(z);
        }
        if self.minimal {
            c.style(WindowStyle::Minimal);
        }
        if let Some(b) = self.border {
            c.border(match b {
                Border::None => WindowBorder::None,
                Border::Single => WindowBorder::Single,
                Border::Double => WindowBorder::Double,
                Border::Rounded => WindowBorder::Rounded,
                Border::Solid => WindowBorder::Solid,
                Border::Shadow => WindowBorder::Shadow,
            });
        }
        let pos = |p: TitlePos| match p {
            TitlePos::Left => WindowTitlePosition::Left,
            TitlePos::Center => WindowTitlePosition::Center,
            TitlePos::Right => WindowTitlePosition::Right,
        };
        if let Some(t) = &self.title {
            c.title(border_text(t));
        }
        if let Some(p) = self.title_pos {
            c.title_pos(pos(p));
        }
        if let Some(t) = &self.footer {
            c.footer(border_text(t));
        }
        if let Some(p) = self.footer_pos {
            c.footer_pos(pos(p));
        }
        if let Some(h) = self.hide {
            c.hide(h);
        }
        if let Some(f) = self.fixed {
            c.fixed(f);
        }
        if self.noautocmd {
            c.noautocmd(true);
        }
        let mut config = c.build();
        if self.split.is_some() {
            config.win = self.win.map(backend::win);
        }
        // nvim-oxi always sends `mouse`.
        config.mouse = self.mouse.or(self.focusable).unwrap_or(true);
        config
    }

    fn from_backend(c: WindowConfig) -> Self {
        let pos = |p: WindowTitlePosition| match p {
            WindowTitlePosition::Left => TitlePos::Left,
            WindowTitlePosition::Center => TitlePos::Center,
            WindowTitlePosition::Right => TitlePos::Right,
        };
        let text = |t: WindowTitle| match t {
            WindowTitle::SimpleString(s) => vec![Chunk::from(&*s.to_string_lossy())],
            WindowTitle::ListOfText(chunks) => chunks
                .into_iter()
                .map(|(t, hl)| Chunk::new(t.to_string_lossy(), hl.map(|h| h.to_string_lossy().into_owned())))
                .collect(),
        };
        Self {
            relative: c.relative.and_then(|r| match r {
                WindowRelativeTo::Editor => Some(Relative::Editor),
                WindowRelativeTo::Window(w) => Some(Relative::Win(backend::from_win(&w))),
                WindowRelativeTo::Cursor => Some(Relative::Cursor),
                WindowRelativeTo::Mouse => Some(Relative::Mouse),
                WindowRelativeTo::Laststatus => Some(Relative::Laststatus),
                WindowRelativeTo::Tabline => Some(Relative::Tabline),
                _ => None,
            }),
            anchor: c.anchor.and_then(|a| match a {
                WindowAnchor::NorthWest => Some(Anchor::NW),
                WindowAnchor::NorthEast => Some(Anchor::NE),
                WindowAnchor::SouthWest => Some(Anchor::SW),
                WindowAnchor::SouthEast => Some(Anchor::SE),
                _ => None,
            }),
            row: c.row,
            col: c.col,
            width: c.width,
            height: c.height,
            bufpos: c.bufpos,
            split: c.split.map(|s| match s {
                SplitDirection::Left => SplitDir::Left,
                SplitDirection::Right => SplitDir::Right,
                SplitDirection::Above => SplitDir::Above,
                SplitDirection::Below => SplitDir::Below,
            }),
            win: c.win.as_ref().map(backend::from_win),
            focusable: c.focusable,
            mouse: Some(c.mouse),
            zindex: c.zindex,
            minimal: c.style.is_some(),
            border: c.border.and_then(border_from_backend),
            title: c.title.map(text),
            title_pos: c.title_pos.map(pos),
            footer: c.footer.map(text),
            footer_pos: c.footer_pos.map(pos),
            hide: c.hide,
            fixed: c.fixed,
            noautocmd: false,
        }
    }
}

/// A title: plain, for the border's own highlighting, unless some of it has
/// one.
fn border_text(chunks: &[Chunk]) -> WindowTitle {
    if chunks.iter().all(|c| c.hl.is_none()) {
        return WindowTitle::SimpleString(chunks.iter().map(|c| c.text.as_str()).collect::<String>().as_str().into());
    }
    WindowTitle::ListOfText(chunks.iter().map(|c| (c.text.as_str().into(), c.hl.as_deref().map(Into::into))).collect())
}

/// A border as Neovim reports it: a preset by name, or (what
/// `nvim_win_get_config` gives back even for presets) its eight characters,
/// top-left clockwise.
fn border_from_backend(b: WindowBorder) -> Option<Border> {
    use nvim_oxi::api::types::WindowBorderChar as C;
    let ch = |c: &C| match c {
        C::Char(c) | C::CharAndHlGroup(c, _) => *c,
        _ => None,
    };
    let chars: Vec<Option<char>> = match &b {
        WindowBorder::None => return Some(Border::None),
        WindowBorder::Single => return Some(Border::Single),
        WindowBorder::Double => return Some(Border::Double),
        WindowBorder::Rounded => return Some(Border::Rounded),
        WindowBorder::Solid => return Some(Border::Solid),
        WindowBorder::Shadow => return Some(Border::Shadow),
        WindowBorder::Anal(a, b, c, d, e, f, g, h) => [a, b, c, d, e, f, g, h].into_iter().map(ch).collect(),
        _ => return None,
    };
    let is = |preset: &str| chars.iter().copied().eq(preset.chars().map(Some));
    if chars.iter().all(Option::is_none) {
        Some(Border::None)
    } else if is("┌─┐│┘─└│") {
        Some(Border::Single)
    } else if is("╔═╗║╝═╚║") {
        Some(Border::Double)
    } else if is("╭─╮│╯─╰│") {
        Some(Border::Rounded)
    } else if is("        ") {
        Some(Border::Solid)
    } else if chars[..2].iter().all(Option::is_none)
        && chars[7].is_none()
        && chars[2..7].iter().all(|c| *c == Some(' '))
    {
        Some(Border::Shadow)
    } else {
        None
    }
}

// -----------------------------------------------------------------------------
// Window
// -----------------------------------------------------------------------------

impl Window {
    /// The window with Neovim's handle `id`.
    pub const fn from_id(id: i64) -> Self {
        Window(id as i32)
    }

    pub(crate) const fn from_raw(raw: i32) -> Self {
        Window(raw)
    }

    pub(crate) const fn raw(self) -> i32 {
        self.0
    }

    /// The handle, as Neovim's API passes it.
    pub const fn id(self) -> i64 {
        self.0 as i64
    }

    /// The current window.
    pub fn current() -> Self {
        backend::from_win(&api::get_current_win())
    }

    /// Every window, on every tab page.
    pub fn list() -> Vec<Self> {
        api::list_wins().map(|w| backend::from_win(&w)).collect()
    }

    /// Open a window on `buf` (a float, or a split with `config.split`);
    /// `enter` makes it current.
    pub fn open(buf: Buffer, enter: bool, config: &WinConfig) -> Result<Self> {
        Ok(backend::from_win(&api::open_win(&backend::buf(buf), enter, &config.to_backend())?))
    }

    pub fn is_valid(self) -> bool {
        backend::win(self).is_valid()
    }

    /// Make this the current window.
    pub fn focus(self) -> Result<()> {
        Ok(api::set_current_win(&backend::win(self))?)
    }

    /// Close the window; `force` even when its buffer would be abandoned.
    pub fn close(self, force: bool) -> Result<()> {
        Ok(backend::win(self).close(force)?)
    }

    /// Close the window, hiding its buffer.
    pub fn hide(self) -> Result<()> {
        Ok(backend::win(self).hide()?)
    }

    pub fn buffer(self) -> Result<Buffer> {
        Ok(backend::from_buf(&backend::win(self).get_buf()?))
    }

    /// Show `buf` in this window.
    pub fn set_buffer(self, buf: Buffer) -> Result<()> {
        Ok(backend::win(self).set_buf(&backend::buf(buf))?)
    }

    pub fn tabpage(self) -> Result<TabPage> {
        Ok(backend::from_tab(&backend::win(self).get_tabpage()?))
    }

    pub fn width(self) -> Result<u32> {
        Ok(backend::win(self).get_width()?)
    }

    pub fn height(self) -> Result<u32> {
        Ok(backend::win(self).get_height()?)
    }

    pub fn set_width(self, width: u32) -> Result<()> {
        Ok(backend::win(self).set_width(width)?)
    }

    pub fn set_height(self, height: u32) -> Result<()> {
        Ok(backend::win(self).set_height(height)?)
    }

    /// The cursor as `(row, col)`: 1-based row, 0-based byte column.
    pub fn cursor(self) -> Result<(usize, usize)> {
        Ok(backend::win(self).get_cursor()?)
    }

    /// Move the cursor to `(row, col)`: 1-based row, 0-based byte column.
    pub fn set_cursor(self, row: usize, col: usize) -> Result<()> {
        Ok(backend::win(self).set_cursor(row, col)?)
    }

    /// The window's top-left on the screen, 0-based `(row, col)`.
    pub fn position(self) -> Result<(usize, usize)> {
        Ok(backend::win(self).get_position()?)
    }

    pub fn config(self) -> Result<WinConfig> {
        Ok(WinConfig::from_backend(backend::win(self).get_config()?))
    }

    /// Reconfigure the window; unset fields keep their value.
    pub fn set_config(self, config: &WinConfig) -> Result<()> {
        Ok(backend::win(self).set_config(&config.to_backend())?)
    }

    /// Whether this is a float.
    pub fn is_float(self) -> bool {
        self.config().is_ok_and(|c| c.is_float())
    }

    /// A window-local option.
    pub fn option<T: FromValue>(self, name: &str) -> Result<T> {
        option::get_in(name, Scope::Window(self))
    }

    /// Like `:set`: also the value the window keeps for what it shows next.
    pub fn set_option(self, name: &str, value: impl IntoValue) -> Result<()> {
        option::set_in(name, value, Scope::Window(self))
    }

    /// Like `:setlocal`: for the buffer the window shows now only.
    pub fn set_local_option(self, name: &str, value: impl IntoValue) -> Result<()> {
        option::set_local(name, value, self)
    }

    /// A window variable (`w:name`).
    pub fn var<T: FromValue>(self, name: &str) -> Result<T> {
        let v: Obj = backend::win(self).get_var(name)?;
        T::from_value(backend::from_object(v.0))
    }

    pub fn set_var(self, name: &str, value: impl IntoValue) -> Result<()> {
        Ok(backend::win(self).set_var(name, Obj(backend::to_object(value.into_value())))?)
    }

    /// Run `f` with this window current (`nvim_win_call`); nothing when the
    /// window is gone.
    pub fn call(self, f: impl FnOnce() -> Result<()> + 'static) -> Result<()> {
        if !self.is_valid() {
            return Ok(());
        }
        let out = std::rc::Rc::new(std::cell::RefCell::new(Ok(())));
        let slot = out.clone();
        backend::win(self).call::<_, _, ()>(move |()| {
            *slot.borrow_mut() = f();
            Ok::<_, CbError>(())
        })?;
        std::rc::Rc::try_unwrap(out).map_or(Ok(()), |r| r.into_inner())
    }

    // -------------------------------------------------------------------------
    // View
    // -------------------------------------------------------------------------

    /// The first and last lines in view (1-based).
    pub fn visible_lines(self) -> Result<(usize, usize)> {
        let top: usize = vimscript::call("line", ("w0", self.id()))?;
        let bottom: usize = vimscript::call("line", ("w$", self.id()))?;
        Ok((top, bottom))
    }

    /// The screen lines its whole text takes: wrapped lines, virtual ones and
    /// all, without folded and concealed ones (`nvim_win_text_height`).
    pub fn text_height(self) -> Result<usize> {
        // Through Lua: nvim-oxi doesn't have it.
        let api: mlua::Table = crate::lua::vim()?.get("api")?;
        let height: mlua::Table = api
            .get::<mlua::Function>("nvim_win_text_height")?
            .call((self.id(), crate::lua::lua().create_table()?))?;
        Ok(height.get("all")?)
    }

    /// Put the cursor on line `lnum` (clamped) and centre it; `None` or line
    /// 1 shows the top (first line and column).
    pub fn view_line(self, lnum: Option<usize>) -> Result<()> {
        let count = self.buffer()?.line_count()?.max(1);
        let target = lnum.unwrap_or(1).clamp(1, count);
        self.call(move || {
            Window::current().set_cursor(target, 0)?;
            if lnum.is_some_and(|l| l > 1) {
                vimscript::command("normal! zz")
            } else {
                vimscript::command("call winrestview({'topline': 1, 'leftcol': 0})")
            }
        })
    }

    /// Scroll the view by `delta` lines (negative: up), keeping the cursor in
    /// view.
    pub fn scroll_lines(self, delta: i64) -> Result<()> {
        self.call(move || {
            let last: i64 = vimscript::call("line", ("$",))?;
            let mut view: Dict = vimscript::call("winsaveview", ())?;
            let top = (view.get_as::<i64>("topline").unwrap_or(1) + delta).clamp(1, last.max(1));
            let lnum = view.get_as::<i64>("lnum").unwrap_or(1).max(top);
            view.insert("topline", top);
            view.insert("lnum", lnum);
            vimscript::call::<()>("winrestview", (view,))
        })
    }

    /// Scroll like the mouse wheel: `rows` down (negative: up), `cols` right
    /// (negative: left).
    pub fn scroll_wheel(self, rows: i64, cols: i64) -> Result<()> {
        self.call(move || {
            match rows {
                r if r > 0 => vimscript::command(&format!("normal! {r}\x05"))?,
                r if r < 0 => vimscript::command(&format!("normal! {}\x19", -r))?,
                _ => {},
            }
            match cols {
                c if c > 0 => vimscript::command(&format!("normal! {c}zl"))?,
                c if c < 0 => vimscript::command(&format!("normal! {}zh", -c))?,
                _ => {},
            }
            Ok(())
        })
    }

    /// Scroll back to the first line and column if the view moved. Returns
    /// whether it moved. The cursor stays where it is when that is in view
    /// from the top; otherwise it moves to the nearest place that is (Neovim
    /// would scroll back to it).
    pub fn reset_view(self) -> Result<bool> {
        let info: Vec<Dict> = vimscript::call("getwininfo", (self.id(),))?;
        let Some(d) = info.first() else { return Ok(false) };
        if d.get_as::<i64>("topline").unwrap_or(1) == 1 && d.get_as::<i64>("leftcol").unwrap_or(0) == 0 {
            return Ok(false);
        }
        let (row, col) = self.cursor()?;
        let height = self.height()?.max(1) as usize;
        let width = d.get_as::<usize>("width").unwrap_or(1).saturating_sub(d.get_as::<usize>("textoff").unwrap_or(0));
        let (lnum, col) = (row.min(height), col.min(width.saturating_sub(1)));
        let view = format!("call winrestview({{'topline': 1, 'leftcol': 0, 'lnum': {lnum}, 'col': {col}}})");
        vimscript::call::<()>("win_execute", (self.id(), view))?;
        Ok(true)
    }

    /// Redraw rows `from..=to` (0-based) of the window, in the next redraw:
    /// for decorations drawn while redrawing (a [`DecorationProvider`]) that
    /// changed while the text did not. Lua-only (`nvim__redraw`).
    ///
    /// [`DecorationProvider`]: crate::DecorationProvider
    pub fn redraw_lines(self, from: usize, to: usize) -> Result<()> {
        if !self.is_valid() {
            return Ok(());
        }
        let l = crate::lua::lua();
        let opts = l.create_table()?;
        opts.set("win", self.id())?;
        opts.set("range", [from as i64, to as i64 + 1])?;
        opts.set("valid", true)?;
        opts.set("flush", false)?;
        let api: mlua::Table = crate::lua::vim()?.get("api")?;
        api.get::<mlua::Function>("nvim__redraw")?.call::<()>(opts)?;
        Ok(())
    }

    /// The window's top-left screen cell, 1-based `(row, col)`, as
    /// `win_screenpos()` reports it.
    pub fn screen_pos(self) -> Result<(i64, i64)> {
        vimscript::call("win_screenpos", (self.id(),))
    }

    /// The editor cell, 0-based `(row, col)`, that shows the character at
    /// `(row, col)` of the window's buffer (1-based row, 0-based byte column,
    /// as [`cursor`](Self::cursor)). `None` when it is out of view.
    pub fn cell_of(self, row: usize, col: usize) -> Result<Option<(u32, u32)>> {
        let at: crate::Dict = vimscript::call("screenpos", (self.id(), row as i64, col as i64 + 1))?;
        // 1-based; 0 when it isn't on the screen.
        let cell = |key: &str| u32::try_from(at.get_as::<i64>(key)?).ok()?.checked_sub(1);
        Ok(cell("row").zip(cell("col")))
    }
}
