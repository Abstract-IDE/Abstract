//! `CodeView`: text shown in a real buffer embedded in a surface, so it gets
//! Neovim's own syntax highlighting (treesitter when a parser exists, regex
//! syntax otherwise), line numbers, and touchpad/wheel scrolling — e.g. a file
//! preview with one line and its matches highlighted.
//!
//! It can also show media — images, video frames, PDF pages — in terminals
//! with the kitty graphics protocol and its unicode placeholders (kitty,
//! Ghostty), with no plugin:
//! [`CodeView::show_media`] (see [`crate::media`]).
//!
//! ```ignore
//! let code = CodeView::new()?;
//! code.set_content(&lines, "rust")?;
//! code.highlight(Some(42), &[(4, 9)])?; // line 42, bytes 4..9 of it
//! // in the tree: code.widget()
//! ```
//!
//! Long content can be fed a window at a time: show the first screen,
//! [`append`](CodeView::append) more as [`on_scroll`](CodeView::on_scroll)
//! reports the [`bottom_line`](CodeView::bottom_line) nearing the end.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crate::error::Result;
use crate::lua;
use crate::media::{self, Picture};
use crate::nvim::{self, Buffer, Extmark, Namespace, Timer};
use crate::nvim::{BufferExt, WindowOptions};
use crate::theme::groups;
use crate::view::embed::{Embed, EmbedOptions, EmbeddedWindow};

struct Inner {
    win: EmbeddedWindow,
    ns: Namespace,
    /// The highlighted line (re-shown when the window reopens).
    line: Cell<Option<usize>>,
    numbers: Cell<bool>,
    /// The media shown instead of text, if any.
    media: RefCell<Option<Media>>,
    /// The image id last asked for: decoders of older ones give up.
    wanted: Arc<AtomicU32>,
    /// The `WinScrolled` autocmd group of [`CodeView::on_scroll`].
    scroll_group: Cell<Option<nvim::Augroup>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Dropped without `close()`: the terminal still holds the picture.
        if let Some(m) = self.media.get_mut().take()
            && m.sent
        {
            media::delete(m.id);
        }
    }
}

type DecodeResult = std::result::Result<Arc<Picture>, String>;

struct Media {
    id: u32,
    /// Decoded (on a background thread); `None` while loading.
    picture: Option<Arc<Picture>>,
    /// Sent to the terminal.
    sent: bool,
    /// Starts the decode once the delay is over, then polls for the picture.
    _poll: Option<Timer>,
}

/// A read-only, syntax-highlighted view of some text. Cloning yields another
/// handle to the same view.
#[derive(Clone)]
pub struct CodeView(Rc<Inner>);

impl CodeView {
    pub fn new() -> Result<Self> {
        // The code alone (line numbers are the view's own setting, below).
        let window = WindowOptions {
            relativenumber: Some(false),
            wrap: Some(false),
            list: Some(false),
            foldenable: Some(false),
            cursorline: Some(false),
            signcolumn: Some("no"),
            ..Default::default()
        };
        let win = EmbeddedWindow::new(EmbedOptions { focusable: false, enter: false, zindex: 60, window })?;
        win.buffer().set_option("modifiable", false)?;
        let this = Self(Rc::new(Inner {
            win,
            ns: Namespace::create("ab_nui_code_view"),
            line: Cell::new(None),
            numbers: Cell::new(true),
            media: RefCell::new(None),
            wanted: Arc::new(AtomicU32::new(0)),
            scroll_group: Cell::new(None),
        }));
        let weak: Weak<Inner> = Rc::downgrade(&this.0);
        this.0.win.on_open(move |w| {
            let Some(inner) = weak.upgrade() else { return };
            let _ = w.set_local_option("number", inner.numbers.get());
            let _ = w.view_line(inner.line.get());
            CodeView(inner).render_media();
        });
        let weak: Weak<Inner> = Rc::downgrade(&this.0);
        this.0.win.on_resize(move |_| {
            if let Some(inner) = weak.upgrade() {
                CodeView(inner).render_media();
            }
        });
        Ok(this)
    }

    /// Show line numbers (default `true`).
    pub fn line_numbers(self, on: bool) -> Self {
        self.set_line_numbers(on);
        self
    }

    pub fn set_line_numbers(&self, on: bool) {
        self.0.numbers.set(on);
        // Media keeps the numbers off (they would push the picture aside);
        // they come back with the text.
        if !self.is_media()
            && let Some(win) = self.0.win.window()
        {
            let _ = win.set_local_option("number", on);
        }
    }

    /// Whether [`show_media`](Self::show_media) can show `path` (a media
    /// format, a kitty-graphics terminal).
    pub fn supports_media(path: &str) -> bool {
        media::is_media(path) && media::terminal_supported()
    }

    /// Show an image (or a video frame, a PDF page) instead of text, scaled to
    /// fit. Decoding happens in the background ("Loading…" meanwhile).
    /// Returns `false` when it can't (see [`supports_media`](Self::supports_media)).
    pub fn show_media(&self, path: &str) -> Result<bool> {
        self.show_media_with(path, Duration::from_millis(60), u64::MAX)
    }

