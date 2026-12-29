//! `Popup` — the foundational widget: a scratch buffer shown in a floating
//! window, with reactive content and Rust keymaps. Every other widget builds
//! on it.
//!
//! ## Lifetime
//!
//! * [`Popup::open`] shows the window; [`Popup::hide`] closes the window but
//!   keeps everything else (buffer, content, effects, keymaps), so `open`
//!   brings it back intact. Closing the window some other way (`:q`,
//!   `<C-w>c`, another plugin) is a hide too.
//! * [`Popup::close`] is the final teardown: effects disposed, autocmds
//!   deleted, window closed and the popup's own buffer deleted (a buffer
//!   handed in with [`Popup::with_buffer`] is never deleted). A closed popup
//!   cannot be opened again.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::error::{Error, Result};
use crate::geometry::{Bounds, Dim, Position, Rect, Size};
use crate::nvim::{
    self, Border, Buffer, BufferExt, FloatConfig, KeymapOpts, Namespace, Renderer, Row, TitlePos, Window, WindowExt,
    WindowOptions,
};
use crate::reactive::{EffectHandle, effect};
use crate::text::{Line, display_width};
use crate::widget::backdrop::Backdrop;

/// What kind of window hosts the popup's buffer.
#[derive(Clone, Copy, Debug, Default)]
pub enum Host {
    /// A floating window (the default).
    #[default]
    Float,
    /// A split window (`size`/`position`/`border` options are ignored).
    Split(nvim::SplitConfig),
    /// An existing window, which shows the popup's buffer in place of its
    /// own (a start screen in the editor's window). `size`/`position`/
    /// `border`/`minimal` are ignored; how the window should look for the
    /// popup's buffer goes in [`PopupOptions::window`]. Hiding shows an empty
    /// buffer there instead; the window itself never closes. Showing
    /// something else in the window (`:edit`) closes the popup, as `:q`
    /// closes a float.
    Window(Window),
}

/// Declarative configuration for a [`Popup`].
#[derive(Clone, Debug)]
pub struct PopupOptions {
    /// Float or split (floats honor `size`/`position`/`border`/`zindex`).
    pub host: Host,
    pub size: Size,
    pub position: Position,
    /// What `size` and `position` are relative to (floats).
    pub bounds: Bounds,
    pub border: Border,
    /// The title on the top border (floats with a border). Text without a
    /// highlight group takes the title's.
    pub title: Option<Line>,
    pub title_pos: TitlePos,
    /// Text on the bottom border (floats with a border).
    pub footer: Option<Line>,
    pub footer_pos: TitlePos,
    pub focusable: bool,
    pub enter: bool,
    /// Display only: the user cannot edit the text (help, details, lists),
    /// while the popup's own painting still works. Not for a buffer handed in
    /// with [`Popup::with_buffer`], whose options are the caller's.
    pub locked: bool,
    pub zindex: u32,
    pub minimal: bool,
    /// Whether mouse clicks and scrolls stop at the window; `None` keeps
    /// Neovim's default (only when focusable). A non-focusable float with
    /// `Some(true)` still catches the mouse.
    pub mouse: Option<bool>,
    /// [`Popup::close`] automatically when the cursor leaves the popup's
    /// window (`WinLeave`).
    pub close_on_leave: bool,
    /// Fade the editor behind the float while it is open (floats).
    pub backdrop: Option<Backdrop>,
    /// Window options to set (for the popup's buffer only); nothing else is
    /// set on the window.
    pub window: WindowOptions,
    /// Open above every float of ab-nui's on screen (raising `zindex` as
    /// needed). Its backdrop stays at its own layer, below those floats: it
    /// fades the editor, not them. Other plugins' overlays (notifications…)
    /// keep their own layers.
    pub on_top: bool,
    /// Highlight the buffer's text as this treesitter language (`"markdown"`),
    /// without giving the buffer a filetype (no ftplugin, nothing attaches).
    pub syntax: Option<String>,
}

impl Default for PopupOptions {
    fn default() -> Self {
        Self {
            host: Host::Float,
            size: Size::ratio(0.5, 0.4),
            position: Position::Center,
            bounds: Bounds::Editor,
            border: Border::Rounded,
            title: None,
            title_pos: TitlePos::Center,
            footer: None,
            footer_pos: TitlePos::Right,
            focusable: true,
            enter: true,
            locked: false,
            zindex: 50,
            minimal: true,
            mouse: None,
            close_on_leave: false,
            backdrop: None,
            on_top: false,
            window: WindowOptions::default(),
            syntax: None,
        }
    }
}

