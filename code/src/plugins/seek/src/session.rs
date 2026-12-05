//! One open seek window: its state, the searches feeding it, the widget tree
//! and the actions its keys run.
//!
//! The UI is all ab-nui: a modal `Surface` (the editor behind is dimmed and
//! doesn't react) holding a `Frame` — a `BufferInput` prompt (a real buffer:
//! insert/normal mode, every motion) and the results `List` on the left, a
//! `CodeView` preview (a real buffer: syntax highlighting) on the right, the
//! scrollbar on the divider.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use wp_ui::geometry::editor_size;
use wp_ui::nvim::{self, Buffer, Timer, Window};
use wp_ui::prelude::*;
use wp_ui::reactive::{EffectHandle, unowned};
use wp_ui::text::truncate_line_start;
use wp_ui::theme::groups;

use crate::actions::{self, How};
use crate::config::{Action, Config, Walk};
use crate::engine::{self, EmptyOrder, Event, Matcher, Remember};
use crate::entry::{Entry, Mode, Target};
use crate::lsp;
use crate::nvim as helpers;
use crate::preview::{self, Preview};
use crate::sources;
use crate::store;

/// How often finished search results are pulled into the UI.
const PUMP_MS: u64 = 16;

/// The filetype of seek's prompt buffer.
pub const FILETYPE: &str = "seek";

#[derive(Clone, Debug, Default, PartialEq)]
struct Status {
    /// How many results there are in all (fuzzy: matched; grep: found so far).
    matched: usize,
    busy: bool,
    truncated: bool,
    error: Option<String>,
}

type Results = Rc<Vec<Rc<Entry>>>;

/// Walking through remembered queries (`<C-Up>`/`<C-Down>`).
struct Browse {
    mode: Mode,
    /// Newest first.
    queries: Vec<String>,
    /// The one in the prompt.
    at: usize,
    /// What was typed before browsing started; `<C-Down>` past the newest
    /// query brings it back.
    draft: String,
}

pub struct Session {
    cfg: Rc<Config>,
    root: PathBuf,
    origin_win: Window,
    origin_buf: Buffer,
    /// The buffer lines mode searches (see `helpers::lines_buffer`).
    lines_buf: Option<Buffer>,
    /// The line to start lines mode on (the cursor's, or the last one seen).
    origin_line: usize,

    mode: Signal<Mode>,
    input: BufferInput,
    results: Signal<Results>,
    status: Signal<Status>,
    list: ListState,
    show_preview: Signal<bool>,
    maximize: Signal<bool>,

    generation: Cell<u64>,
    events: Sender<Event>,
    inbox: Receiver<Event>,
    matchers: RefCell<HashMap<Mode, Matcher>>,
    /// Stops the file walk in flight (replaced when the walk restarts).
    cancel_walk: RefCell<Arc<AtomicBool>>,
    /// Hidden (dot) files are included in files and grep.
    show_hidden: Signal<bool>,
    cancel_grep: RefCell<Arc<AtomicBool>>,
    grep_timer: RefCell<Option<Timer>>,
    grep_re: RefCell<Option<regex::Regex>>,
    /// Every grep match so far; the list shows the first `limit`.
    grep_all: RefCell<Vec<Rc<Entry>>>,
    /// How many results are loaded into the list (grows a page at a time).
    limit: Cell<usize>,
    /// More results were asked for and haven't arrived yet.
    more_pending: Cell<bool>,
    /// Select the last result once everything is loaded (`G`).
    select_last: Cell<bool>,
    /// Select the origin line once the first lines results arrive.
    select_origin_line: Cell<bool>,
    /// The current generation's grep matches have replaced the old list.
    grep_shown: Cell<bool>,
    /// Text put in the prompt by code (`open`'s query, `grep_word`): taken
    /// literally, its first character is never a mode prefix.
    query_from_code: RefCell<Option<String>>,
    /// `<C-q>` is waiting for every result to load.
    quickfix_pending: Cell<bool>,
    /// Set while the prompt shows a remembered query; typing ends it.
    browse: RefCell<Option<Browse>>,

    preview: Rc<Preview>,
    /// A preview waiting for the selection to settle (moving fast).
    preview_timer: RefCell<Option<Timer>>,
    /// When the selection last moved.
    last_move: Cell<Instant>,
    surface: RefCell<Option<Surface>>,
    pump: RefCell<Option<Timer>>,
    effects: RefCell<Vec<EffectHandle>>,
    closed: Cell<bool>,
    /// Which window this is, of all opened (answers arriving late check it).
    serial: u64,
}

thread_local! {
    static SERIAL: Cell<u64> = const { Cell::new(0) };
}

/// What `open` was asked for.
#[derive(Default)]
pub struct OpenOpts {
    pub mode: Option<Mode>,
    pub query: Option<String>,
    pub cwd: Option<PathBuf>,
}