    /// Like [`show_media`](Self::show_media), decoding only once `delay` has
    /// passed with this still the media asked for (moving quickly through a
    /// list never starts on the ones passed over; moving on during a decode
    /// stops it), from memory when shown recently, and showing
    /// images bigger than `max_image_bytes` by a thumbnail instead of decoding
    /// them (see [`media::decode_within`]).
    pub fn show_media_with(&self, path: &str, delay: Duration, max_image_bytes: u64) -> Result<bool> {
        if !Self::supports_media(path) {
            return Ok(false);
        }
        self.clear_media();
        let id = media::next_id();
        // Shown before (and unchanged): no wait, no decode.
        if let Some(picture) = media::cached(path, max_image_bytes) {
            self.0.wanted.store(id, Ordering::Relaxed);
            *self.0.media.borrow_mut() = Some(Media { id, picture: Some(picture), sent: false, _poll: None });
            self.render_media();
            return Ok(true);
        }
        self.write_text(&["  Loading…"], "")?;
        self.0.wanted.store(id, Ordering::Relaxed);

        // One timer on the main thread: it starts the decode once the
        // selection has rested here for `delay` (passing over starts nothing:
        // moving on drops the timer), then waits for the picture. Moving on
        // during the decode cancels it: outside tools are killed.
        let asked = Instant::now();
        let file = path.to_string();
        let wanted = self.0.wanted.clone();
        let decoding: RefCell<Option<Receiver<DecodeResult>>> = RefCell::new(None);
        let weak = Rc::downgrade(&self.0);
        let poll = Timer::interval(25, move || {
            let Some(inner) = weak.upgrade() else { return };
            if inner.wanted.load(Ordering::Relaxed) != id {
                return;
            }
            let mut slot = decoding.borrow_mut();
            let Some(rx) = slot.as_ref() else {
                if asked.elapsed() >= delay {
                    let (tx, rx) = channel();
                    *slot = Some(rx);
                    let (file, wanted) = (file.clone(), wanted.clone());
                    std::thread::spawn(move || {
                        let cancel = || wanted.load(Ordering::Relaxed) != id;
                        let result = media::decode_within(&file, max_image_bytes, &cancel).map(Arc::new);
                        if let Ok(picture) = &result {
                            media::remember(&file, max_image_bytes, picture.clone());
                        }
                        if !cancel() {
                            let _ = tx.send(result);
                        }
                    });
                }
                return;
            };
            if let Ok(result) = rx.try_recv() {
                drop(slot);
                CodeView(inner).decoded(id, result);
            }
        })?;
        *self.0.media.borrow_mut() = Some(Media { id, picture: None, sent: false, _poll: Some(poll) });
        Ok(true)
    }

    pub fn is_media(&self) -> bool {
        self.0.media.borrow().is_some()
    }

    fn decoded(&self, id: u32, result: DecodeResult) {
        {
            let mut media = self.0.media.borrow_mut();
            let Some(m) = media.as_mut().filter(|m| m.id == id) else { return };
            m._poll = None;
            match result {
                Ok(picture) => m.picture = Some(picture),
                Err(e) => {
                    drop(media);
                    let _ = self.write_text(&[format!("  Can't show this file: {e}")], "");
                    return;
                },
            }
        }
        self.render_media();
    }

    /// Lay the picture out for the window's current size (sending it to the
    /// terminal the first time).
    fn render_media(&self) {
        let (id, picture, sent) = match self.0.media.borrow().as_ref() {
            Some(Media { id, picture: Some(p), sent, .. }) => (*id, p.clone(), *sent),
            _ => return,
        };
        let (Some(win), Some((_, _, w, h))) = (self.0.win.window(), self.0.win.placement()) else { return };
        if !sent {
            if media::transmit(id, &picture).is_err() {
                return;
            }
            if let Some(m) = self.0.media.borrow_mut().as_mut() {
                m.sent = true;
            }
        }
        let _ = win.set_local_option("number", false);
        let (cols, rows) = media::fit(picture.width, picture.height, w, h, media::cell_size());
        let _ = media::place(id, cols, rows);
        let pad = " ".repeat(((w - cols) / 2) as usize);
        let lines: Vec<String> =
            media::placeholder_lines(cols, rows).into_iter().map(|l| format!("{pad}{l}")).collect();
        let _ = self.write_text(&lines, "");
        if let Ok(group) = media::highlight(id) {
            let buf = self.buffer();
            for (row, line) in lines.iter().enumerate() {
                let opts = Extmark { end_col: Some(line.len()), hl_group: Some(group.clone()), ..Default::default() };
                let _ = buf.set_extmark(self.0.ns, row, pad.len(), &opts);
            }
        }
    }