/// See [`Popup::set_on_dismiss`].
type DismissHook = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// A floating popup window over a managed scratch buffer.
///
/// Cloning a `Popup` yields another handle to the *same* window/buffer (the
/// window handle is shared), so it is cheap to pass into callbacks.
#[derive(Clone)]
pub struct Popup {
    buf: Buffer,
    ns: Namespace,
    /// Paints into `buf`, remembering the last frame so repaints only send
    /// what changed.
    renderer: Rc<Renderer>,
    win: Rc<RefCell<Option<Window>>>,
    /// Reactive effects owned by this popup, disposed on [`Popup::close`].
    effects: Rc<RefCell<Vec<EffectHandle>>>,
    /// The per-instance autocmd group, deleted on [`Popup::close`].
    group: Rc<Cell<Option<nvim::Augroup>>>,
    /// Whether the per-instance autocmds (`VimResized` relayout and, with
    /// `close_on_leave`, `WinLeave`) are installed. Once per group lifetime,
    /// however often the popup is re-opened.
    hooks_installed: Rc<Cell<bool>>,
    /// What to do, instead of the default, when the window is closed or (with
    /// `close_on_leave`) left by anything but this popup. Run on the next
    /// tick, outside the autocmd. See [`Popup::set_on_dismiss`].
    on_dismiss: DismissHook,
    /// Shared (all clones see updates — e.g. [`Popup::set_position`]).
    opts: Rc<RefCell<PopupOptions>>,
    /// `false` for a popup made by [`Popup::with_buffer`]: the buffer belongs
    /// to the caller, so the popup leaves its options alone.
    owns_buffer: bool,
    /// The content's (width, height) in cells: what [`Dim::Fit`] sizes take.
    ///
    /// [`Dim::Fit`]: crate::geometry::Dim::Fit
    content: Rc<Cell<(u32, u32)>>,
    /// Blank cells such a size leaves after the longest line.
    fit_margin: Rc<Cell<u32>>,
    /// The [`PopupOptions::backdrop`] layer, made on first open.
    backdrop: Rc<RefCell<Option<Popup>>>,
    /// The `zindex` asked for (before any [`PopupOptions::on_top`] raise):
    /// where the backdrop goes.
    base_zindex: u32,
}

impl Popup {
    /// Create a popup (buffer + namespace) without opening the window yet.
    /// The buffer lives until [`Popup::close`] (`bufhidden = "hide"`).
    pub fn new(opts: PopupOptions) -> Result<Self> {
        let buf = Buffer::scratch()?;
        buf.set_option("bufhidden", "hide")?;
        if let Some(lang) = &opts.syntax {
            // No parser for the language: plain text.
            let _ = crate::lua::vim_fn("treesitter.start").and_then(|f| Ok(f.call::<()>((buf.id(), lang.as_str()))?));
        }
        if opts.locked {
            buf.lock()?;
        }
        Self::build(buf, opts, true)
    }

    /// Create a popup that shows a buffer the caller already has (a terminal,
    /// a file, another plugin's buffer) instead of a scratch buffer of its own.
    ///
    /// The popup only manages the window: it does not touch the buffer's
    /// options (`bufhidden` included), and closing the popup never deletes
    /// the buffer. Don't paint into it with
    /// [`Popup::set_content`] unless that is really what you want.
    pub fn with_buffer(buf: Buffer, opts: PopupOptions) -> Result<Self> {
        if !buf.is_valid() {
            return Err(Error::invalid(format!("buffer {} is not valid", buf.id())));
        }
        Self::build(buf, opts, false)
    }

    fn build(buf: Buffer, opts: PopupOptions, owns_buffer: bool) -> Result<Self> {
        let ns = Namespace::create("ab_nui_popup");
        let base_zindex = opts.zindex;
        Ok(Self {
            buf,
            ns,
            renderer: Rc::new(Renderer::new(buf, ns)),
            win: Rc::new(RefCell::new(None)),
            effects: Rc::new(RefCell::new(Vec::new())),
            group: Rc::new(Cell::new(None)),
            hooks_installed: Rc::new(Cell::new(false)),
            on_dismiss: Rc::new(RefCell::new(None)),
            opts: Rc::new(RefCell::new(opts)),
            owns_buffer,
            content: Rc::new(Cell::new((0, 0))),
            fit_margin: Rc::new(Cell::new(0)),
            backdrop: Rc::new(RefCell::new(None)),
            base_zindex,
        })
    }

