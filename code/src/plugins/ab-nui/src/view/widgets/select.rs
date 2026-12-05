//! `Select` — a dropdown. Closed it shows `▾ value`; open, it paints its
//! option list as a [`Cx::overlay`] above the surrounding widgets. Opt-in:
//! a border around the list ([`Select::bordered`]) and a filter typed while
//! it is open ([`Select::searchable`]).

use std::rc::Rc;

use crate::reactive::Signal;
use crate::text::{Line, display_width, truncate_line};
use crate::theme::groups;
use crate::view::canvas::Canvas;
use crate::view::widget::{Area, Constraints, Cx, Key, Size, Widget};

/// The signals a [`Select`] needs across rebuilds.
#[derive(Clone)]
pub struct SelectState {
    pub selected: Signal<usize>,
    pub open: Signal<bool>,
    /// The row highlighted while the dropdown is open (among the options
    /// the filter keeps).
    hover: Signal<usize>,
    /// What has been typed to filter the options ([`Select::searchable`]).
    query: Signal<String>,
}

impl SelectState {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            selected: Signal::new(0),
            open: Signal::new(false),
            hover: Signal::new(0),
            query: Signal::new(String::new()),
        }
    }
}

/// The options (their indices) whose text holds `query`, any case.
fn matching(options: &[String], query: &str) -> Vec<usize> {
    let q = query.to_lowercase();
    (0..options.len()).filter(|&i| q.is_empty() || options[i].to_lowercase().contains(&q)).collect()
}

/// A dropdown select. Focused: `<CR>`/`<Space>` opens; open: `j`/`k` move,
/// `<CR>` chooses, `<Esc>` closes (consumed — the surface stays up).
/// Searchable, typing filters the options instead: `<BS>`/`<C-u>` edit the
/// filter, `<Down>`/`<Up>` (or `<C-n>`/`<C-p>`, `<C-j>`/`<C-k>`) move.
/// Open, `<Tab>`/`<S-Tab>` move in the list too.
pub struct Select {
    options: Vec<String>,
    state: SelectState,
    on_change: Rc<dyn Fn(usize)>,
    bordered: bool,
    searchable: bool,
}

impl Select {
    pub fn new(options: Vec<String>, state: &SelectState) -> Self {
        Self { options, state: state.clone(), on_change: Rc::new(|_| {}), bordered: false, searchable: false }
    }
    pub fn on_change(mut self, f: impl Fn(usize) + 'static) -> Self {
        self.on_change = Rc::new(f);
        self
    }
    /// Draw the open list in a rounded box. Off by default.
    pub fn bordered(mut self, on: bool) -> Self {
        self.bordered = on;
        self
    }
    /// Filter the open list by what is typed (shown on its first row). Off
    /// by default.
    pub fn searchable(mut self, on: bool) -> Self {
        self.searchable = on;
        self
    }

    fn widest(&self) -> u16 {
        self.options.iter().map(|o| display_width(o)).max().unwrap_or(0)
    }
}

/// Where the open dropdown goes for an anchor at `anchor` (root-canvas
/// coordinates) on a `full` canvas: `(x0, y0, w, h)`. Below the anchor when the
/// options fit there (or there is at least as much room below as above),
/// otherwise above it.
fn dropdown_rect(anchor: Area, full: Area, n: usize, widest: u16) -> (u16, u16, u16, u16) {
    let n = n.min(u16::MAX as usize) as u16;
    let w = widest.saturating_add(4).min(full.w);
    let room_below = full.h.saturating_sub(anchor.y.saturating_add(1));
    let room_above = anchor.y.min(full.h);
    let (y0, h) = if n <= room_below || room_below >= room_above {
        (anchor.y.saturating_add(1), n.min(room_below))
    } else {
        let h = n.min(room_above);
        (anchor.y - h, h)
    };
    let x0 = anchor.x.min(full.w.saturating_sub(w));
    (x0, y0, w, h)
}