impl Session {
    pub fn open(cfg: Config, opts: OpenOpts) -> Result<Rc<Self>> {
        let cfg = Rc::new(cfg);
        let origin_win = Window::current();
        let origin_buf = origin_win.buffer()?;
        let lines_buf = helpers::lines_buffer(origin_buf);
        let origin_line = match lines_buf {
            Some(b) if b == origin_buf => origin_win.cursor().map(|(r, _)| r.max(1)).unwrap_or(1),
            Some(b) => helpers::last_line(b),
            None => 1,
        };
        let root = match opts.cwd {
            Some(dir) if dir.is_dir() => dir,
            Some(dir) => return Err(wp_ui::Error::invalid(format!("Seek: no such directory: {}", dir.display()))),
            None => PathBuf::from(wl_nvim::vimscript::call::<String>("getcwd", ())?),
        };
        let mode = opts.mode.filter(|m| cfg.modes.contains(m)).unwrap_or(cfg.default_mode);
        let (events, inbox) = channel();

        let session = Rc::new(Self {
            root,
            origin_win,
            origin_buf,
            lines_buf,
            origin_line,
            mode: Signal::new(mode),
            input: BufferInput::new()?.start_insert(cfg.start_insert),
            results: Signal::new(Rc::new(Vec::new())),
            status: Signal::new(Status::default()),
            list: ListState::new(),
            show_preview: Signal::new(cfg.preview),
            maximize: Signal::new(false),
            generation: Cell::new(0),
            events,
            inbox,
            matchers: RefCell::new(HashMap::new()),
            cancel_walk: RefCell::new(Arc::new(AtomicBool::new(false))),
            show_hidden: Signal::new(cfg.files.hidden),
            cancel_grep: RefCell::new(Arc::new(AtomicBool::new(false))),
            grep_timer: RefCell::new(None),
            grep_re: RefCell::new(None),
            grep_all: RefCell::new(Vec::new()),
            limit: Cell::new(cfg.page_size),
            more_pending: Cell::new(false),
            select_last: Cell::new(false),
            select_origin_line: Cell::new(true),
            grep_shown: Cell::new(false),
            query_from_code: RefCell::new(None),
            quickfix_pending: Cell::new(false),
            browse: RefCell::new(None),
            preview: Preview::new(cfg.preview_line_numbers)?,
            preview_timer: RefCell::new(None),
            last_move: Cell::new(Instant::now() - Duration::from_secs(1)),
            surface: RefCell::new(None),
            pump: RefCell::new(None),
            effects: RefCell::new(Vec::new()),
            closed: Cell::new(false),
            serial: SERIAL.with(|n| {
                n.set(n.get() + 1);
                n.get()
            }),
            cfg,
        });
        // Named, so other plugins can tell seek's prompt apart (the status
        // line keeps describing the window seek was opened from).
        session.input.buffer().set_option("filetype", crate::FILETYPE)?;
        if let Some(q) = opts.query {
            session.set_query(&q)?;
        }
        session.start()?;
        Ok(session)
    }

    fn start(self: &Rc<Self>) -> Result<()> {
        let weak = Rc::downgrade(self);

        // Pull search results into the UI.
        *self.pump.borrow_mut() = Some(Timer::interval(PUMP_MS, {
            let weak = weak.clone();
            move || {
                if let Some(s) = weak.upgrade() {
                    s.drain();
                }
            }
        })?);

        // Re-search whenever the mode or the query changes.
        let input = unowned(|| {
            let weak = weak.clone();
            effect(move || {
                if let Some(s) = weak.upgrade() {
                    s.on_input();
                }
            })
        });
        // Preview whatever is selected (and load more results near the end).
        let preview = unowned(|| {
            let weak = weak.clone();
            effect(move || {
                if let Some(s) = weak.upgrade() {
                    s.on_selection();
                }
            })
        });
        // The list scrolled (by the wheel) near the end: load more too.
        let paging = unowned(|| {
            let weak = weak.clone();
            effect(move || {
                if let Some(s) = weak.upgrade() {
                    s.on_scroll();
                }
            })
        });
        self.effects.borrow_mut().extend([input, preview, paging]);

        self.bind_keys()?;
        // The prompt closed from outside (`:q` in it): close seek.
        self.input.embedded().on_close(|| {
            let _ = nvim::schedule(crate::close);
        });

        // Modal: the editor behind is dimmed and doesn't react, and the
        // cursor stays in the prompt. The frame itself never takes the cursor.
        let surface = Surface::float(PopupOptions {
            size: Size::ratio(self.cfg.width, self.cfg.height),
            position: Position::Center,
            // The frame draws its own border.
            border: Border::None,
            focusable: false,
            enter: false,
            ..Default::default()
        })?
        .modal(true)
        .backdrop(self.cfg.backdrop)
        .scroll_latch(self.cfg.scroll_latch_ms)
        .show({
            let weak = weak.clone();
            move || match weak.upgrade() {
                Some(s) => s.build(),
                None => Frame::new(Vec::new()),
            }
        })?;
        *self.surface.borrow_mut() = Some(surface);
        Ok(())
    }

    /// Seek's keys on the prompt: in insert and normal mode, plus normal-only ones.
    fn bind_keys(self: &Rc<Self>) -> Result<()> {
        let bind = |modes: &[&str], action: Action, lhs: &str| -> Result<()> {
            let weak = Rc::downgrade(self);
            self.input.on_key(modes, lhs, move || {
                if let Some(s) = weak.upgrade() {
                    s.act(action);
                }
            })
        };
        for (action, keys) in &self.cfg.keys {
            for lhs in keys {
                bind(&["i", "n"], *action, lhs)?;
            }
        }
        for (action, keys) in &self.cfg.normal_keys {
            for lhs in keys {
                bind(&["n"], *action, lhs)?;
            }
        }
        if self.cfg.backspace_to_default {
            // (`<C-h>` toggles hidden files; it isn't a backspace here.)
            let weak = Rc::downgrade(self);
            self.input.on_key_or(&["i"], "<BS>", move || weak.upgrade().is_some_and(|s| s.backspace()))?;
        }
        Ok(())
    }