    /// The popup's per-instance autocmd group (created on first use, deleted
    /// on [`Popup::close`]) — for components that hang their own autocmds on
    /// the popup's lifetime.
    pub(crate) fn augroup(&self) -> Result<nvim::Augroup> {
        if let Some(g) = self.group.get() {
            return Ok(g);
        }
        let g = nvim::unique_augroup("AbNuiPopup")?;
        self.group.set(Some(g));
        Ok(g)
    }

    /// The managed buffer.
    pub fn buffer(&self) -> Buffer {
        self.buf
    }

    /// What kind of window hosts the popup.
    pub fn host(&self) -> Host {
        self.opts.borrow().host
    }

    /// The current window, if open.
    pub fn window(&self) -> Option<Window> {
        *self.win.borrow()
    }

    /// The content area size in cells `(width, height)`: the live window's
    /// size once open, otherwise what the options resolve to (the border
    /// excluded).
    pub fn inner_size(&self) -> Result<(u16, u16)> {
        if let Some(win) = self.window()
            && win.is_valid()
        {
            return Ok((win.width()? as u16, win.height()? as u16));
        }
        let opts = self.opts.borrow();
        if let Host::Window(win) = opts.host {
            return Ok((win.width()? as u16, win.height()? as u16));
        }
        if let Host::Split(cfg) = opts.host {
            // Not open yet: a rough estimate; the real size arrives on open.
            let (cols, lines) = crate::geometry::editor_size()?;
            let size = cfg.size.unwrap_or(0).max(1) as u16;
            return Ok(match cfg.dir {
                nvim::SplitDir::Left | nvim::SplitDir::Right => (size.min(cols as u16), lines as u16),
                nvim::SplitDir::Above | nvim::SplitDir::Below => (cols as u16, size.min(lines as u16)),
            });
        }
        let rect = Rect::resolve_in(opts.bounds, self.fitted_size(&opts), opts.position, opts.border.frame())?;
        Ok((rect.width as u16, rect.height as u16))
    }

    /// The size asked for, [`Dim::Fit`](crate::geometry::Dim::Fit) resolved
    /// for the content (and the title and footer, when the border shows them).
    fn fitted_size(&self, opts: &PopupOptions) -> Size {
        let (mut width, height) = self.content.get();
        width += self.fit_margin.get();
        if !matches!(opts.border, Border::None | Border::Shadow) {
            for text in [&opts.title, &opts.footer].into_iter().flatten() {
                width = width.max(text.width() as u32);
            }
        }
        opts.size.fit((width, height))
    }

    /// Leave `cells` blank after the longest line when sized to fit.
    pub(crate) fn set_fit_margin(&self, cells: u32) {
        self.fit_margin.set(cells);
    }

    /// The content now takes `size` cells: an open window sized to fit
    /// follows. Painting does this; for widgets whose text isn't painted (or
    /// is, but only once open).
    pub(crate) fn set_content_size(&self, size: (u32, u32)) -> Result<()> {
        if self.content.replace(size) != size && self.opts.borrow().size.is_fit() {
            self.relayout()?;
        }
        Ok(())
    }

    /// Paint `rows`, the window following their size (when sized to fit).
    fn paint(&self, rows: Vec<Row>) -> Result<()> {
        // Measured only when it matters.
        let size = self.opts.borrow().size.is_fit().then(|| {
            let width = rows.iter().map(|r| display_width(&r.text) as u32).max().unwrap_or(0);
            (width, rows.len() as u32)
        });
        self.renderer.render(rows)?;
        size.map_or(Ok(()), |s| self.set_content_size(s))
    }

    /// Move the popup (all clones see the change; the open window is
    /// repositioned immediately).
    pub fn set_position(&self, position: Position) -> Result<()> {
        self.opts.borrow_mut().position = position;
        self.relayout()
    }

    /// Resize the popup (the open window is resized immediately).
    pub fn set_size(&self, size: Size) -> Result<()> {
        self.opts.borrow_mut().size = size;
        self.relayout()
    }

    /// Change the title on the top border (the open window is updated
    /// immediately). Floats only, and only shown when the popup has a border.
    /// An empty title clears it, like [`Popup::clear_title`].
    pub fn set_title(&self, title: impl Into<Line>) -> Result<()> {
        let title = title.into();
        self.opts.borrow_mut().title = (title.width() > 0).then_some(title);
        self.relayout()
    }

