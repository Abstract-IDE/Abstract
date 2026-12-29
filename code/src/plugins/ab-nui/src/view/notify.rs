//! Toast notifications: short-lived floats stacked in a corner (the top-right
//! one, unless [`NotifyOptions::corner`] says otherwise), auto-dismissed on a
//! timer (or sticky until dismissed).
//!
//! The stack re-anchors on every notify/update/dismiss and on editor resize.
//! Toasts that don't fit on the screen are kept hidden (their
//! timers keep running) and appear as soon as there is room; the first toast
//! of each stack is always shown.
//!
//! The stack's order: higher [`NotifyOptions::rank`] first, then newest
//! first (or oldest first, after [`set_order`]).

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use crate::error::Result;
use crate::geometry::{Position, Size, editor_size};
use crate::lua;
use crate::nvim::{self, Border, Timer};
use crate::reactive::Signal;
use crate::text::{Line, Wrap, display_width, wrap_line};
use crate::theme::groups;
use crate::view::runtime::Surface;
use crate::view::widgets::layout::Padding;
use crate::view::widgets::text::{Text, TextAlign};
use crate::widget::popup::PopupOptions;

/// Notification severity — controls the border/title highlight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    Info,
    Success,
    Warn,
    Error,
}

impl Level {
    fn hl(self) -> &'static str {
        match self {
            Level::Info => groups::INFO,
            Level::Success => groups::SUCCESS,
            Level::Warn => groups::WARN,
            Level::Error => groups::ERROR,
        }
    }

    fn default_title(self) -> &'static str {
        match self {
            Level::Info => "Info",
            Level::Success => "Success",
            Level::Warn => "Warning",
            Level::Error => "Error",
        }
    }
}

/// While it returns `true`, a toast stays past its timeout (checked again
/// every half second).
#[derive(Clone)]
pub struct Keep(pub Rc<dyn Fn() -> bool>);

impl fmt::Debug for Keep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Keep(..)")
    }
}

/// Where a toast's stack is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Corner {
    /// Growing down.
    #[default]
    TopRight,
    /// Above the status line, growing up.
    BottomRight,
}

/// Options for [`notify`]. Past `width`, everything is opt-in: the defaults
/// give a plain toast of `width` cells.
#[derive(Clone, Debug)]
pub struct NotifyOptions {
    pub title: Option<String>,
    pub level: Level,
    /// Auto-dismiss after this many ms; `None` keeps the toast until dismissed.
    pub timeout_ms: Option<u64>,
    /// Content width in cells (with [`max_width`](Self::max_width): the
    /// least).
    pub width: u16,
    /// The border/title highlight group, instead of the level's.
    pub hl: Option<String>,
    /// Grow past `width` to fit the longest line, up to this many cells.
    pub max_width: Option<u16>,
    /// Rows of text shown at most (10 when unset); the rest is cut.
    pub max_rows: Option<u16>,
    /// Shown on the bottom border when rows were cut; `{}` is replaced by
    /// how many (`" ↓ {} lines "`).
    pub more: Option<String>,
    /// Cells of space left and right of the text.
    pub padding: u16,
    /// Stay past the timeout while this says so.
    pub keep: Option<Keep>,
    /// Higher ranks stack above lower ones.
    pub rank: i32,
    /// Highlight the text as this treesitter language (`"markdown"`).
    /// Nothing is concealed: the text shows as written.
    pub syntax: Option<String>,
    /// Start the timeout when the toast is first shown, not when it is made
    /// (a toast may wait hidden until there is room in the stack).
    pub timeout_from_shown: bool,
    pub corner: Corner,
    /// With [`Border::None`] there is no title either, nor `more`, and the
    /// toast may be as narrow as its text.
    pub border: Border,
    /// The text's highlight group, instead of the floats'. One without a
    /// background has the editor's.
    pub text_hl: Option<String>,
    pub align: TextAlign,
}

impl Default for NotifyOptions {
    fn default() -> Self {
        Self {
            title: None,
            level: Level::Info,
            timeout_ms: Some(4000),
            width: 40,
            hl: None,
            max_width: None,
            max_rows: None,
            more: None,
            padding: 0,
            keep: None,
            rank: 0,
            syntax: None,
            timeout_from_shown: false,
            corner: Corner::TopRight,
            border: Border::Rounded,
            text_hl: None,
            align: TextAlign::Left,
        }
    }
}

/// Which toasts of the same rank go first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    NewestFirst,
    OldestFirst,
}

/// Rows a toast shows by default at most.
const MAX_ROWS: u16 = 10;
/// How often a kept toast is checked again (ms).
const KEEP_RECHECK_MS: u64 = 500;

struct Toast {
    id: u64,
    surface: Surface,
    msg: Signal<String>,
    opts: NotifyOptions,
    timer: Option<Timer>,
    /// The timeout has started (with `timeout_from_shown`: once shown).
    clock_started: bool,
}