    /// Tear everything down: stop searches, timers and effects, close windows.
    pub fn shutdown(&self) {
        if self.closed.replace(true) {
            return;
        }
        self.cancel_walk.borrow().store(true, Ordering::Relaxed);
        self.cancel_grep.borrow().store(true, Ordering::Relaxed);
        self.grep_timer.borrow_mut().take();
        self.preview_timer.borrow_mut().take();
        self.pump.borrow_mut().take();
        for e in self.effects.borrow_mut().drain(..) {
            e.dispose();
        }
        self.matchers.borrow_mut().clear();
        // Closing the surface closes its embedded windows (prompt, preview).
        if let Some(surface) = self.surface.borrow_mut().take() {
            surface.close();
        }
        self.input.close();
        self.preview.close();
        if self.origin_win.is_valid() {
            let _ = self.origin_win.focus();
        }
    }

    pub fn focus(&self) -> Result<()> {
        self.input.focus()
    }

    /// Whether the cursor is in seek's prompt.
    pub fn has_focus(&self) -> bool {
        self.input.window().is_some_and(|w| Window::current() == w)
    }

    pub fn is_visible(&self) -> bool {
        self.surface.borrow().as_ref().is_some_and(|s| s.is_visible())
    }

    pub fn mode(&self) -> Mode {
        self.mode.get_untracked()
    }