    /// Change the text on the bottom border (floats with a border; empty or
    /// `None` clears it).
    pub fn set_footer(&self, footer: Option<String>) -> Result<()> {
        self.opts.borrow_mut().footer = footer.filter(|f| !f.is_empty()).map(Line::raw);
        self.relayout()
    }

    /// Remove the title from the top border.
    pub fn clear_title(&self) -> Result<()> {
        self.opts.borrow_mut().title = None;
        self.relayout()
    }

    /// The editor cell (row, col) where the popup's text area starts — inside
    /// the border, if any. `None` while closed.
    pub fn content_origin(&self) -> Option<(i64, i64)> {
        let win = self.window().filter(|w| w.is_valid())?;
        let opts = self.opts.borrow();
        if let Host::Split(_) | Host::Window(_) = opts.host {
            let (row, col) = win.screen_pos().ok()?;
            return Some((row - 1, col - 1));
        }
        let cfg = win.config().ok()?;
        let inset = self.border_inset();
        Some((cfg.row.unwrap_or(0.0) as i64 + inset, cfg.col.unwrap_or(0.0) as i64 + inset))
    }

    /// Cells between the window's edge and its text area (the border).
    /// The border's cells (width, height) around the text area.
    pub(crate) fn border_frame(&self) -> (u32, u32) {
        self.opts.borrow().border.frame()
    }

    /// Stack at least at `z` (applied the next time the window is laid out).
    /// Open at `z` from now on (a backdrop layer, placed under ab-nui's
    /// floats each time it opens).
    pub(crate) fn set_zindex(&self, z: u32) {
        self.opts.borrow_mut().zindex = z;
    }

    pub(crate) fn raise_to(&self, z: u32) {
        let mut opts = self.opts.borrow_mut();
        opts.zindex = opts.zindex.max(z);
    }

    pub(crate) fn border_inset(&self) -> i64 {
        let opts = self.opts.borrow();
        match (opts.host, opts.border) {
            (Host::Split(_) | Host::Window(_), _) | (_, Border::None | Border::Shadow) => 0,
            _ => 1,
        }
    }

    /// Whether the popup is currently open.
    pub fn is_open(&self) -> bool {
        self.window().is_some_and(|w| w.is_valid() && w.buffer().is_ok_and(|b| b == self.buf))
    }

    fn float_config(&self) -> Result<FloatConfig> {
        let opts = self.opts.borrow();
        let rect = Rect::resolve_in(opts.bounds, self.fitted_size(&opts), opts.position, opts.border.frame())?;
        Ok(FloatConfig {
            rect,
            relative: nvim::Relative::Editor,
            anchor: nvim::Anchor::NW,
            bufpos: None,
            border: opts.border,
            title: opts.title.clone(),
            title_pos: opts.title_pos,
            footer: opts.footer.clone(),
            footer_pos: opts.footer_pos,
            focusable: opts.focusable,
            zindex: opts.zindex,
            enter: opts.enter,
            minimal: opts.minimal,
            mouse: opts.mouse,
        })
    }