/// Where a toast goes, worked out from its text and the editor's size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fit {
    /// Inner width (padding included).
    width: u16,
    /// Rows shown.
    rows: u32,
    /// Rows cut.
    cut: u32,
}

/// The toast's size in an editor `cols` wide (border and margin left over).
fn fit(msg: &str, o: &NotifyOptions, cols: u16) -> Fit {
    let pad = o.padding.saturating_mul(2);
    // A title needs some room.
    let least = o.width.clamp(if o.border == Border::None { 1 } else { 16 }, 120);
    let want = match o.max_width {
        Some(max) => {
            let longest = msg.lines().map(display_width).max().unwrap_or(0);
            longest.saturating_add(pad).clamp(least, max.max(least))
        },
        None => least,
    };
    let width = want.min(cols.saturating_sub(4)).max(1);
    let text_width = width.saturating_sub(pad).max(1);
    let all = wrap_line(&Line::raw(msg), text_width, Wrap::Word).len().max(1) as u32;
    let rows = all.min(o.max_rows.unwrap_or(MAX_ROWS).max(1) as u32);
    Fit { width, rows, cut: all - rows }
}

thread_local! {
    // `ManuallyDrop`: toasts still showing when Neovim exits must not try to
    // close their windows from a thread-exit destructor.
    static TOASTS: std::mem::ManuallyDrop<RefCell<Vec<Toast>>> =
        const { std::mem::ManuallyDrop::new(RefCell::new(Vec::new())) };
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
    /// Whether the (single, shared) `VimResized` restack hook is installed.
    static RESIZE_HOOK: Cell<bool> = const { Cell::new(false) };
    static ORDER: Cell<Order> = const { Cell::new(Order::NewestFirst) };
}

/// Which toasts of the same rank stack first, from now on.
pub fn set_order(order: Order) {
    ORDER.with(|o| o.set(order));
    restack();
}

/// A handle to a shown toast.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NotifyHandle {
    id: u64,
}

impl NotifyHandle {
    /// Remove the toast now (the stack re-anchors).
    pub fn dismiss(self) {
        dismiss_id(self.id);
    }

    /// Whether the toast is still in the stack (shown, or waiting for room).
    pub fn is_alive(self) -> bool {
        TOASTS.with(|t| t.borrow().iter().any(|toast| toast.id == self.id))
    }

    /// Show `msg` with `opts` in this toast, its timeout started again.
    /// Its padding, syntax, border and alignment stay those it was made with. Returns `false`
    /// (and does nothing) when the toast is gone.
    pub fn update(self, msg: impl Into<String>, opts: NotifyOptions) -> Result<bool> {
        let msg = msg.into();
        let found = TOASTS.with(|t| {
            let mut toasts = t.borrow_mut();
            let toast = toasts.iter_mut().find(|toast| toast.id == self.id)?;
            let made = &toast.opts;
            let opts = NotifyOptions {
                padding: made.padding,
                syntax: made.syntax.clone(),
                border: made.border,
                align: made.align,
                ..opts
            };
            toast.opts = opts.clone();
            toast.clock_started = false;
            // Dropped outside the borrow, with the old timer.
            Some((toast.surface.clone(), toast.msg.clone(), toast.timer.take(), opts))
        });
        let Some((surface, signal, old_timer, opts)) = found else { return Ok(false) };
        drop(old_timer);
        signal.set(msg);
        let _ = surface.popup().set_title(format!(" {} ", title_of(&opts)));
        style(&surface, &opts);
        // Started again now, or (`timeout_from_shown`) once it is shown.
        if !opts.timeout_from_shown {
            let timer = start_timer(self.id, &opts)?;
            TOASTS.with(|t| {
                if let Some(toast) = t.borrow_mut().iter_mut().find(|toast| toast.id == self.id) {
                    toast.timer = timer;
                    toast.clock_started = true;
                }
            });
        }
        restack();
        Ok(true)
    }

    /// The handle's number (unique among toasts).
    pub fn id(self) -> u64 {
        self.id
    }
}

fn title_of(opts: &NotifyOptions) -> String {
    opts.title.clone().unwrap_or_else(|| opts.level.default_title().to_string())
}