    /// Which window this is, of all opened.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    pub fn set_query(&self, query: &str) -> Result<()> {
        *self.query_from_code.borrow_mut() = Some(query.replace(['\n', '\r'], " "));
        self.input.set_text(query)
    }

    /// Whether seek searches `dir`.
    pub fn has_root(&self, dir: &std::path::Path) -> bool {
        let canon = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        canon(dir) == canon(&self.root)
    }

    pub fn set_mode(&self, mode: Mode) {
        if self.cfg.modes.contains(&mode) {
            self.mode.set(mode);
        }
    }

    // -------------------------------------------------------------------------
    // Searching
    // -------------------------------------------------------------------------

    fn on_input(self: &Rc<Self>) {
        let mode = self.mode.get();
        let q = self.input.value().get();
        // Toggling hidden files searches again.
        let _ = self.show_hidden.get();
        let from_code = self.query_from_code.borrow_mut().take().is_some_and(|t| t == q);
        if !from_code {
            // Typing (or switching mode) ends a walk through the history.
            self.browse.borrow_mut().take();
        }
        // A mode prefix typed as the first character switches mode.
        if !from_code
            && let Some(first) = q.chars().next()
            && let Some(m) = self.cfg.prefix_mode(first)
            && m != mode
        {
            let rest: String = q.chars().skip(1).collect();
            // Edit the prompt after this callback (we may be inside its
            // TextChanged autocmd).
            let input = self.input.clone();
            let _ = nvim::schedule(move || {
                let _ = input.set_text(&rest);
            });
            self.mode.set(m);
            return;
        }
        untrack(|| {
            self.input.set_placeholder(Some(self.placeholder(mode)));
            self.search(mode, &q);
        });
    }

    fn search(self: &Rc<Self>, mode: Mode, q: &str) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.list.selected.set(0);
        self.list.offset.set(0);
        self.limit.set(self.cfg.page_size);
        self.more_pending.set(false);
        self.select_last.set(false);
        self.quickfix_pending.set(false);
        self.grep_shown.set(false);
        // Lines mode opens on the cursor's line: load at least up to it.
        if mode == Mode::Lines && self.select_origin_line.get() && q.is_empty() {
            self.limit.set(self.cfg.page_size + self.origin_line);
        }

        // A new query stops the grep in flight.
        self.cancel_grep.borrow().store(true, Ordering::Relaxed);
        self.grep_timer.borrow_mut().take();

        // Matchers of other modes stop ranking for queries no one sees.
        for (m, matcher) in self.matchers.borrow().iter() {
            if *m != mode {
                matcher.pause();
            }
        }

        if mode != Mode::Grep {
            self.status.update(|s| {
                s.busy = true;
                s.error = None;
                s.truncated = false;
            });
            self.matcher(mode).query(generation, q, self.limit.get());
            return;
        }

        if q.trim().is_empty() {
            *self.grep_re.borrow_mut() = None;
            self.grep_all.borrow_mut().clear();
            self.results.set(Rc::new(Vec::new()));
            self.status.set(Status::default());
            return;
        }
        *self.grep_re.borrow_mut() = engine::build_regex(q, self.cfg.grep.regex).ok().map(|(_, text)| text);
        // The old results stay until the first new match arrives.
        self.grep_all.borrow_mut().clear();
        self.status.update(|s| {
            s.busy = true;
            s.error = None;
            s.truncated = false;
        });
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel_grep.borrow_mut() = cancel.clone();
        let mut opts = self.cfg.grep.clone();
        opts.walk.hidden = self.show_hidden.get_untracked();
        let (root, query, events) = (self.root.clone(), q.to_string(), self.events.clone());
        let start = move || {
            let (root, query, opts, events, cancel) =
                (root.clone(), query.clone(), opts.clone(), events.clone(), cancel.clone());
            engine::grep(root, query, opts, generation, events, cancel);
        };
        match Timer::once(self.cfg.grep.debounce_ms.max(1), start) {
            Ok(t) => *self.grep_timer.borrow_mut() = Some(t),
            Err(e) => self.status.update(|s| s.error = Some(e.to_string())),
        }
    }

    /// The matcher for a fuzzy mode, started (with its corpus) on first use.
    fn matcher(&self, mode: Mode) -> Matcher {
        if let Some(m) = self.matchers.borrow().get(&mode) {
            return m.clone();
        }
        let m = match mode {
            Mode::Files => {
                let m = Matcher::spawn(EmptyOrder::Text, self.events.clone());
                let remember =
                    Remember { frecency: self.cfg.frecency, learn: self.cfg.learn, cache: self.cfg.cache_files };
                let walk = Walk { hidden: self.show_hidden.get_untracked(), ..self.cfg.files.clone() };
                engine::walk_files(self.root.clone(), walk, m.clone(), self.cancel_walk.borrow().clone(), remember);
                m
            },
            Mode::Buffers => {
                let m = Matcher::spawn(EmptyOrder::Corpus, self.events.clone());
                m.extend(
                    helpers::buffers(self.origin_buf)
                        .into_iter()
                        .map(|b| Entry::new(Target::Buffer { bufnr: b.buf, modified: b.modified }, b.name))
                        .collect(),
                );
                m.complete();
                m
            },
            // Lists read once, then searched like the others.
            Mode::Recent | Mode::Commands | Mode::Keymaps | Mode::Help | Mode::Projects => {
                let m = Matcher::spawn(EmptyOrder::Corpus, self.events.clone());
                m.extend(sources::list(mode, self.origin_buf.id()));
                m.complete();
                m
            },
            // Filled when the language servers answer.
            Mode::References => {
                let m = Matcher::spawn(EmptyOrder::Corpus, self.events.clone());
                lsp::references(self.serial, self.origin_win, self.origin_buf, &self.root, m.clone());
                m
            },
            // Grep searches files directly and never asks for a matcher.
            Mode::Lines | Mode::Grep => {
                let m = Matcher::spawn(EmptyOrder::Corpus, self.events.clone());
                let lines = self.lines_buf.map(|b| b.lines(..).unwrap_or_default()).unwrap_or_default();
                m.extend(
                    lines
                        .into_iter()
                        .enumerate()
                        .filter(|(_, l)| !l.trim().is_empty())
                        .map(|(i, l)| {
                            // Indentation is left out of the text (shown and matched).
                            let text = l.trim_start();
                            let indent = l.len() - text.len();
                            Entry::new(Target::Line { lnum: i + 1, indent }, text)
                        })
                        .collect(),
                );
                m.complete();
                m
            },
        };
        self.matchers.borrow_mut().insert(mode, m.clone());
        m
    }

    /// Apply whatever the search threads have sent.
    fn drain(self: &Rc<Self>) {
        let current = self.generation.get();
        while let Ok(event) = self.inbox.try_recv() {
            match event {
                Event::Matched { generation, items, matched, complete } if generation == current => {
                    let items: Vec<Rc<Entry>> = items.into_iter().map(Rc::new).collect();
                    if self.select_origin_line.get()
                        && self.mode.get_untracked() == Mode::Lines
                        && self.input.text().is_empty()
                        && !items.is_empty()
                    {
                        self.select_origin_line.set(false);
                        let i = items.iter().position(|e| e.lnum().is_some_and(|l| l >= self.origin_line));
                        self.list.selected.set(i.unwrap_or(items.len() - 1));
                    }
                    let n = items.len();
                    self.results.set(Rc::new(items));
                    self.status.set(Status { matched, busy: !complete, truncated: false, error: None });
                    self.more_pending.set(false);
                    if self.select_last.get() && n >= matched.min(self.limit.get()) {
                        self.select_last.set(false);
                        self.list.selected.set(n.saturating_sub(1));
                    }
                    if self.quickfix_pending.get() && n >= matched.min(self.limit.get()) {
                        self.quickfix_pending.set(false);
                        self.finish(Finish::Quickfix);
                    }
                },
                Event::Grep { generation, items, done, truncated } if generation == current => {
                    let n = {
                        let mut all = self.grep_all.borrow_mut();
                        all.extend(items.into_iter().map(Rc::new));
                        all.len()
                    };
                    // The list is a window onto the matches: the first matches
                    // replace the old list, then it fills up until it is full
                    // (and an empty search clears it when it ends).
                    if !self.grep_shown.get()
                        || self.results.get_untracked().len() < self.limit.get().min(n)
                        || (done && n == 0)
                    {
                        self.grep_shown.set(n > 0 || done);
                        self.show_grep_page();
                    }
                    self.status.update(|s| {
                        s.matched = n;
                        s.busy = !done;
                        s.truncated |= truncated;
                    });
                },
                Event::Error { generation, message } if generation == current => {
                    self.results.set(Rc::new(Vec::new()));
                    self.status.set(Status { error: Some(message), ..Status::default() });
                },
                _ => {},
            }
        }
    }

    /// Show the first `limit` grep matches.
    fn show_grep_page(&self) {
        let page: Vec<Rc<Entry>> = self.grep_all.borrow().iter().take(self.limit.get()).cloned().collect();
        self.results.set(Rc::new(page));
    }

    /// Load the next page of results (or all of them).
    fn load_more(&self, all: bool) {
        let loaded = self.results.get_untracked().len();
        let matched = self.status.get_untracked().matched;
        if loaded >= matched || self.more_pending.get() {
            return;
        }
        let limit = if all { matched } else { self.limit.get() + self.cfg.page_size };
        self.limit.set(limit.max(self.limit.get()));
        let mode = self.mode.get_untracked();
        if mode == Mode::Grep {
            self.show_grep_page();
            if self.select_last.replace(false) {
                self.list.selected.set(self.results.get_untracked().len().saturating_sub(1));
            }
            return;
        }
        self.more_pending.set(true);
        // Same generation: the bigger page replaces the list, the selection stays.
        let q = self.input.text();
        self.matcher(mode).query(self.generation.get(), &q, self.limit.get());
    }

    // -------------------------------------------------------------------------
    // Selection: preview, info, paging
    // -------------------------------------------------------------------------

    fn selected(&self) -> Option<Rc<Entry>> {
        let items = self.results.get_untracked();
        items.get(self.list.selected.get_untracked()).cloned()
    }

    /// Include hidden files, or leave them out again: the file walk starts
    /// over, and the search runs again (the prompt reads `show_hidden`).
    fn toggle_hidden(&self) {
        self.cancel_walk.borrow().store(true, Ordering::Relaxed);
        *self.cancel_walk.borrow_mut() = Arc::new(AtomicBool::new(false));
        if let Some(m) = self.matchers.borrow_mut().remove(&Mode::Files) {
            m.pause();
        }
        self.show_hidden.update(|v| *v = !*v);
    }

    /// The list's view moved: nearing the end of what is loaded, load the
    /// next page.
    fn on_scroll(&self) {
        let items = self.results.get();
        let offset = self.list.offset.get();
        untrack(|| {
            if offset + self.cfg.page_size / 2 >= items.len() {
                self.load_more(false);
            }
        });
    }

    fn on_selection(self: &Rc<Self>) {
        let items = self.results.get();
        let selected = self.list.selected.get();
        let show_preview = self.show_preview.get();
        untrack(|| {
            // Nearing the end of what is loaded: load the next page.
            if selected + self.cfg.page_size / 4 >= items.len() {
                self.load_more(false);
            }
            if !show_preview {
                return;
            }
            // A move right after another (a held key) waits for the
            // selection to settle: only where it stops is previewed.
            let debounce = Duration::from_millis(self.cfg.preview_debounce_ms);
            let now = Instant::now();
            let burst = now.duration_since(self.last_move.replace(now)) < debounce;
            if burst {
                let weak = Rc::downgrade(self);
                let timer = Timer::once(self.cfg.preview_debounce_ms, move || {
                    if let Some(s) = weak.upgrade() {
                        s.render_preview();
                    }
                });
                *self.preview_timer.borrow_mut() = timer.ok();
            } else {
                self.preview_timer.borrow_mut().take();
                self.render_preview();
            }
        });
    }

    /// Preview the selected result.
    fn render_preview(&self) {
        if self.closed.get() {
            return;
        }
        let entry = self.selected();
        let re = self.grep_re.borrow();
        let ctx = preview::Ctx {
            root: &self.root,
            lines_buf: self.lines_buf,
            max_lines: self.cfg.preview_max_lines,
            grep_re: re.as_ref(),
            media: self.cfg.preview_media,
            media_delay: Duration::from_millis(self.cfg.preview_media_delay_ms),
            media_thumbnail_above: self.cfg.preview_media_thumbnail_above,
        };
        let _ = self.preview.show(entry.as_deref(), &ctx);
    }

    // -------------------------------------------------------------------------
    // Actions
    // -------------------------------------------------------------------------

    fn act(self: &Rc<Self>, action: Action) {
        let n = self.results.get_untracked().len();
        let step = |by: isize| {
            if n > 0 {
                self.list.selected.update(|s| *s = (*s as isize + by).rem_euclid(n as isize) as usize);
            }
        };
        match action {
            Action::Next => step(1),
            Action::Prev => step(-1),
            Action::First => self.list.selected.set(0),
            Action::Last => {
                if n < self.status.get_untracked().matched {
                    // Load up to the real last result, then select it.
                    self.select_last.set(true);
                    self.load_more(true);
                } else {
                    self.list.selected.set(n.saturating_sub(1));
                }
            },
            Action::Open => self.finish(Finish::Open(How::Edit)),
            Action::Split => self.finish(Finish::Open(How::Split)),
            Action::VSplit => self.finish(Finish::Open(How::VSplit)),
            Action::Tab => self.finish(Finish::Open(How::Tab)),
            Action::Quickfix => {
                // Every result goes to the list, not just the loaded ones.
                let mode = self.mode.get_untracked();
                if mode != Mode::Grep && n < self.status.get_untracked().matched {
                    self.quickfix_pending.set(true);
                    self.load_more(true);
                } else {
                    self.finish(Finish::Quickfix);
                }
            },
            Action::Close => self.finish(Finish::Nothing),
            Action::PreviewDown => {
                let _ = self.preview.scroll_half_page(true);
            },
            Action::PreviewUp => {
                let _ = self.preview.scroll_half_page(false);
            },
            Action::TogglePreview => self.show_preview.update(|v| *v = !*v),
            Action::ToggleHidden => self.toggle_hidden(),
            Action::Maximize => {
                self.show_preview.set(true);
                self.maximize.update(|v| *v = !*v);
            },
            Action::HistoryPrev => self.browse_history(1),
            Action::HistoryNext => self.browse_history(-1),
            Action::Mode(m) => self.set_mode(m),
        }
    }

    /// Put an older (`by > 0`) or newer remembered query in the prompt.
    fn browse_history(&self, by: isize) {
        if !self.cfg.history {
            return;
        }
        let mode = self.mode.get_untracked();
        let query = {
            let mut browse = self.browse.borrow_mut();
            if browse.as_ref().is_none_or(|b| b.mode != mode) {
                if by < 0 {
                    return;
                }
                let draft = self.input.text();
                // The typed query is where the walk starts, not a step of it.
                let queries: Vec<String> = store::history(mode).into_iter().filter(|q| *q != draft).collect();
                if queries.is_empty() {
                    return;
                }
                *browse = Some(Browse { mode, queries, at: 0, draft });
            } else if let Some(b) = browse.as_mut() {
                let at = b.at as isize + by;
                if at < 0 {
                    // Back past the newest: what was typed.
                    let draft = std::mem::take(&mut b.draft);
                    *browse = None;
                    drop(browse);
                    let _ = self.set_query(&draft);
                    return;
                }
                b.at = (at as usize).min(b.queries.len() - 1);
            }
            browse.as_ref().map(|b| b.queries[b.at].clone())
        };
        if let Some(q) = query {
            let _ = self.set_query(&q);
        }
    }

    /// Remember what this search led to: the query, and for files which one
    /// was picked for it.
    fn remember(&self, what: &Finish, selected: Option<&Entry>) {
        if matches!(what, Finish::Nothing) {
            return;
        }
        let mode = self.mode.get_untracked();
        let q = self.input.text();
        if q.trim().is_empty() {
            return;
        }
        if self.cfg.history {
            store::record_query(mode, &q);
        }
        if self.cfg.learn
            && mode == Mode::Files
            && matches!(what, Finish::Open(_))
            && let Some(Target::File { path }) = selected.map(|e| &e.target)
        {
            store::record_pick(&self.root, &q, path);
        }
    }

    /// Close seek, then do `what` — on the next tick, outside the key handler
    /// of the window being closed.
    fn finish(self: &Rc<Self>, what: Finish) {
        let selected = self.selected();
        self.remember(&what, selected.as_deref());
        let all = match self.mode.get_untracked() {
            Mode::Grep => Rc::new(self.grep_all.borrow().clone()),
            _ => self.results.get_untracked(),
        };
        let (root, lines_buf) = (self.root.clone(), self.lines_buf);
        let title = format!("Seek {}: {}", self.mode.get_untracked().title(), self.input.text());
        let _ = nvim::schedule(move || {
            crate::close();
            let res = match what {
                Finish::Nothing => Ok(()),
                Finish::Open(how) => match selected {
                    Some(e) => actions::open(&e, how, &root, lines_buf),
                    None => Ok(()),
                },
                Finish::Quickfix => actions::quickfix(&all, &title, &root, lines_buf),
            };
            crate::report(res);
        });
    }

    // -------------------------------------------------------------------------
    // The widget tree
    // -------------------------------------------------------------------------

    fn build(self: &Rc<Self>) -> Frame {
        let (columns, _) = editor_size().unwrap_or((0, 0));
        let has_preview = self.show_preview.get() && columns >= self.cfg.min_width_for_preview;
        let maximized = has_preview && self.maximize.get();

        // No footer row: the counts open the preview's title row (the file
        // name is on its right), or end the prompt when there is no title row.
        if maximized {
            return Frame::new(vec![FrameColumn::new(self.prompt_row(true), self.preview_body())]);
        }
        let results = FrameColumn::new(self.prompt_row(!has_preview), self.results_view());
        let frame = if has_preview {
            Frame::new(vec![results, FrameColumn::new(self.preview_title(), self.preview_body())])
                .split(self.cfg.preview_ratio)
        } else {
            Frame::new(vec![results])
        };
        // The scrollbar sits on the divider; it spans all the results, not
        // just the loaded page.
        let total = self.status.get().matched.max(self.results.get().len());
        frame.scrollbar(total, self.list.offset.clone())
    }

    /// The mode's icon, then the prompt (and the counts, `with_counts`).
    fn prompt_row(&self, with_counts: bool) -> Element {
        let icon = Text::from_line(Line::from_spans([Span::hl(format!(" {} ", self.mode.get().icon()), "SeekMode")]));
        if with_counts {
            Box::new(row![icon, Expanded::new(self.input.widget()), self.counts()])
        } else {
            Box::new(row![icon, Expanded::new(self.input.widget())])
        }
    }

    fn results_view(self: &Rc<Self>) -> Element {
        let items = self.results.get();
        let status = self.status.get();
        if items.is_empty() {
            let msg = if let Some(e) = &status.error {
                return Box::new(Text::new(format!(" {e}")).fg(groups::ERROR).wrap(Wrap::Word));
            } else if status.busy {
                " Searching…"
            } else if self.mode.get() == Mode::Grep && self.input.value().get().trim().is_empty() {
                " Type to search file contents"
            } else if self.mode.get() == Mode::Lines && self.lines_buf.is_none() {
                " No file buffer to search lines in"
            } else {
                " No results"
            };
            return Box::new(Text::new(msg).fg(groups::MUTED));
        }
        // The wheel scrolls the list; a click selects, a double click opens.
        let weak = Rc::downgrade(self);
        Box::new(
            List::with_render(items.as_ref().clone(), &self.list, |e, cx| row(e, cx))
                .scrollbar(false)
                .gutter(false)
                .scroll_selects(false)
                .mouse_select(true)
                .on_select(move |_| {
                    if let Some(s) = weak.upgrade() {
                        s.act(Action::Open);
                    }
                }),
        )
    }

    /// `selected/loaded/total`, for the end of a header row.
    fn counts(&self) -> Text {
        let s = self.status.get();
        let loaded = self.results.get().len();
        let selected = if loaded == 0 { 0 } else { self.list.selected.get().min(loaded - 1) + 1 };
        let mut line = Line::empty();
        match &s.error {
            Some(_) => line.spans.push(Span::hl(" error", groups::ERROR)),
            None => {
                let more = if s.truncated { "+" } else { "" };
                line.spans.push(Span::hl(format!(" {selected}/{loaded}/{}{more}", s.matched), "SeekCount"));
                if s.busy {
                    line.spans.push(Span::hl(" …", "SeekCount"));
                }
            },
        }
        // Hidden files included (where it applies).
        if self.show_hidden.get() && matches!(self.mode.get(), Mode::Files | Mode::Grep) {
            line.spans.push(Span::hl(" hidden", "SeekCount"));
        }
        line.spans.push(Span::raw(" "));
        Text::from_line(line)
    }

    /// The preview, a cell in from the divider so the text doesn't touch it.
    fn preview_body(&self) -> Padding {
        Padding::left(1, self.preview.widget())
    }

    fn preview_title(&self) -> Element {
        let items = self.results.get();
        // (title, whether it is a file's path)
        let (title, is_path) = match items.get(self.list.selected.get()).map(|e| e.as_ref()) {
            Some(Entry {
                target: Target::File { .. } | Target::Buffer { .. } | Target::Project { .. }, text, ..
            }) => (text.clone(), true),
            Some(Entry { target: Target::Match { path, .. }, .. }) => (path.clone(), true),
            Some(Entry { target: Target::Line { .. }, .. }) => (self.origin_name(), true),
            Some(Entry { target: Target::Command { name, .. }, .. }) => (format!(":{name}"), false),
            Some(Entry { target: Target::Keymap { lhs, .. }, .. }) => (lhs.clone(), false),
            Some(Entry { target: Target::Help { tag, .. }, .. }) => (tag.clone(), false),
            None => (String::new(), false),
        };
        // Styled like the results: icon, a dim directory, the plain file
        // name. Right-aligned, and cut from the left when long so the name
        // stays visible.
        let mut name = Line::empty();
        if is_path {
            if !title.is_empty() {
                push_icon(&mut name, &title);
            }
            push_path(&mut name, &title);
        } else {
            name.spans.push(Span::raw(title));
        }
        name.spans.push(Span::raw(" "));
        let name = Text::from_line(name).align(TextAlign::Right).ellipsis_start();
        Box::new(row![self.counts(), Expanded::new(name)])
    }

    /// The lines-mode buffer's name, relative to the cwd (or `~`).
    fn origin_name(&self) -> String {
        let name = self.lines_buf.and_then(|b| b.name().ok()).unwrap_or_default();
        wl_nvim::vimscript::call::<String>("fnamemodify", (name, ":~:.")).unwrap_or_default()
    }
}