    /// Open the window (no-op if already open). Fails once the popup has been
    /// [closed](Popup::close).
    pub fn open(&self) -> Result<()> {
        if self.is_open() {
            return Ok(());
        }
        if !self.buf.is_valid() {
            return Err(Error::invalid("the popup was closed (its buffer is gone)"));
        }
        let host = self.opts.borrow().host;
        if matches!(host, Host::Float) && self.opts.borrow().on_top {
            self.raise_to(top_zindex() + 1);
        }
        self.measure_buffer()?;
        self.show_backdrop()?;
        let win = match host {
            Host::Float => nvim::open_float(self.buf, &self.float_config()?)?,
            Host::Split(cfg) => nvim::open_split(self.buf, &cfg)?,
            Host::Window(win) => self.show_in(win)?,
        };
        // A window of the editor's keeps the editor's colours.
        if !matches!(host, Host::Window(_)) {
            win.apply_default_highlight()?;
        }
        self.opts.borrow().window.apply(win)?;
        *self.win.borrow_mut() = Some(win);
        track(win, true);
        self.fit_wrapped(win)?;

        // Keep `is_open()` truthful if the window is closed externally (`:q`,
        // `<C-w>c`, another plugin): clear the stored handle when THIS window
        // goes away. (`hide`/`close` take the handle out first, so for them
        // this is a no-op.)
        {
            let group = self.augroup()?;
            let slot = self.win.clone();
            let on_dismiss = self.on_dismiss.clone();
            let backdrop = self.backdrop.clone();
            let id = win.id();
            nvim::autocmd_once(&["WinClosed"], Some(&id.to_string()), Some(group), move |_| {
                track(Window::from_id(id), false);
                let external = {
                    let mut w = slot.borrow_mut();
                    let external = w.map(Window::id) == Some(id);
                    if external {
                        *w = None;
                    }
                    external
                };
                if external {
                    if let Some(b) = backdrop.borrow().as_ref() {
                        Backdrop::hide_layer(b);
                    }
                    dismiss_later(&on_dismiss);
                }
            })?;
        }

        if !self.hooks_installed.replace(true) {
            let group = self.augroup()?;
            if matches!(host, Host::Window(_)) {
                // Something else shown in the host window (`:edit`): closed,
                // like a float closed with `:q`. (`hide`/`close` take the
                // handle out first.)
                let slot = self.win.clone();
                let on_dismiss = self.on_dismiss.clone();
                nvim::buf_autocmd(&["BufWinLeave"], self.buf, Some(group), move || {
                    if slot.borrow_mut().take().is_some() {
                        dismiss_later(&on_dismiss);
                    }
                })?;
            }
            // Reposition on editor resize.
            let this = self.clone();
            nvim::autocmd(&["VimResized"], None, Some(group), move |_| {
                let _ = this.relayout();
            })?;
            if self.opts.borrow().close_on_leave {
                self.install_close_on_leave(group)?;
            }
        }
        Ok(())
    }

    /// Replace what happens when the window is closed (`:q`, `<C-w>c`,
    /// `nvim_win_close` from another plugin) or, with `close_on_leave`, left —
    /// anything but [`Popup::hide`]/[`Popup::close`]. `f` runs on the next
    /// tick (outside the autocmd) and typically ends with [`Popup::close`].
    /// Without it, an external close is a hide and leaving closes.
    ///
    /// Used by components that must answer exactly once (Menu, Input).
    /// Cleared by [`Popup::close`].
    pub(crate) fn set_on_dismiss(&self, f: impl Fn() + 'static) {
        *self.on_dismiss.borrow_mut() = Some(Rc::new(f));
    }

    /// Recompute geometry and reposition an open window (e.g. after a resize).
    /// Splits are laid out by Neovim, so this is float-only.
    pub fn relayout(&self) -> Result<()> {
        if matches!(self.opts.borrow().host, Host::Split(_) | Host::Window(_)) {
            return Ok(());
        }
        if let Some(win) = self.window()
            && win.is_valid()
        {
            let config = self.float_config()?;
            win.reconfigure(&config)?;
            self.fit_wrapped(win)?;
        }
        Ok(())
    }

    /// As tall as its text once wrapped, when the height is
    /// [`Dim::Fit`](crate::geometry::Dim::Fit) and lines wrap
    /// ([`WindowOptions::wrap`]): what only the window knows.
    fn fit_wrapped(&self, win: Window) -> Result<()> {
        {
            let opts = self.opts.borrow();
            let fits = matches!(opts.size.height, Dim::Fit { .. }) && opts.window.wrap == Some(true);
            if !fits || !matches!(opts.host, Host::Float) {
                return Ok(());
            }
        }
        let height = win.text_height()? as u32;
        let (width, before) = self.content.get();
        if height != before {
            self.content.set((width, height));
            win.reconfigure(&self.float_config()?)?;
        }
        Ok(())
    }

    /// The text of a buffer the caller made, for a size that fits it.
    fn measure_buffer(&self) -> Result<()> {
        if self.owns_buffer || !self.opts.borrow().size.is_fit() {
            return Ok(());
        }
        let lines = self.buf.lines(..)?;
        let width = lines.iter().map(|l| display_width(l) as u32).max().unwrap_or(0);
        self.content.set((width, lines.len() as u32));
        Ok(())
    }

    /// Show the buffer in `win` (a [`Host::Window`]).
    fn show_in(&self, win: Window) -> Result<Window> {
        if !win.is_valid() {
            return Err(Error::invalid("the host window is gone"));
        }
        win.set_buffer(self.buf)?;
        Ok(win)
    }