/// Show a toast. Returns a handle for early dismissal; the toast otherwise
/// lives until its timeout (or forever with `timeout_ms: None`).
pub fn notify(msg: impl Into<String>, opts: NotifyOptions) -> Result<NotifyHandle> {
    let msg = msg.into();

    // Sized for the editor now; `restack` keeps it so as the editor changes.
    let cols = editor_size().map(|(cols, _)| cols as u16).unwrap_or(u16::MAX);
    let Fit { width, rows, .. } = fit(&msg, &opts, cols);

    let id = NEXT_ID.with(|c| {
        let id = c.get();
        c.set(id + 1);
        id
    });

    let signal = Signal::new(msg);
    let (padding, align) = (opts.padding, opts.align);
    let surface = Surface::float(PopupOptions {
        size: Size::cells(width as u32, rows),
        position: Position::At { row: 1.0, col: 1.0 }, // restack() places it
        border: opts.border,
        title: Some(format!(" {} ", title_of(&opts)).into()),
        focusable: false,
        enter: false,
        zindex: 80,
        syntax: opts.syntax.clone(),
        ..Default::default()
    })?
    .show({
        let signal = signal.clone();
        move || Padding::symmetric(padding, 0, Text::new(signal.get()).wrap(Wrap::Word).align(align))
    })?;

    style(&surface, &opts);
    let clock_started = !opts.timeout_from_shown;
    let timer = if clock_started { start_timer(id, &opts)? } else { None };

    install_resize_hook();
    TOASTS.with(|t| t.borrow_mut().push(Toast { id, surface, msg: signal, opts, timer, clock_started }));
    restack();
    Ok(NotifyHandle { id })
}

/// The timeout timer, when the toast has one.
fn start_timer(id: u64, opts: &NotifyOptions) -> Result<Option<Timer>> {
    match opts.timeout_ms {
        Some(ms) => Ok(Some(Timer::once(ms.max(100), move || expire(id))?)),
        None => Ok(None),
    }
}

/// The timeout is over: dismiss the toast, unless it is kept (then look
/// again in a moment).
fn expire(id: u64) {
    let keep =
        TOASTS.with(|t| t.borrow().iter().find(|toast| toast.id == id).and_then(|toast| toast.opts.keep.clone()));
    if !keep.is_some_and(|k| (k.0)()) {
        dismiss_id(id);
        return;
    }
    let Ok(timer) = Timer::once(KEEP_RECHECK_MS, move || expire(id)) else {
        dismiss_id(id);
        return;
    };
    let old = TOASTS
        .with(|t| t.borrow_mut().iter_mut().find(|toast| toast.id == id).and_then(|toast| toast.timer.replace(timer)));
    drop(old);
}

/// Level-colored border/title on the toast's current window (re-applied
/// whenever a hidden toast gets a new window).
fn style(surface: &Surface, opts: &NotifyOptions) {
    if let Some(win) = surface.popup().window() {
        let hl = opts.hl.as_deref().unwrap_or(opts.level.hl());
        let _ = win.set_option(
            "winhighlight",
            format!(
                "Normal:{n},NormalFloat:{n},FloatBorder:{b},FloatTitle:{b},FloatFooter:{b}",
                n = opts.text_hl.as_deref().unwrap_or(groups::NORMAL),
                b = hl
            ),
        );
    }
}

/// Re-anchor the stack whenever the editor is resized or another tab page
/// is entered (floats belong to one tab page) — one hook for all toasts,
/// installed with the first one.
fn install_resize_hook() {
    if RESIZE_HOOK.with(|h| h.replace(true)) {
        return;
    }
    if nvim::autocmd(&["VimResized", "TabEnter"], None, None, |_| restack()).is_err() {
        RESIZE_HOOK.with(|h| h.set(false));
    }
}

/// Dismiss every visible toast.
pub fn dismiss_all() {
    // Take the toasts out before dropping them: closing a toast runs
    // `WinClosed`/`BufWipeout` autocmds synchronously, and those may call
    // `notify` (which needs the list).
    let gone = TOASTS.with(|t| std::mem::take(&mut *t.borrow_mut()));
    drop(gone); // drop = close + free
}

fn dismiss_id(id: u64) {
    let gone: Vec<Toast> = TOASTS.with(|t| {
        let mut toasts = t.borrow_mut();
        let (gone, keep) = std::mem::take(&mut *toasts).into_iter().partition(|toast| toast.id == id);
        *toasts = keep;
        gone
    });
    if gone.is_empty() {
        return;
    }
    drop(gone); // outside the borrow, as in `dismiss_all`
    restack();
}