/// The first option shown in a dropdown `h` rows tall so `hover` is visible.
fn dropdown_top(hover: usize, n: usize, h: usize) -> usize {
    if h == 0 { 0 } else { hover.saturating_sub(h - 1).min(n.saturating_sub(h)) }
}

impl Widget for Select {
    fn measure(&self, c: Constraints) -> Size {
        c.clamp(Size::new(self.widest().saturating_add(2), 1))
    }

    fn paint(&self, cx: &mut Cx, area: Area, canvas: &mut Canvas) {
        let focused = cx.will_focus();
        let n = self.options.len();
        let selected = self.state.selected.get().min(n.saturating_sub(1));
        let open = self.state.open.get();

        let label = self.options.get(selected).cloned().unwrap_or_default();
        let hl = if focused { groups::SELECTION } else { groups::FIELD };
        canvas.put_str_clipped(area.x, area.y, area.w, &format!("▾ {label}"), Some(Rc::from(hl)));

        // The dropdown list, painted above everything after the main tree.
        // Overlays paint on the root canvas, so the anchor is mapped to
        // on-screen coordinates (it may sit on a scrolled, offscreen canvas).
        if open && n > 0 {
            let options = self.options.clone();
            let (hover, query) = (self.state.hover.clone(), self.state.query.clone());
            let (bordered, searchable) = (self.bordered, self.searchable);
            let widest = self.widest().max(if searchable { 16 } else { 0 });
            let screen = canvas.screen_map();
            let (pick_state, pick_change) = (self.state.clone(), self.on_change.clone());
            cx.overlay(move |cx, full, canvas| {
                // Scrolled out of view: no dropdown either.
                let Some(anchor) = screen.map(area) else { return };
                let q = query.get(); // tracked: typing repaints
                let shown = matching(&options, &q);
                let side = u16::from(bordered);
                // Rows around the list: the borders, the filter and its rule.
                let chrome = 2 * side + if searchable { 1 + side } else { 0 };
                let rows = shown.len().max(1) + chrome as usize;
                let (x0, y0, w, h) = dropdown_rect(anchor, full, rows, widest.saturating_add(2 * side));
                let list_h = h.saturating_sub(chrome);
                let border = Some(Rc::<str>::from(groups::BORDER));
                if bordered && w >= 2 && h >= 2 {
                    let (x1, y1) = (x0 + w - 1, y0 + h - 1);
                    for y in y0..=y1 {
                        canvas.put_str_clipped(x0, y, w, &" ".repeat(w as usize), Some(Rc::from(groups::FIELD)));
                        canvas.set(x0, y, '│', border.clone());
                        canvas.set(x1, y, '│', border.clone());
                    }
                    for x in x0..=x1 {
                        canvas.set(x, y0, '─', border.clone());
                        canvas.set(x, y1, '─', border.clone());
                    }
                    canvas.set(x0, y0, '╭', border.clone());
                    canvas.set(x1, y0, '╮', border.clone());
                    canvas.set(x0, y1, '╰', border.clone());
                    canvas.set(x1, y1, '╯', border.clone());
                }
                let (lx, lw) = (x0 + side, w.saturating_sub(2 * side));
                let mut y = y0 + side;
                if searchable {
                    let text = format!(" › {q}");
                    canvas.put_str_clipped(
                        lx,
                        y,
                        lw,
                        &format!("{text:<width$}", width = lw as usize),
                        Some(Rc::from(groups::FIELD)),
                    );
                    let cursor_x = lx + display_width(&text);
                    if cursor_x < lx + lw {
                        canvas.set(cursor_x, y, ' ', Some(Rc::from(groups::CURSOR)));
                    }
                    y += 1;
                    if bordered {
                        canvas.set(x0, y, '├', border.clone());
                        canvas.set(x0 + w - 1, y, '┤', border.clone());
                        for x in lx..lx + lw {
                            canvas.set(x, y, '─', border.clone());
                        }
                        y += 1;
                    }
                }
                if shown.is_empty() {
                    let text = format!(" {:<width$}", "no match", width = lw.saturating_sub(1) as usize);
                    canvas.put_str_clipped(lx, y, lw, &text, Some(Rc::from(groups::MUTED)));
                    return;
                }
                let cur = hover.get().min(shown.len() - 1); // tracked: moving the hover repaints
                let top = dropdown_top(cur, shown.len(), list_h as usize);
                let inner = lw.saturating_sub(2);
                for (row, at) in (top..shown.len().min(top + list_h as usize)).enumerate() {
                    let hl = if at == cur { groups::SELECTION } else { groups::FIELD };
                    // Pad/truncate by display width, not chars.
                    let label = truncate_line(&Line::raw(options[shown[at]].as_str()), inner);
                    let pad = " ".repeat(inner.saturating_sub(label.width()) as usize);
                    let text = format!(" {}{pad} ", label.text());
                    canvas.put_str_clipped(lx, y + row as u16, lw, &text, Some(Rc::from(hl)));
                    // A click on the row picks it.
                    let (state, on_change, i) = (pick_state.clone(), pick_change.clone(), shown[at]);
                    cx.on_click(
                        canvas.screen_map(),
                        Area { x: lx, y: y + row as u16, w: lw, h: 1 },
                        Rc::new(move |_| {
                            state.selected.set(i);
                            state.open.set(false);
                            on_change(i);
                        }),
                    );
                }
            });
        }

        // One focusable that behaves differently while open.
        let state = self.state.clone();
        let on_change = self.on_change.clone();
        let options = self.options.clone();
        let searchable = self.searchable;
        let id = cx.register(
            area,
            Rc::new(move |k| {
                if n == 0 {
                    return false;
                }
                if state.open.get_untracked() {
                    let shown = matching(&options, &state.query.get_untracked());
                    let m = shown.len();
                    let cur = state.hover.get_untracked().min(m.saturating_sub(1));
                    let down = |cur: usize| if m == 0 { 0 } else { (cur + 1) % m };
                    let up = |cur: usize| if m == 0 { 0 } else { (cur + m - 1) % m };
                    match k {
                        // `<Tab>` too: while the list is open it moves in the
                        // list (focus moving on would leave it hanging open).
                        Key::Down | Key::Tab | Key::Ctrl('n') | Key::Ctrl('j') => state.hover.set(down(cur)),
                        Key::Up | Key::BackTab | Key::Ctrl('p') | Key::Ctrl('k') => state.hover.set(up(cur)),
                        Key::Char('j') if !searchable => state.hover.set(down(cur)),
                        Key::Char('k') if !searchable => state.hover.set(up(cur)),
                        Key::Enter => {
                            if let Some(&i) = shown.get(cur) {
                                state.selected.set(i);
                                state.open.set(false);
                                on_change(i);
                            }
                        },
                        Key::Char(' ') if !searchable => {
                            if let Some(&i) = shown.get(cur) {
                                state.selected.set(i);
                                state.open.set(false);
                                on_change(i);
                            }
                        },
                        Key::Char(c) if searchable => {
                            state.query.update(|q| q.push(c));
                            state.hover.set(0);
                        },
                        Key::Backspace if searchable => {
                            state.query.update(|q| {
                                q.pop();
                            });
                            state.hover.set(0);
                        },
                        Key::Ctrl('u') | Key::Ctrl('w') if searchable => {
                            state.query.set(String::new());
                            state.hover.set(0);
                        },
                        Key::Esc => state.open.set(false),
                        _ => return false,
                    }
                    true
                } else {
                    match k {
                        Key::Enter | Key::Char(' ') => {
                            state.query.set_silent(String::new());
                            state.hover.set(state.selected.get_untracked().min(n - 1));
                            state.open.set(true);
                            true
                        },
                        _ => false,
                    }
                }
            }),
        );
        // A click on the box opens the list, or closes it.
        let state = self.state.clone();
        cx.clickable(canvas.screen_map(), area, id, move |_| {
            if n == 0 {
                return;
            }
            if state.open.get_untracked() {
                state.open.set(false);
            } else {
                state.query.set_silent(String::new());
                state.hover.set(state.selected.get_untracked().min(n - 1));
                state.open.set(true);
            }
        });
    }
}
