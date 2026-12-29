//! The popup: asking the sources, showing what they answer, and going away
//! when the cursor moves on.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use wl_nvim::lua::{self, Level, notify_titled};
use wl_nvim::{Augroup, Autocmd, BorrowedKey, Buffer, KeymapOpts, Mode, Window, vimscript};
use wp_ui::Result;
use wp_ui::geometry::{Dim, Position, Size, editor_size};
use wp_ui::nvim::WindowOptions;
use wp_ui::text::{Line, Span};
use wp_ui::theme::groups;
use wp_ui::widget::{Popup, PopupOptions};

use crate::config::{Config, Source};
use crate::{dictionary, lsp, man, markdown};

/// How long a source may take before the popup says it is being asked.
const PATIENCE_MS: u64 = 250;

/// What a source answers.
#[derive(Clone, Debug)]
pub enum Content {
    Markdown(Vec<String>),
    Text(Vec<String>),
    /// A buffer made for this, deleted with the popup.
    Buffer(Buffer),
}

thread_local! {
    /// The one that is open. `ManuallyDrop`: when Neovim exits with it open,
    /// it must not be torn down after Lua is.
    static OPEN: ManuallyDrop<RefCell<Option<Rc<Hover>>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

/// A place in a text that is asked about, until the cursor leaves it.
struct Hover {
    config: Config,
    win: Window,
    buf: Buffer,
    word: String,
    /// The editor cell of the cursor.
    cell: (u32, u32),
    /// The sources that may know, and the one shown.
    sources: Vec<Source>,
    active: Cell<usize>,
    answers: RefCell<HashMap<usize, Option<Content>>>,
    popup: RefCell<Option<Popup>>,
    /// The cursor was in the popup: leaving it closes it.
    entered: Cell<bool>,
    /// One popup is taking another's place.
    replacing: Cell<bool>,
    closed: Cell<bool>,
    group: Augroup,
    keys: RefCell<Vec<BorrowedKey>>,
}

fn open_one() -> Option<Rc<Hover>> {
    OPEN.with(|o| o.borrow().clone())
}

/// Whether the popup is open.
pub fn is_open() -> bool {
    open_one().is_some_and(|h| h.window().is_some())
}

/// Show what is known about the word under the cursor; when that is shown
/// already, move into the popup.
pub fn show() -> Result<()> {
    if is_open() {
        return enter();
    }
    close();
    let (win, buf) = (Window::current(), Buffer::current());
    let word: String = vimscript::call("expand", ("<cword>",))?;
    let config = crate::config();
    let filetype: String = buf.option("filetype")?;
    let sources: Vec<Source> = config
        .sources
        .iter()
        .copied()
        .filter(|s| match s {
            Source::Lsp => lsp::knows(buf),
            Source::Man => config.man_filetypes.contains(&filetype) && man::is_name(&word),
            Source::Dictionary => dictionary::knows(&word),
        })
        .collect();
    if sources.is_empty() {
        return Ok(notify_titled("Nothing knows about this", Level::Info, "Hover")?);
    }
    let (row, col) = win.cursor()?;
    let hover = Rc::new(Hover {
        config,
        win,
        buf,
        word,
        cell: win.cell_of(row, col)?.unwrap_or_default(),
        sources,
        active: Cell::new(0),
        answers: RefCell::default(),
        popup: RefCell::default(),
        entered: Cell::new(false),
        replacing: Cell::new(false),
        closed: Cell::new(false),
        group: Augroup::create("AbstractHover", true)?,
        keys: RefCell::default(),
    });
    OPEN.with(|o| *o.borrow_mut() = Some(hover.clone()));
    hover.watch()?;
    hover.ask()
}

/// Show what the next source says (`-1`: the one before), the first again
/// after the last.
pub fn step(by: isize) -> Result<()> {
    let Some(hover) = open_one() else { return Ok(()) };
    let n = hover.sources.len() as isize;
    hover.active.set((hover.active.get() as isize + by).rem_euclid(n) as usize);
    hover.ask()
}

/// Move the cursor into the popup.
pub fn enter() -> Result<()> {
    match open_one().and_then(|h| h.window()) {
        Some(win) => Ok(win.focus()?),
        None => Ok(()),
    }
}

pub fn close() {
    // Taken out first: closing the window runs autocmds that get here again.
    let hover = OPEN.with(|o| o.borrow_mut().take());
    if let Some(hover) = hover {
        hover.close();
    }
}

impl Hover {
    fn window(&self) -> Option<Window> {
        self.popup.borrow().as_ref()?.window().filter(|w| w.is_valid())
    }

    /// Close when the cursor moves on.
    fn watch(self: &Rc<Self>) -> Result<()> {
        let id = Rc::downgrade(self);
        let end = move || {
            let id = id.clone();
            // Not from inside the autocmd: this closes windows.
            let _ = lua::schedule(move || {
                if let Some(this) = id.upgrade()
                    && !this.closed.get()
                {
                    close();
                }
            });
        };
        let ended = end.clone();
        Autocmd::new(["CursorMoved", "CursorMovedI", "InsertCharPre", "TextChanged"])
            .buffer(self.buf)
            .group(self.group)
            .create(move |_| ended())?;
        let this = Rc::downgrade(self);
        let ended = end.clone();
        Autocmd::new(["WinEnter", "BufEnter"]).group(self.group).create(move |_| {
            let Some(this) = this.upgrade().filter(|t| !t.replacing.get()) else { return };
            let current = Window::current();
            if Some(current) == this.window() {
                this.entered.set(true);
            } else if this.entered.get() || current != this.win || Buffer::current() != this.buf {
                ended();
            }
        })?;
        let this = Rc::downgrade(self);
        Autocmd::new(["WinClosed", "WinScrolled"]).group(self.group).create(move |args| {
            let Some(this) = this.upgrade().filter(|t| !t.replacing.get()) else { return };
            let is = |win: Option<Window>| win.is_some_and(|w| w.id().to_string() == args.matched);
            let gone = args.event == "WinClosed" && is(this.window());
            // The text went elsewhere below the popup.
            if gone || is(Some(this.win)) {
                end();
            }
        })?;
        Ok(())
    }

    /// Show the active source's answer, asking for it first if need be.
    fn ask(self: &Rc<Self>) -> Result<()> {
        let i = self.active.get();
        if let Some(answer) = self.answers.borrow().get(&i).cloned() {
            return self.present(i, answer);
        }
        let this = Rc::downgrade(self);
        let answer: Rc<dyn Fn(Option<Content>)> = Rc::new(move |content| {
            match this.upgrade().filter(|t| !t.closed.get()) {
                Some(this) => {
                    this.answers.borrow_mut().insert(i, content.clone());
                    report(this.present(i, content));
                },
                // The cursor has moved on.
                None => discard(content),
            }
        });
        match self.sources[i] {
            Source::Lsp => lsp::ask(self.win, self.buf, answer)?,
            Source::Dictionary => dictionary::ask(&self.word, answer)?,
            Source::Man => {
                let filetype: String = self.buf.option("filetype")?;
                answer(man::read(&self.word, &filetype, self.width()?)?);
                return Ok(());
            },
        }
        let this = Rc::downgrade(self);
        lua::defer(PATIENCE_MS, move || {
            let Some(this) = this.upgrade().filter(|t| !t.closed.get()) else { return };
            if this.active.get() == i && !this.answers.borrow().contains_key(&i) {
                report(this.open(Content::Text(vec![format!("Asking {}…", this.sources[i].title())])));
            }
        })?;
        Ok(())
    }

    /// Show source `i`'s answer, if it is still the one to show.
    fn present(self: &Rc<Self>, i: usize, content: Option<Content>) -> Result<()> {
        if self.active.get() != i {
            return Ok(());
        }
        match content {
            Some(content) => self.open(content),
            // Others may know: say so where they can be reached.
            None if self.sources.len() > 1 => self.open(Content::Text(vec!["No information".into()])),
            None => {
                close();
                Ok(notify_titled("No information", Level::Info, "Hover")?)
            },
        }
    }

    /// The widest the text can be.
    fn width(&self) -> Result<u32> {
        Ok(self.config.max_width.min(editor_size()?.0.saturating_sub(4)).max(1))
    }

    /// Show `content` in a popup, in place of the one there is.
    fn open(self: &Rc<Self>, content: Content) -> Result<()> {
        let width = self.width()?;
        let (row, col) = self.cell;
        let opts = PopupOptions {
            size: Size {
                width: Dim::Fit { min: 1, max: width },
                height: Dim::Fit { min: 1, max: self.config.max_height },
            },
            position: Position::Beside { row, col },
            title: self.title(),
            enter: false,
            locked: true,
            window: WindowOptions { wrap: Some(true), conceallevel: Some(2), ..WindowOptions::bare() },
            syntax: matches!(content, Content::Markdown(_)).then(|| "markdown".into()),
            ..Default::default()
        };
        let popup = match &content {
            Content::Buffer(buf) => Popup::with_buffer(*buf, opts)?,
            Content::Markdown(lines) | Content::Text(lines) => {
                let popup = Popup::new(opts)?;
                let lines = match content {
                    Content::Markdown(_) => {
                        // Rules as wide as the text around them.
                        let widest = lines.iter().map(|l| wp_ui::text::display_width(l) as u32).max().unwrap_or(1);
                        markdown::tidy(lines, widest.min(width) as usize)
                    },
                    _ => lines.clone(),
                };
                popup.set_content(&lines.into_iter().map(Line::raw).collect::<Vec<_>>())?;
                popup
            },
        };

        let inside = self.window() == Some(Window::current());
        self.replacing.set(true);
        let shown = popup.open().and_then(|()| {
            if let Some(win) = popup.window() {
                win.set_local_option("linebreak", true)?;
                win.set_local_option("breakindent", true)?;
                win.set_local_option("smoothscroll", true)?;
                win.set_cursor(1, 0)?;
                if inside {
                    win.focus()?;
                }
            }
            // Broken at words, it may take more lines.
            popup.relayout()
        });
        let before = self.popup.borrow_mut().replace(popup);
        if let Some(before) = before {
            before.close();
        }
        self.replacing.set(false);
        shown?;
        self.map_keys()
    }

    /// The sources, the active one highlighted, when there is a choice.
    fn title(&self) -> Option<Line> {
        let tabs = self.sources.iter().enumerate().map(|(i, source)| {
            let group = if i == self.active.get() { groups::TAB_ACTIVE } else { groups::TAB_INACTIVE };
            Span::hl(format!(" {} ", source.title()), group)
        });
        (self.sources.len() > 1).then(|| Line::from_spans(tabs))
    }

    /// The popup's keys: in the text for as long as it is open, and in the
    /// popup itself.
    fn map_keys(&self) -> Result<()> {
        let opts = KeymapOpts { silent: true, nowait: true, ..Default::default() };
        let inside = self.popup.borrow().as_ref().map(Popup::buffer);
        if let Some(buf) = inside {
            for (lhs, by) in [("<Tab>", 1), ("<S-Tab>", -1)] {
                buf.set_keymap_fn(Mode::Normal, lhs, &opts, move || report(step(by)))?;
            }
            for lhs in ["q", "<Esc>"] {
                buf.set_keymap_fn(Mode::Normal, lhs, &opts, close)?;
            }
        }
        if !self.keys.borrow().is_empty() {
            return Ok(());
        }
        let mut keys = Vec::new();
        for (lhs, by) in [("<Tab>", 1), ("<S-Tab>", -1)] {
            keys.push(self.buf.borrow_key(Mode::Normal, lhs, &opts, move || report(step(by)))?);
        }
        let lines = i64::from(self.config.scroll);
        for (lhs, lines) in [("<C-d>", lines), ("<C-u>", -lines)] {
            keys.push(self.buf.borrow_key(Mode::Normal, lhs, &opts, move || {
                if let Some(win) = open_one().and_then(|h| h.window()) {
                    let _ = win.scroll_wheel(lines, 0);
                }
            })?);
        }
        *self.keys.borrow_mut() = keys;
        Ok(())
    }

    fn close(&self) {
        self.closed.set(true);
        let _ = self.group.delete();
        self.keys.borrow_mut().clear();
        if let Some(popup) = self.popup.borrow_mut().take() {
            popup.close();
        }
        for content in self.answers.borrow_mut().drain() {
            discard(content.1);
        }
        if self.buf.is_valid() {
            let _ = self.buf.clear_namespace(lsp::namespace(), ..);
        }
    }
}

/// Free what an answer that isn't shown any more holds.
fn discard(content: Option<Content>) {
    if let Some(Content::Buffer(buf)) = content
        && buf.is_valid()
    {
        let _ = buf.delete(true);
    }
}

/// Show an error from a callback, where there is no caller to return it to.
pub fn report(res: Result<()>) {
    if let Err(e) = res {
        let _ = notify_titled(&e.to_string(), Level::Error, "Hover");
    }
}