    /// Open the [`PopupOptions::backdrop`] layer, when there is one.
    fn show_backdrop(&self) -> Result<()> {
        let (backdrop, host) = {
            let opts = self.opts.borrow();
            (opts.backdrop, opts.host)
        };
        let (Some(backdrop), Host::Float) = (backdrop, host) else { return Ok(()) };
        let layer = match self.backdrop.borrow().clone() {
            Some(layer) => layer,
            // Below the popup's own layer: also below floats it was raised
            // above (`on_top`), so they aren't faded.
            None => Backdrop::layer(self.base_zindex)?,
        };
        backdrop.show(&layer, self.base_zindex)?;
        *self.backdrop.borrow_mut() = Some(layer);
        Ok(())
    }

    /// Close the window WITHOUT tearing anything down: the buffer and its
    /// content, effects and keymaps all survive, so [`Popup::open`] brings the
    /// popup back intact.
    pub fn hide(&self) {
        // Take the handle out before closing: closing fires this popup's own
        // `WinClosed` autocmd, which borrows `self.win` again.
        let win = self.win.borrow_mut().take();
        if let Some(w) = win {
            track(w, false);
        }
        match (win, self.opts.borrow().host) {
            // The host window stays: it shows an empty buffer instead.
            (Some(win), Host::Window(_)) => {
                if win.is_valid()
                    && win.buffer().is_ok_and(|b| b == self.buf)
                    && let Ok(empty) = Buffer::create(true, false)
                {
                    let _ = win.set_buffer(empty);
                }
            },
            (Some(win), _) if win.is_valid() => {
                let _ = win.close(true);
            },
            _ => {},
        }
        if let Some(b) = self.backdrop.borrow().as_ref() {
            Backdrop::hide_layer(b);
        }
    }

    /// Fully tear the popup down: dispose every owned reactive effect, delete
    /// the per-instance autocmd group, close the window and delete the popup's
    /// own buffer (never one given to [`Popup::with_buffer`]). Idempotent; the
    /// popup cannot be re-opened afterwards.
    pub fn close(&self) {
        let effects: Vec<EffectHandle> = self.effects.borrow_mut().drain(..).collect();
        for handle in effects {
            handle.dispose();
        }
        // Drop the dismiss hook: it usually holds a clone of this popup.
        let dismiss = self.on_dismiss.borrow_mut().take();
        drop(dismiss);
        // The group goes first, so closing the window below does not look
        // like an external close.
        if let Some(g) = self.group.take() {
            let _ = nvim::del_augroup(g);
        }
        self.hooks_installed.set(false);
        self.hide();
        if let Some(b) = self.backdrop.borrow_mut().take() {
            Backdrop::close_layer(&b);
        }
        if self.owns_buffer && self.buf.is_valid() {
            let _ = self.buf.delete(true);
        }
    }