enum Finish {
    Nothing,
    Open(How),
    Quickfix,
}

/// One result row, fitted to `cx.width`: long paths lose characters on the
/// left so the file name stays visible. On the selected row the directory
/// keeps its colour too (on the selection's background); other dim parts
/// take the selection's.
fn row(e: &Entry, cx: &ItemCx) -> Line {
    let dim = |group: &'static str| (!cx.selected).then_some(group);
    // One space of padding, like the prompt (` ❯`) and the count below.
    let mut line = Line::from_spans([Span::raw(" ")]);
    match &e.target {
        // The text is the path (relative, or with `~` for recent files).
        Target::File { .. } | Target::Project { .. } => {
            if matches!(e.target, Target::Project { .. }) {
                line.spans.push(Span::hl("\u{f07b} ", "Directory"));
            } else {
                push_icon(&mut line, &e.text);
            }
            let base = e.text.rfind('/').map(|i| i + 1).unwrap_or(0);
            let dir_chars = e.text[..base].chars().count();
            let mut body = Line::empty();
            push_highlighted(&mut body, &e.text, &e.hl, |i| if i < dir_chars { Some("SeekDir") } else { None });
            let room = cx.width.saturating_sub(line.width());
            line.spans.extend(truncate_line_start(&body, room).spans);
        },
        Target::Match { path, lnum, col } => {
            // The path gets at most two fifths of the row; the line text the rest.
            let place = Line::from_spans([
                Span::hl(path.clone(), "SeekDir"),
                Span { text: format!(":{lnum}:{} ", col + 1), hl: dim("SeekLnum").map(str::to_string) },
            ]);
            line.spans.extend(truncate_line_start(&place, (cx.width * 2 / 5).max(12)).spans);
            push_highlighted(&mut line, &e.text, &e.hl, |_| None);
        },
        Target::Buffer { bufnr, modified } => {
            push_icon(&mut line, &e.text);
            let mut suffix = Line::empty();
            if *modified {
                suffix.spans.push(Span { text: " [+]".into(), hl: dim("SeekModified").map(str::to_string) });
            }
            suffix.spans.push(Span { text: format!("  #{bufnr}"), hl: dim("SeekCount").map(str::to_string) });
            let mut name = Line::empty();
            push_highlighted(&mut name, &e.text, &e.hl, |_| None);
            let room = cx.width.saturating_sub(line.width() + suffix.width());
            line.spans.extend(truncate_line_start(&name, room).spans);
            line.spans.extend(suffix.spans);
        },
        Target::Line { lnum, .. } => {
            line.spans.push(Span { text: format!("{lnum:>5} "), hl: dim("SeekLnum").map(str::to_string) });
            push_highlighted(&mut line, &e.text, &e.hl, |_| None);
        },
        // `Name  what it runs`: the name plain, the rest dim.
        Target::Command { name, .. } => {
            let name_chars = name.chars().count();
            push_highlighted(&mut line, &e.text, &e.hl, |i| if i >= name_chars { dim("SeekDir") } else { None });
        },
        // `mode lhs  what it does`: the mode like a line number, the rest dim.
        Target::Keymap { lhs, .. } => {
            let mode_chars = 4;
            let lhs_end = mode_chars + lhs.chars().count();
            push_highlighted(&mut line, &e.text, &e.hl, |i| {
                if i < mode_chars {
                    dim("SeekLnum")
                } else if i >= lhs_end {
                    dim("SeekDir")
                } else {
                    None
                }
            });
        },
        Target::Help { file, .. } => {
            push_highlighted(&mut line, &e.text, &e.hl, |_| None);
            let name = file.rsplit('/').next().unwrap_or(file);
            line.spans.push(Span { text: format!("  {name}"), hl: dim("SeekDir").map(str::to_string) });
        },
    }
    line
}