/// Re-anchor the stacks in their corners, in stack order. Toasts there is no
/// room for (above the command line, or the other stack) are hidden until
/// there is; the first one of each is always shown.
fn restack() {
    let Ok((cols, lines)) = editor_size() else { return };
    let cmdheight: i64 = lua::get_option("cmdheight").unwrap_or(1);
    let bottom = lines as i64 - cmdheight.max(0);
    let statusline = match lua::get_option::<i64>("laststatus").unwrap_or(2) {
        0 => 0,
        1 => i64::from(
            wl_nvim::TabPage::current().windows().is_ok_and(|w| w.iter().filter(|w| !w.is_float()).count() > 1),
        ),
        _ => 1,
    };
    // Snapshot, then release the borrow: moving/hiding/opening windows runs
    // autocmds that may re-enter `notify`/`dismiss`.
    let mut stack: Vec<(u64, Surface, String, NotifyOptions)> = TOASTS.with(|t| {
        t.borrow()
            .iter()
            .map(|toast| (toast.id, toast.surface.clone(), toast.msg.get_untracked(), toast.opts.clone()))
            .collect()
    });
    let oldest_first = ORDER.with(Cell::get) == Order::OldestFirst;
    stack.sort_by(|a, b| {
        let by_age = if oldest_first { a.0.cmp(&b.0) } else { b.0.cmp(&a.0) };
        b.3.rank.cmp(&a.3.rank).then(by_age)
    });
    let mut shown = Vec::new();
    // The lines left to both.
    let (mut top, mut low) = (1, bottom);
    for corner in [Corner::BottomRight, Corner::TopRight] {
        let mut first = true;
        let mut full = false;
        for (id, surface, msg, opts) in stack.iter().filter(|t| t.3.corner == corner) {
            let f = fit(msg, opts, cols as u16);
            let (frame_cols, frame_rows) = opts.border.frame();
            let rows = (f.rows + frame_rows) as i64;
            if first && corner == Corner::BottomRight {
                low -= statusline;
            }
            full = full || (!first && top + rows > low);
            first = false;
            if full {
                surface.hide();
                continue;
            }
            let row = match corner {
                Corner::TopRight => {
                    top += rows;
                    top - rows
                },
                Corner::BottomRight => {
                    low -= rows;
                    low.max(0)
                },
            };
            place(surface, opts, f, row as f64, cols as f64 - frame_cols as f64);
            shown.push(*id);
        }
    }
    start_clocks(&shown);
}

/// Show a toast at `row`, its right edge a cell from `cols`.
fn place(surface: &Surface, opts: &NotifyOptions, f: Fit, row: f64, cols: f64) {
    // Shown on another tab page: bring it to this one.
    if surface.is_visible() && !on_this_tab(surface) {
        surface.hide();
    }
    let popup = surface.popup();
    let footer = opts.more.as_ref().filter(|_| f.cut > 0).map(|m| m.replace("{}", &f.cut.to_string()));
    let _ = popup.set_footer(footer);
    if popup.inner_size().ok() != Some((f.width, f.rows as u16)) {
        let _ = popup.set_size(Size::cells(f.width as u32, f.rows));
        surface.sync_size();
    }
    if let Ok((w, _)) = popup.inner_size() {
        let col = (cols - w as f64 - 1.0).max(0.0);
        let _ = popup.set_position(Position::At { row, col });
    }
    if !surface.is_visible() && surface.reopen().is_ok() {
        style(surface, opts);
    }
}

/// Start the timeout of the toasts among `shown` that wait to be shown for
/// it (`timeout_from_shown`). The timers are made outside the borrow.
fn start_clocks(shown: &[u64]) {
    let waiting: Vec<(u64, NotifyOptions)> = TOASTS.with(|t| {
        t.borrow()
            .iter()
            .filter(|toast| !toast.clock_started && shown.contains(&toast.id))
            .map(|toast| (toast.id, toast.opts.clone()))
            .collect()
    });
    for (id, opts) in waiting {
        let Ok(timer) = start_timer(id, &opts) else { continue };
        TOASTS.with(|t| {
            if let Some(toast) = t.borrow_mut().iter_mut().find(|toast| toast.id == id) {
                toast.timer = timer;
                toast.clock_started = true;
            }
        });
    }
}

fn on_this_tab(surface: &Surface) -> bool {
    let Some(win) = surface.popup().window() else { return false };
    win.tabpage().is_ok_and(|t| t == wl_nvim::TabPage::current())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_toasts_keep_their_width() {
        let f = fit("short", &NotifyOptions::default(), 200);
        assert_eq!(f, Fit { width: 40, rows: 1, cut: 0 });
    }

    #[test]
    fn grows_to_the_longest_line_within_bounds() {
        let o = NotifyOptions { width: 20, max_width: Some(30), padding: 1, ..Default::default() };
        // 24 cells + 2 of padding.
        assert_eq!(fit(&"x".repeat(24), &o, 200).width, 26);
        assert_eq!(fit(&"x".repeat(50), &o, 200).width, 30);
        assert_eq!(fit("x", &o, 200).width, 20);
        // Never wider than the editor allows.
        assert_eq!(fit(&"x".repeat(50), &o, 24).width, 20);
    }

    #[test]
    fn rows_are_capped_and_counted() {
        let o = NotifyOptions { max_rows: Some(2), ..Default::default() };
        assert_eq!(fit("a\nb\nc\nd", &o, 200), Fit { width: 40, rows: 2, cut: 2 });
    }
}