    /// A reusable closer suitable for capturing into keymap callbacks.
    /// Performs the same full teardown as [`Popup::close`].
    pub fn closer(&self) -> impl Fn() + 'static {
        let this = self.clone();
        move || this.close()
    }

    /// The highlight namespace the popup paints with.
    pub fn namespace(&self) -> Namespace {
        self.ns
    }

    /// Whether a user can end up with the cursor in this popup's window (it
    /// is focusable, or opens with the cursor in it).
    pub(crate) fn takes_input(&self) -> bool {
        let opts = self.opts.borrow();
        opts.focusable || opts.enter
    }

    /// Replace the popup's content. Only the rows that differ from what the
    /// popup last painted are sent to Neovim.
    pub fn set_content(&self, lines: &[Line]) -> Result<()> {
        self.render_rows(lines.iter().map(Row::from_line).collect())
    }

    /// Replace the popup's content with pre-flattened rows (what a
    /// [`Canvas`](crate::view::canvas::Canvas) produces).
    pub fn render_rows(&self, rows: Vec<Row>) -> Result<()> {
        self.paint(rows)
    }

    /// Tell the popup its buffer was written to by other means (directly
    /// through [`Popup::buffer`], say), so the next paint starts from scratch
    /// instead of diffing against content that is no longer there.
    pub fn invalidate(&self) {
        self.renderer.invalidate();
    }

    /// Bind content to reactive state: `f` is re-run (and the buffer re-rendered)
    /// whenever any signal it reads changes. This is the main way to drive a
    /// popup from a [`crate::reactive::Signal`].
    ///
    /// The effect is owned by the popup and disposed on [`Popup::close`]; the
    /// handle is also returned for callers that manage it themselves.
    pub fn render_reactive(&self, f: impl Fn() -> Vec<Line> + 'static) -> EffectHandle {
        let popup = self.clone();
        // Unowned: the popup's handle decides when this ends, not whichever
        // effect happened to be running when the popup was built.
        let handle = crate::reactive::unowned(|| {
            effect(move || {
                let lines = f();
                let _ = popup.paint(lines.iter().map(Row::from_line).collect());
            })
        });
        self.effects.borrow_mut().push(handle);
        handle
    }

    /// Register an extra reactive effect to be disposed with this popup (for
    /// composite widgets that keep their own effects alongside the render one).
    pub fn own_effect(&self, handle: EffectHandle) {
        self.effects.borrow_mut().push(handle);
    }

    /// Bind a buffer-local keymap to a Rust callback.
    pub fn on_key(&self, mode: &str, lhs: &str, callback: impl Fn() + 'static) -> Result<()> {
        nvim::buf_keymap(self.buf, mode, lhs, KeymapOpts::default(), callback)
    }

    /// Convenience: bind `lhs` (in normal mode) to close the popup.
    pub fn on_close_key(&self, lhs: &str) -> Result<()> {
        self.on_key("n", lhs, self.closer())
    }

    fn install_close_on_leave(&self, group: nvim::Augroup) -> Result<()> {
        let this = self.clone();
        nvim::buf_autocmd(&["WinLeave"], self.buf, Some(group), move || {
            // Only when leaving THIS popup's window: the buffer may be shown in
            // other windows too (`with_buffer`).
            let Some(win) = this.window() else { return };
            if Window::current() != win {
                return;
            }
            if this.on_dismiss.borrow().is_some() {
                dismiss_later(&this.on_dismiss);
            } else {
                this.close();
            }
        })?;
        Ok(())
    }

    /// The cursor's (0-based) row in the popup window, if open.
    pub(crate) fn cursor_row(&self) -> Option<usize> {
        let win = self.window().filter(|w| w.is_valid())?;
        win.cursor().ok().map(|(row, _)| row.max(1) - 1)
    }

    /// Move the cursor within the popup window, if open.
    pub fn set_cursor(&self, row: i64, col: i64) -> Result<()> {
        match self.window() {
            Some(win) if win.is_valid() => Ok(win.set_cursor(row.max(1) as usize, col.max(0) as usize)?),
            _ => Err(Error::invalid("popup is not open")),
        }
    }
}

/// Run the dismiss hook (if any) on the next tick.
fn dismiss_later(hook: &DismissHook) {
    let hook = hook.borrow().clone();
    if let Some(f) = hook {
        let _ = nvim::schedule(move || f());
    }
}

thread_local! {
    /// The windows ab-nui's popups have open (what [`PopupOptions::on_top`]
    /// goes above).
    static OPEN: RefCell<std::collections::HashSet<Window>> = RefCell::new(Default::default());
}

fn track(win: Window, open: bool) {
    OPEN.with(|o| {
        let mut o = o.borrow_mut();
        if open { o.insert(win) } else { o.remove(&win) }
    });
}

/// ab-nui's floats open on this tab page, with their `zindex`.
pub(crate) fn open_floats() -> Vec<(Window, u32)> {
    let tab = wl_nvim::TabPage::current();
    let ours: Vec<Window> = OPEN.with(|o| o.borrow().iter().copied().collect());
    ours.into_iter()
        .filter(|w| w.is_valid() && w.tabpage().is_ok_and(|t| t == tab))
        .filter_map(|w| w.config().ok().filter(|c| c.is_float()).and_then(|c| c.zindex).map(|z| (w, z)))
        .collect()
}

/// The highest `zindex` of ab-nui's floats open on this tab page (0 without
/// any). Other plugins' overlays (notifications…) keep their own layers.
fn top_zindex() -> u32 {
    let tab = wl_nvim::TabPage::current();
    let ours: Vec<Window> = OPEN.with(|o| o.borrow().iter().copied().collect());
    ours.into_iter()
        .filter(|w| w.is_valid() && w.tabpage().is_ok_and(|t| t == tab))
        .filter_map(|w| w.config().ok().filter(|c| c.is_float()).and_then(|c| c.zindex))
        .max()
        .unwrap_or(0)
}