/// A path with its directory dimmed, as in the results.
fn push_path(line: &mut Line, path: &str) {
    let base = path.rfind('/').map(|i| i + 1).unwrap_or(0);
    if base > 0 {
        line.spans.push(Span::hl(&path[..base], "SeekDir"));
    }
    line.spans.push(Span::raw(&path[base..]));
}

fn push_icon(line: &mut Line, name: &str) {
    if let Some((icon, hl)) = wp_ui::icons::file(name) {
        line.spans.push(Span::hl(format!("{icon} "), &hl));
    }
}

fn placeholder(mode: Mode) -> &'static str {
    match mode {
        Mode::Files => "Search files…",
        Mode::Grep => "Search in files…",
        Mode::Buffers => "Search buffers…",
        Mode::Lines => "Search lines…",
        Mode::Recent => "Search recent files…",
        Mode::Commands => "Search commands…",
        Mode::Keymaps => "Search keymaps…",
        Mode::Help => "Search help…",
        Mode::Projects => "Search projects…",
        Mode::References => "Search references…",
    }
}

impl Session {
    /// The empty prompt's text: the mode, and how to change it — the prefixes
    /// from the default mode, the way back from the others.
    fn placeholder(&self, mode: Mode) -> String {
        let mut text = placeholder(mode).to_string();
        let default = self.cfg.default_mode;
        if mode == default {
            let hints: Vec<String> = self
                .cfg
                .prefixes
                .iter()
                .filter(|(m, _)| *m != mode && self.cfg.modes.contains(m))
                .map(|(m, c)| format!("{c} {}", m.name()))
                .collect();
            if !hints.is_empty() {
                text.push_str(&format!("   {}", hints.join(" · ")));
            }
        } else if self.cfg.backspace_to_default {
            text.push_str(&format!("   ⌫ {}", default.name()));
        }
        text
    }

