//! `Picker` — a list you narrow by typing, built from ab-nui's widgets: a
//! prompt over a [`List`], in a float. The query is [fuzzy](crate::fuzzy)
//! (fzf syntax, smart case, as in seek's modes): the items it matches, best
//! first, the matched characters highlighted.
//!
//! Keys (in the prompt): `<Down>`/`<C-n>`/`<C-j>`/`<Tab>` and
//! `<Up>`/`<C-p>`/`<C-k>`/`<S-Tab>` move, `<CR>` chooses, `<Esc>`/`<C-c>`
//! cancel. A click selects an item, a double click chooses it.
//!
//! With a [preview](Picker::preview), a buffer about the selected item shows
//! below the list; `<C-d>`/`<C-u>` scroll it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use wp_ui::Result;
use wp_ui::geometry::{Position, Size};
use wp_ui::nvim::{self, Border, Buffer, Extmark, Namespace, TitlePos, Window, WindowOptions};
use wp_ui::text::{Line, Span};
use wp_ui::theme::groups;
use wp_ui::view::{
    BufferInput, Column, CrossAxis, Divider, EmbedOptions, EmbeddedWindow, Expanded, List, ListState, SizedBox,
    Surface, Text,
};
use wp_ui::widget::{MenuItem, PopupOptions};

use crate::fuzzy::{Pattern, Scratch};

/// Builder/configuration for a [`Picker`].
pub struct PickerOptions {
    pub title: Option<String>,
    /// The whole float: the prompt row, a rule and the list.
    pub size: Size,
    pub position: Position,
    pub border: Border,
    /// Shown in the empty prompt.
    pub placeholder: String,
}

impl Default for PickerOptions {
    fn default() -> Self {
        Self {
            title: None,
            size: Size::ratio(0.5, 0.5),
            position: Position::Center,
            border: Border::Rounded,
            placeholder: "Filter…".into(),
        }
    }
}

/// What a [`Picker`] shows about an item: a buffer, at a place in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preview {
    /// Never deleted by the picker: one made for this has `bufhidden=wipe`.
    pub buf: Buffer,
    /// (1-based row, 0-based byte column) to bring into view.
    pub at: Option<(usize, usize)>,
    /// The end of what is at `at` (exclusive), to highlight it.
    pub to: Option<(usize, usize)>,
}

type PreviewFn<T> = Box<dyn Fn(&T) -> Option<Preview>>;

/// A list narrowed by typing.
pub struct Picker<T: Clone + 'static> {
    items: Vec<MenuItem<T>>,
    opts: PickerOptions,
    preview: Option<(u16, PreviewFn<T>)>,
}