    /// Stop showing media (the terminal forgets the picture).
    fn clear_media(&self) {
        self.0.wanted.store(0, Ordering::Relaxed);
        if let Some(m) = self.0.media.borrow_mut().take()
            && m.sent
        {
            media::delete(m.id);
        }
        if let Some(win) = self.0.win.window() {
            let _ = win.set_local_option("number", self.0.numbers.get());
        }
    }

    /// Text into the buffer, leaving any media state alone.
    fn write_text<S: AsRef<str>>(&self, lines: &[S], filetype: &str) -> Result<()> {
        let buf = self.buffer();
        buf.write_all(lines.iter().map(|l| l.as_ref().replace(['\n', '\r'], " ")))?;
        buf.clear_namespace(self.0.ns, ..)?;
        self.0.line.set(None);
        call("set_syntax", (buf.id(), filetype))
    }

    /// Replace the text and highlight it as `filetype` (`""`: no highlighting).
    pub fn set_content<S: AsRef<str>>(&self, lines: &[S], filetype: &str) -> Result<()> {
        self.clear_media();
        self.write_text(lines, filetype)
    }

    /// Highlight `line` (1-based; `None` for none) and byte `ranges` on it,
    /// and bring it into view (centred).
    pub fn highlight(&self, line: Option<usize>, ranges: &[(usize, usize)]) -> Result<()> {
        if self.is_media() {
            return Ok(());
        }
        let buf = self.buffer();
        buf.clear_namespace(self.0.ns, ..)?;
        let count = buf.line_count()?;
        let line = line.filter(|l| (1..=count).contains(l));
        if let Some(l) = line {
            let row = l - 1;
            let opts =
                Extmark { line_hl_group: Some(groups::CODE_LINE.into()), priority: Some(10), ..Default::default() };
            buf.set_extmark(self.0.ns, row, 0, &opts)?;
            for &(start, end) in ranges {
                let opts = Extmark {
                    end_col: Some(end),
                    hl_group: Some(groups::CODE_MATCH.into()),
                    priority: Some(200),
                    ..Default::default()
                };
                let _ = buf.set_extmark(self.0.ns, row, start, &opts);
            }
        }
        self.0.line.set(line);
        if let Some(win) = self.0.win.window() {
            win.view_line(line)?;
        }
        Ok(())
    }

    /// Add `lines` at the end, keeping the highlighting, the marked line and
    /// the view. Nothing happens while media is shown.
    pub fn append<S: AsRef<str>>(&self, lines: &[S]) -> Result<()> {
        if self.is_media() || lines.is_empty() {
            return Ok(());
        }
        let buf = self.buffer();
        let end = buf.line_count()?;
        buf.write_lines(end..end, lines.iter().map(|l| l.as_ref().replace(['\n', '\r'], " ")))
    }

    /// The last line in view (1-based); 0 while hidden.
    pub fn bottom_line(&self) -> usize {
        let Some(win) = self.0.win.window() else { return 0 };
        win.visible_lines().map_or(0, |(_, bottom)| bottom)
    }

    /// Call `f` whenever the view scrolls: the wheel, [`scroll_by`](Self::scroll_by),
    /// a [`highlight`](Self::highlight) bringing a line into view. Replaces any
    /// earlier callback.
    pub fn on_scroll(&self, f: impl Fn() + 'static) -> Result<()> {
        if let Some(old) = self.0.scroll_group.take() {
            let _ = nvim::del_augroup(old);
        }
        let group = nvim::unique_augroup("ab_nui_code_view_scroll")?;
        let weak: Weak<Inner> = Rc::downgrade(&self.0);
        nvim::autocmd(&["WinScrolled"], None, Some(group), move |args| {
            let Some(inner) = weak.upgrade() else { return };
            // `<amatch>` is the id of the window that scrolled.
            if inner.win.window().is_some_and(|w| w.id().to_string() == args.matched) {
                f();
            }
        })?;
        self.0.scroll_group.set(Some(group));
        Ok(())
    }

    /// Scroll by `lines` (negative: up).
    pub fn scroll_by(&self, lines: i64) -> Result<()> {
        match self.0.win.window() {
            Some(win) => Ok(win.scroll_lines(lines)?),
            None => Ok(()),
        }
    }

    /// Rows visible (0 while hidden).
    pub fn height(&self) -> u16 {
        self.0.win.placement().map(|p| p.3).unwrap_or(0)
    }

    pub fn line_count(&self) -> usize {
        self.buffer().line_count().unwrap_or(0)
    }

    /// The widget that reserves the view's place in a surface's tree.
    pub fn widget(&self) -> Embed {
        self.0.win.widget()
    }

    pub fn embedded(&self) -> &EmbeddedWindow {
        &self.0.win
    }

    pub fn buffer(&self) -> Buffer {
        self.0.win.buffer()
    }

    pub fn close(&self) {
        self.clear_media();
        if let Some(group) = self.0.scroll_group.take() {
            let _ = nvim::del_augroup(group);
        }
        self.0.win.close();
    }
}

fn call(name: &'static str, args: impl mlua::IntoLuaMulti) -> Result<()> {
    lua::driver_fn(name)?.call::<()>(args)?;
    Ok(())
}