    /// Backspace in insert mode: on an empty prompt, back to the default mode
    /// (returns `true`: handled); otherwise a plain backspace (`false`).
    fn backspace(self: &Rc<Self>) -> bool {
        let default = self.cfg.default_mode;
        if !self.input.text().is_empty() || self.mode.get_untracked() == default {
            return false;
        }
        // Under the mapping's text lock: switch after it.
        let weak = Rc::downgrade(self);
        let _ = nvim::schedule(move || {
            if let Some(s) = weak.upgrade() {
                s.mode.set(default);
            }
        });
        true
    }
}

/// Append `text` with the chars in `hl` highlighted as matches; `base` gives
/// the highlight of every other char (by char index).
fn push_highlighted(line: &mut Line, text: &str, hl: &[usize], base: impl Fn(usize) -> Option<&'static str>) {
    let mut run = String::new();
    let mut run_hl: Option<&str> = None;
    let mut hits = hl.iter().peekable();
    for (i, c) in text.chars().enumerate() {
        let is_hit = hits.peek() == Some(&&i);
        if is_hit {
            hits.next();
        }
        let group = if is_hit { Some(groups::MATCH) } else { base(i) };
        if group != run_hl && !run.is_empty() {
            line.spans.push(Span { text: std::mem::take(&mut run), hl: run_hl.map(str::to_string) });
        }
        run_hl = group;
        run.push(c);
    }
    if !run.is_empty() {
        line.spans.push(Span { text: run, hl: run_hl.map(str::to_string) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlighted_runs() {
        let mut line = Line::empty();
        push_highlighted(&mut line, "src/main.rs", &[4, 5], |i| (i < 4).then_some("SeekDir"));
        let spans: Vec<(String, Option<String>)> = line.spans.into_iter().map(|s| (s.text, s.hl)).collect();
        assert_eq!(
            spans,
            vec![
                ("src/".into(), Some("SeekDir".into())),
                ("ma".into(), Some("AbNuiMatch".into())),
                ("in.rs".into(), None),
            ]
        );
    }
}