/// The items `query` matches, best first (ties keep their order): their
/// indices into `labels`. An empty query matches everything, in order.
pub fn rank(labels: &[String], query: &str) -> Vec<usize> {
    let pattern = Pattern::parse(query);
    let mut scratch = Scratch::default();
    let mut scored: Vec<(i64, usize)> = labels
        .iter()
        .enumerate()
        .filter_map(|(i, l)| pattern.score(l, &mut scratch).map(|s| (s, i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| i).collect()
}

/// `label` with the characters `query` matched in [`groups::MATCH`].
pub fn highlight(label: &str, query: &str) -> Line {
    let hits = Pattern::parse(query).positions(label);
    let mut line = Line::empty();
    let mut run = String::new();
    let mut in_match = false;
    for (n, c) in label.chars().enumerate() {
        let hit = hits.binary_search(&n).is_ok();
        if hit != in_match && !run.is_empty() {
            let text = std::mem::take(&mut run);
            line.spans.push(if in_match { Span::hl(text, groups::MATCH) } else { Span::raw(text) });
        }
        in_match = hit;
        run.push(c);
    }
    if !run.is_empty() {
        line.spans.push(if in_match { Span::hl(run, groups::MATCH) } else { Span::raw(run) });
    }
    line
}

impl<T: Clone + 'static> Picker<T> {
    pub fn new(items: Vec<MenuItem<T>>, opts: PickerOptions) -> Self {
        Self { items, opts, preview: None }
    }

    /// Show what `f` gives for the selected item below the list, which then
    /// takes `rows` rows and leaves the rest to it. `f` runs each time
    /// another item is selected.
    pub fn preview(mut self, rows: u16, f: impl Fn(&T) -> Option<Preview> + 'static) -> Self {
        self.preview = Some((rows.max(1), Box::new(f)));
        self
    }

    /// Open the picker. `on_done` is called exactly once, after it has
    /// closed: with the chosen value, or `None` when it is cancelled (`<Esc>`,
    /// `<C-c>`, the cursor leaving its prompt, the prompt closed some other
    /// way).
    pub fn open(self, on_done: impl Fn(Option<T>) + 'static) -> Result<()> {
        let labels: Rc<Vec<String>> = Rc::new(self.items.iter().map(|i| i.label.clone()).collect());
        let values: Vec<T> = self.items.into_iter().map(|i| i.value).collect();
        let opts = self.opts;
        let previewer = self.preview.map(|(rows, f)| {
            let values = values.clone();
            Previewer { rows, of: Box::new(move |i| f(values.get(i)?)), shown: RefCell::default() }
        });
        let previewer = previewer.map(Rc::new);
        let input = BufferInput::new()?.placeholder(opts.placeholder).start_insert(true);
        let query = input.value();
        let list = ListState::new();

        // Exactly once, outside whatever callback ends it (closing windows
        // from inside their own key maps and autocmds is not safe).
        let surface: Rc<RefCell<Option<Surface>>> = Rc::new(RefCell::new(None));
        let fired = Rc::new(Cell::new(false));
        let finish: Rc<dyn Fn(Option<usize>)> = {
            let surface = surface.clone();
            let on_done = Rc::new(on_done);
            Rc::new(move |idx: Option<usize>| {
                if fired.replace(true) {
                    return;
                }
                // Leave the prompt's insert mode before answering, not after:
                // it moves the cursor back one, in what the answer opened.
                if idx.is_some() && nvim::mode().starts_with('i') {
                    let _ = wp_ui::lua::cmd("stopinsert");
                }
                let (surface, on_done) = (surface.clone(), on_done.clone());
                let value = idx.and_then(|i| values.get(i).cloned());
                let _ = nvim::schedule(move || {
                    if let Some(s) = surface.borrow_mut().take() {
                        s.close();
                    }
                    on_done(value);
                });
            })
        };

        // What the query matches, best first (indices into `labels`). The
        // list shows them in this order: its selection is a position here.
        let ranked = {
            let (labels, query) = (labels.clone(), query.clone());
            move || rank(&labels, &query.get_untracked())
        };

        // Prompt keys.
        let step = {
            let (list, ranked) = (list.clone(), ranked.clone());
            move |forward: bool| {
                let n = ranked().len();
                if n == 0 {
                    return;
                }
                let pos = list.selected.get_untracked().min(n - 1);
                list.selected.set(if forward { (pos + 1) % n } else { (pos + n - 1) % n });
            }
        };
        for lhs in ["<Down>", "<C-n>", "<C-j>", "<Tab>"] {
            let step = step.clone();
            input.on_key(&["i", "n"], lhs, move || step(true))?;
        }
        for lhs in ["<Up>", "<C-p>", "<C-k>", "<S-Tab>"] {
            let step = step.clone();
            input.on_key(&["i", "n"], lhs, move || step(false))?;
        }
        {
            let (list, ranked, finish) = (list.clone(), ranked.clone(), finish.clone());
            let (labels, query, prompt) = (labels.clone(), query.clone(), input.buffer());
            input.on_key(&["i", "n"], "<CR>", move || {
                // Pressed right after typing, before the list has followed:
                // the best match for what is typed.
                let typed = prompt.line(0).ok().flatten().unwrap_or_default();
                if typed != query.get_untracked() {
                    if let Some(&i) = rank(&labels, &typed).first() {
                        finish(Some(i));
                    }
                    return;
                }
                // Nothing matches: nothing to choose.
                if let Some(&i) = ranked().get(list.selected.get_untracked()) {
                    finish(Some(i));
                }
            })?;
        }
        for lhs in ["<Esc>", "<C-c>"] {
            let finish = finish.clone();
            input.on_key(&["i", "n"], lhs, move || finish(None))?;
        }
        if let Some(p) = &previewer {
            for (lhs, down) in [("<C-d>", true), ("<C-u>", false)] {
                let p = p.clone();
                input.on_key(&["i", "n"], lhs, move || p.scroll(down))?;
            }
        }
        // Left (another window clicked) or closed from elsewhere: cancelled.
        {
            let on_close = finish.clone();
            input.embedded().on_close(move || on_close(None));
            let finish = finish.clone();
            nvim::buf_autocmd(&["WinLeave"], input.buffer(), None, move || finish(None))?;
        }

        let popup = PopupOptions {
            title: opts.title.map(Into::into),
            title_pos: TitlePos::Center,
            size: opts.size,
            position: opts.position,
            border: opts.border,
            // The cursor lives in the prompt.
            focusable: false,
            enter: false,
            ..Default::default()
        };
        let last_query: RefCell<Option<String>> = RefCell::new(None);
        let shown = Surface::float(popup)?.hide_on_esc(false).show(move || {
            let q = query.get(); // typing re-ranks
            // A new query starts at its best match.
            if last_query.borrow().as_deref() != Some(q.as_str()) {
                list.selected.set_silent(0);
                list.offset.set_silent(0);
                *last_query.borrow_mut() = Some(q.clone());
            }
            let ranked = Rc::new(rank(&labels, &q));
            let (labels, finish, chosen) = (labels.clone(), finish.clone(), ranked.clone());
            let prompt = wp_ui::row![Text::new(" ❯ ").fg(groups::PROMPT), Expanded::new(input.widget())];
            let rule = || Divider::new().fg(groups::BORDER);
            let items = List::with_render(ranked.to_vec(), &list, move |&i, _| highlight(&labels[i], &q))
                .scrollbar(false)
                .mouse_select(true)
                .on_select(move |pos| {
                    if let Some(&i) = chosen.get(pos) {
                        finish(Some(i));
                    }
                });
            let view: Column = match &previewer {
                None => wp_ui::col![prompt, rule(), Expanded::new(items)],
                Some(p) => {
                    let below = p.show(ranked.get(list.selected.get()).copied());
                    let below = match below {
                        Some(win) => Expanded::new(win.widget()),
                        None => Expanded::new(Text::new("  No preview").fg(groups::MUTED)),
                    };
                    wp_ui::col![prompt, rule(), SizedBox::new(u16::MAX, p.rows).child(items), rule(), below]
                },
            };
            // The selection bar spans the float's full width.
            view.cross(CrossAxis::Stretch)
        })?;
        *surface.borrow_mut() = Some(shown);
        Ok(())
    }
}

/// The preview of a [`Picker`], and the item it is of.
struct Previewer {
    rows: u16,
    of: Box<dyn Fn(usize) -> Option<Preview>>,
    shown: RefCell<Option<(usize, Option<EmbeddedWindow>)>>,
}

impl Previewer {
    /// The window showing item `i`: the same one while it stays selected.
    /// The one before it, no longer in the picker's view, is closed with it.
    fn show(&self, i: Option<usize>) -> Option<EmbeddedWindow> {
        let Some(i) = i else {
            self.shown.take();
            return None;
        };
        if let Some((shown, win)) = &*self.shown.borrow()
            && *shown == i
        {
            return win.clone();
        }
        let win = (self.of)(i).and_then(|p| preview_window(p).ok());
        *self.shown.borrow_mut() = Some((i, win.clone()));
        win
    }

    /// Scroll by half a page.
    fn scroll(&self, down: bool) {
        let win = self.shown.borrow().as_ref().and_then(|(_, w)| w.as_ref()?.window());
        if let Some(win) = win {
            let half = (win.height().unwrap_or(2) as i64 / 2).max(1);
            let _ = win.scroll_lines(if down { half } else { -half });
        }
    }
}

fn preview_window(p: Preview) -> Result<EmbeddedWindow> {
    let window = WindowOptions { wrap: Some(false), foldenable: Some(false), ..WindowOptions::bare() };
    let win = EmbeddedWindow::with_buffer(p.buf, EmbedOptions { window, ..Default::default() })?;
    if let Some((row, col)) = p.at {
        if let Some((end_row, end_col)) = p.to {
            let mark = Extmark {
                end_row: Some(end_row.saturating_sub(1)),
                end_col: Some(end_col),
                hl_group: Some(groups::CODE_MATCH.into()),
                priority: Some(200),
                ..Default::default()
            };
            let ns = Namespace::create("seek_picker_preview");
            let _ = p.buf.clear_namespace(ns, ..);
            let _ = p.buf.set_extmark(ns, row.saturating_sub(1), col, &mark);
        }
        win.on_open(move |w: Window| {
            let _ = w.view_line(Some(row));
        });
    }
    Ok(win)
}

#[cfg(test)]
mod tests {
    use super::{highlight, rank};
    use wp_ui::theme::groups;

    fn labels(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn marked(label: &str, query: &str) -> String {
        highlight(label, query)
            .spans
            .into_iter()
            .map(|s| if s.hl.as_deref() == Some(groups::MATCH) { format!("[{}]", s.text) } else { s.text })
            .collect()
    }

    #[test]
    fn fuzzy_queries_match_across_the_path_best_first() {
        let l = labels(&["~/codeDNA/source-code/comprehensive-rust", "~/codeDNA/work/opensource/neovim/Abstract", "~"]);
        assert_eq!(rank(&l, "coab").first(), Some(&1));
        assert!(!rank(&l, "coab").contains(&2));
        assert_eq!(rank(&l, ""), vec![0, 1, 2]);
        assert_eq!(rank(&l, "rust !abs"), vec![0]);
    }

    #[test]
    fn the_matched_characters_are_highlighted() {
        assert_eq!(marked("abc", ""), "abc");
        assert_eq!(marked("~/neovim/Abstract", "'Abs"), "~/neovim/[Abs]tract");
        assert!(marked("~/codeDNA/work/opensource/neovim/Abstract", "coab").contains("[Ab]"));
    }
}
