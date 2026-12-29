//! The windows of the lists: what they show, and their keys.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use wl_nvim::extmark::Namespace;
use wl_nvim::{Buffer, KeymapOpts, Mode, SplitDir, TabPage, WinConfig, Window, vimscript};
use wp_ui::Result;
use wp_ui::nvim::WindowOptions;
use wp_ui::nvim::render::{Renderer, Row as Painted};
use wp_ui::text::{Line, Span};
use wp_ui::theme::groups;

use crate::place::{self, How};
use crate::setup::{config, inform, report};
use crate::sources::{self, Item, List, SEVERITIES};
use crate::stack::Stack;
use crate::tree::{self, Node, Row};
use crate::{help, preview};

pub const FILETYPE: &str = "abstract_lists";

/// A list on screen.
struct View {
    list: List,
    win: Window,
    renderer: Renderer,
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    /// All that is in it, and what of that is wanted.
    all: Vec<Node<Item>>,
    shown: Vec<Node<Item>>,
    rows: Vec<Row>,
    closed: HashSet<String>,
    /// Only those of this severity.
    severity: Option<u8>,
    /// Only those in the current file.
    here: bool,
    /// Not kept up to date.
    still: bool,
    /// The buffer it is about, and the word (LSP).
    about: Option<Buffer>,
    word: String,
}

/// What was closed in a list, and what its cursor was on.
type Left = (HashSet<String>, Option<String>);

/// What the language server was last asked about.
type Asked = (Buffer, u64, (usize, usize));

thread_local! {
    static VIEWS: RefCell<Vec<Rc<View>>> = const { RefCell::new(Vec::new()) };
    /// The last question of each list: answers to others come late.
    static ASKED: RefCell<HashMap<List, u64>> = RefCell::default();
    static ASKED_LSP: Cell<Option<Asked>> = const { Cell::new(None) };
    /// What was closed, and where the cursor was, in those closed since.
    static LEFT: RefCell<HashMap<List, Left>> = RefCell::default();
    /// Show the place the cursor is on.
    static PREVIEW: Cell<bool> = const { Cell::new(true) };
}

fn get(list: List) -> Option<Rc<View>> {
    VIEWS.with_borrow(|v| v.iter().find(|v| v.list == list && v.win.is_valid()).cloned())
}

fn of_window(win: Window) -> Option<Rc<View>> {
    VIEWS.with_borrow(|v| v.iter().find(|v| v.win == win).cloned())
}

pub fn is_list(win: Window) -> bool {
    VIEWS.with_borrow(|v| v.iter().any(|v| v.win == win))
}

pub fn any() -> bool {
    VIEWS.with_borrow(|v| !v.is_empty())
}

pub fn set_preview(on: bool) {
    PREVIEW.set(on);
    if !on {
        preview::hide();
    }
}

pub fn previews() -> bool {
    PREVIEW.get()
}

// ---- Opening and closing ----------------------------------------------------

/// Open a list, or close it when it is open here.
pub fn toggle(list: List) -> Result<()> {
    match get(list).filter(|v| in_this_tab(v)) {
        Some(_) => close(list),
        None => open(list),
    }
}

fn in_this_tab(view: &View) -> bool {
    view.win.tabpage().is_ok_and(|t| t == TabPage::current())
}

/// Open a list; when there is nothing in it, say so instead.
pub fn open(list: List) -> Result<()> {
    if let Some(view) = get(list) {
        if in_this_tab(&view) {
            return if list.beside() { Ok(()) } else { Ok(view.win.focus()?) };
        }
        close(list)?;
    }
    place::main_or_new()?;
    ask(list)
}

/// Close a list.
pub fn close(list: List) -> Result<()> {
    // Not to come back with a late answer.
    ASKED.with_borrow_mut(|a| *a.entry(list).or_default() += 1);
    let Some(view) = get(list) else { return Ok(()) };
    let left = (view.state.borrow().closed.clone(), view.at_cursor());
    LEFT.with_borrow_mut(|l| l.insert(list, left));
    if Window::current() == view.win {
        preview::hide();
        // The last window can't close.
        place::main_or_new()?.focus()?;
    }
    forget(view.win);
    Ok(view.win.close(true)?)
}

fn forget(win: Window) {
    VIEWS.with_borrow_mut(|v| v.retain(|v| v.win != win));
}

/// Windows were closed: ours may be among them, or be all that is left.
pub fn after_window_closed() {
    VIEWS.with_borrow_mut(|v| v.retain(|v| v.win.is_valid()));
    let wins: Vec<Window> = TabPage::current().windows().unwrap_or_default();
    let (ours, others): (Vec<_>, Vec<_>) = wins.into_iter().filter(|w| !w.is_float()).partition(|w| is_list(*w));
    let is_side = |w: &Window| {
        w.option::<bool>("winfixwidth").unwrap_or(false)
            && w.buffer().and_then(|b| b.buftype()).is_ok_and(|t| t == wl_nvim::Buftype::Nofile)
    };
    if ours.is_empty() || !others.iter().all(is_side) {
        return;
    }
    if others.is_empty() {
        // The tab goes, Neovim with it when it is the last one.
        ours.into_iter().for_each(forget);
        let _ = vimscript::command(if TabPage::count() > 1 { "tabclose" } else { "qall" });
        return;
    }
    // A sidebar decides for itself.
    for win in ours {
        forget(win);
        let _ = win.close(true);
    }
}

/// Ask for what is in `list`; an answer opens it, or updates it.
fn ask(list: List) -> Result<()> {
    let Some(main) = place::main() else { return Ok(()) };
    let buf = main.buffer()?;
    let word = if list == List::Lsp {
        ASKED_LSP.set(Some((buf, buf.changedtick()?, main.cursor()?)));
        word(main)
    } else {
        String::new()
    };
    let nr = ASKED.with_borrow_mut(|a| {
        let nr = a.entry(list).or_default();
        *nr += 1;
        *nr
    });
    let tab = TabPage::current();
    let done = move |nodes: Vec<Node<Item>>| {
        if ASKED.with_borrow(|a| a.get(&list) != Some(&nr)) {
            return;
        }
        report(match get(list) {
            Some(view) => view.update(nodes, buf, &word),
            None if nodes.is_empty() => {
                inform(list.nothing());
                Ok(())
            },
            None if TabPage::current() == tab => create(list, nodes, buf, &word),
            None => Ok(()),
        });
    };
    sources::find(list, main, Rc::new(done))
}

/// The word the cursor of `win` is on.
fn word(win: Window) -> String {
    let word: Rc<RefCell<String>> = Rc::default();
    let to = word.clone();
    let _ = win.call(move || {
        *to.borrow_mut() = vimscript::call("expand", ("<cword>",))?;
        Ok(())
    });
    word.take()
}

fn create(list: List, nodes: Vec<Node<Item>>, about: Buffer, word: &str) -> Result<()> {
    let buf = Buffer::scratch()?;
    buf.set_option("bufhidden", "wipe")?;
    buf.set_option("modifiable", false)?;
    let config = config();
    let beside = list.beside();
    // With those already there, or along the whole side.
    let next_to = VIEWS.with_borrow(|v| v.iter().find(|v| v.list.beside() == beside && in_this_tab(v)).map(|v| v.win));
    let place = match (beside, next_to) {
        (true, None) => WinConfig { split: Some(SplitDir::Right), width: Some(config.width), ..Default::default() },
        (false, None) => WinConfig { split: Some(SplitDir::Below), height: Some(config.height), ..Default::default() },
        (true, _) => WinConfig { split: Some(SplitDir::Below), ..Default::default() },
        (false, _) => WinConfig { split: Some(SplitDir::Right), ..Default::default() },
    };
    let place = WinConfig { win: Some(next_to.unwrap_or(Window::from_id(-1))), minimal: true, ..place };
    let win = Window::open(buf, false, &place)?;
    let options = WindowOptions {
        cursorline: Some(true),
        wrap: Some(false),
        foldenable: Some(false),
        winfixwidth: Some(beside),
        winfixheight: Some(!beside),
        ..WindowOptions::bare()
    };
    options.apply(win)?;
    keys(buf)?;
    let (closed, id) = LEFT.with_borrow(|l| l.get(&list).cloned()).unwrap_or_default();
    let view = Rc::new(View {
        list,
        win,
        renderer: Renderer::new(buf, Namespace::create("abstract_lists")),
        state: RefCell::new(State { closed, ..State::default() }),
    });
    VIEWS.with_borrow_mut(|v| v.push(view.clone()));
    // Now that it is known as ours, for whom this tells something.
    let _ = buf.set_name(&format!("list://{}", list.name()));
    buf.set_option("filetype", FILETYPE)?;
    view.update(nodes, about, word)?;
    if let Some(id) = id {
        view.go_to(&id)?;
    }
    if beside { view.follow() } else { Ok(win.focus()?) }
}

// ---- Keeping up -------------------------------------------------------------

/// Ask again for the lists on screen that `wanted` picks.
pub fn refresh(wanted: impl Fn(List) -> bool) {
    let lists: Vec<List> = VIEWS.with_borrow(|v| {
        v.iter()
            .filter(|v| wanted(v.list) && in_this_tab(v) && !v.state.borrow().still)
            .map(|v| v.list)
            .collect()
    });
    for list in lists {
        report(ask(list));
    }
}

/// The cursor moved in a file: the lists beside it go along.
pub fn follow() {
    let views = VIEWS.with_borrow(|v| v.clone());
    for view in views.iter().filter(|v| v.win.is_valid() && v.win != Window::current() && in_this_tab(v)) {
        report(view.follow());
    }
}

/// The same, for what the language server is asked about.
pub fn follow_lsp() {
    let now = || -> Result<Option<Asked>> {
        let Some(main) = place::main() else { return Ok(None) };
        let buf = main.buffer()?;
        Ok(Some((buf, buf.changedtick()?, main.cursor()?)))
    };
    let moved = now().is_ok_and(|now| now.is_some() && now != ASKED_LSP.get());
    if moved && !is_list(Window::current()) {
        refresh(|list| list == List::Lsp);
    }
}

/// Show the place the cursor is on in the list it is in.
pub fn show_place() -> Result<()> {
    let Some(view) = of_window(Window::current()) else { return Ok(()) };
    let Some((item, main)) = view.item().zip(place::main()) else {
        preview::hide();
        return Ok(());
    };
    preview::show(main, &item.place)
}

impl View {
    /// It is made of other things now.
    fn update(&self, nodes: Vec<Node<Item>>, about: Buffer, word: &str) -> Result<()> {
        let same = self.state.borrow().about == Some(about);
        if nodes.is_empty() {
            match self.list {
                // The cursor is on nothing it knows: what was there still is.
                List::Lsp => return Ok(()),
                List::Symbols => {},
                // Those of another buffer that has none.
                List::BufferDiagnostics | List::Location if !same => {},
                _ => return close(self.list),
            }
        }
        {
            let mut state = self.state.borrow_mut();
            state.all = nodes;
            state.about = Some(about);
            state.word = word.to_string();
        }
        let at = if same { self.at_cursor() } else { None };
        self.draw(at.as_deref())?;
        if Window::current() == self.win && preview::window().is_some() {
            show_place()?;
        }
        Ok(())
    }

    /// Draw it, the cursor on `id` when that is still there.
    fn draw(&self, id: Option<&str>) -> Result<()> {
        let here = place::main().and_then(|w| w.buffer().ok()?.name().ok());
        let (painted, heading) = {
            let state = &mut *self.state.borrow_mut();
            let severity = state.severity;
            let here = here.filter(|_| state.here);
            let wanted = |i: &Item| {
                severity.is_none_or(|s| i.severity == Some(s)) && here.as_ref().is_none_or(|h| i.place.file == *h)
            };
            state.shown = tree::filter(&state.all, &wanted);
            if severity.is_none() && here.is_none() {
                // With what is no place, too.
                state.shown = state.all.clone();
            }
            state.rows = tree::rows(&state.shown, &state.closed);
            let mut painted: Vec<Painted> = state.rows.iter().map(|r| Painted::from_line(&r.line)).collect();
            if painted.is_empty() {
                let nothing = if state.all.is_empty() { self.list.nothing() } else { "None of these" };
                painted.push(Painted::from_line(&Line::from_spans([Span::hl(format!(" {nothing}"), groups::MUTED)])));
            }
            (painted, self.heading(state))
        };
        let row = self.win.cursor()?.0;
        let count = painted.len();
        self.renderer.render(painted)?;
        let found = id.and_then(|id| tree::find(&self.state.borrow().rows, id)).map(|i| i + 1);
        self.win.set_cursor(found.unwrap_or(row).clamp(1, count), 0)?;
        Ok(self.win.set_local_option("winbar", heading)?)
    }

    /// What it is of, along its top.
    fn heading(&self, state: &State) -> String {
        let escaped = |s: &str| s.replace('%', "%%");
        let mut out = format!("%#{}# {}", groups::TITLE, self.list.title());
        if !state.word.is_empty() {
            out += &format!(" %#{}#{}", groups::HEADER, escaped(&state.word));
        }
        let mut counts = [0; 4];
        fn count(nodes: &[Node<Item>], counts: &mut [usize; 4]) {
            for node in nodes {
                if let Some(s) = node.item.as_ref().and_then(|i| i.severity) {
                    counts[usize::from(s.clamp(1, 4)) - 1] += 1;
                }
                count(&node.children, counts);
            }
        }
        count(&state.shown, &mut counts);
        if counts.iter().any(|n| *n > 0) {
            let icons = sources::severity_icons();
            for (i, n) in counts.into_iter().enumerate().filter(|(_, n)| *n > 0) {
                out += &format!("  %#{}#{} {n}", SEVERITIES[i], escaped(&icons[i]));
            }
        } else {
            out += &format!("  %#{}#{}", groups::ACCENT, tree::count(&state.shown));
        }
        let filters = [
            state.here.then_some("this file"),
            state.severity.map(|s| ["errors", "warnings", "infos", "hints"][usize::from(s.clamp(1, 4)) - 1]),
            state.still.then_some("not refreshed"),
        ];
        for filter in filters.into_iter().flatten() {
            out += &format!("  %#{}#{filter}", groups::MUTED);
        }
        out + "%*"
    }

    fn row(&self) -> Option<Row> {
        let at = self.win.cursor().ok()?.0;
        self.state.borrow().rows.get(at - 1).cloned()
    }

    /// The id of the row the cursor is on.
    fn at_cursor(&self) -> Option<String> {
        self.row().map(|r| r.id)
    }

    fn item(&self) -> Option<Item> {
        let row = self.row()?;
        tree::get(&self.state.borrow().shown, &row.way)?.item.clone()
    }

    fn go_to(&self, id: &str) -> Result<()> {
        let found = tree::find(&self.state.borrow().rows, id);
        Ok(found.map(|i| self.win.set_cursor(i + 1, 0)).transpose().map(|_| ())?)
    }

    /// Put its cursor on what the cursor of the file is in.
    fn follow(&self) -> Result<()> {
        let Some(main) = place::main() else { return Ok(()) };
        let file = main.buffer()?.name()?;
        let (row, col) = main.cursor()?;
        let at = (row - 1, col);
        let rank = |item: &Item| {
            if item.place.file != file {
                return None;
            }
            match item.span {
                Some((start, end)) => (start <= at && at <= end).then(|| (end.0.saturating_sub(start.0), 0)),
                None => (item.place.row == row).then(|| (0, item.place.col.abs_diff(col))),
            }
        };
        let id = tree::best(&self.state.borrow().shown, &rank);
        id.map_or(Ok(()), |id| self.go_to(&id))
    }

    // ---- What the keys do ---------------------------------------------------

    fn jump(&self, how: How, close_it: bool) -> Result<()> {
        let Some(item) = self.item() else {
            return self.fold(Fold::Toggle);
        };
        let main = place::main_or_new()?;
        preview::hide();
        if let Some(nr) = item.nr {
            let stack = if self.list == List::Location { Stack::Location(main) } else { Stack::Quickfix };
            stack.select(nr)?;
        }
        if close_it {
            close(self.list)?;
        }
        item.place.open(main, how)
    }

    /// The item after, or before, the cursor's.
    fn step(&self, forward: bool) -> Result<()> {
        let at = self.win.cursor()?.0 - 1;
        let row = {
            let state = self.state.borrow();
            let is_item =
                |r: &Row| r.first && tree::get(&state.shown, &r.way).is_some_and(|n: &Node<Item>| n.item.is_some());
            let rows = state.rows.iter().enumerate().filter(|(_, r)| is_item(r)).map(|(i, _)| i);
            let n = wp_ui::nvim::count1() - 1;
            if forward {
                let after: Vec<usize> = rows.filter(|i| *i > at).collect();
                after.get(n).or(after.last()).copied()
            } else {
                let before: Vec<usize> = rows.filter(|i| *i < at).collect();
                before.iter().rev().nth(n).or(before.first()).copied()
            }
        };
        Ok(row.map(|r| self.win.set_cursor(r + 1, 0)).transpose().map(|_| ())?)
    }

    fn fold(&self, how: Fold) -> Result<()> {
        let mut at = self.at_cursor();
        {
            let state = &mut *self.state.borrow_mut();
            let parents = tree::parents(&state.shown);
            let is_open =
                |id: &str, closed: &HashSet<String>| parents.iter().any(|(p, _)| p == id) && !closed.contains(id);
            // What `zc` closes: this, or what it is in.
            let here = at.clone().map(|id| match how {
                Fold::Close | Fold::CloseAll | Fold::Toggle | Fold::ToggleAll
                    if !parents.iter().any(|(p, _)| *p == id)
                        || matches!(how, Fold::Close | Fold::CloseAll) && !is_open(&id, &state.closed) =>
                {
                    tree::parent(&id).map_or(id.clone(), String::from)
                },
                _ => id,
            });
            let how = match (how, &here) {
                (Fold::Toggle, Some(id)) if is_open(id, &state.closed) => Fold::Close,
                (Fold::Toggle, _) => Fold::Open,
                (Fold::ToggleAll, Some(id)) if is_open(id, &state.closed) => Fold::CloseAll,
                (Fold::ToggleAll, _) => Fold::OpenAll,
                (how, _) => how,
            };
            let all = parents.iter().map(|(id, _)| id);
            let id = here.clone().unwrap_or_default();
            match how {
                Fold::Open => {
                    state.closed.remove(&id);
                },
                Fold::OpenAll => state.closed.retain(|c| !c.starts_with(&id)),
                Fold::Close => {
                    state.closed.extend(all.filter(|p| **p == id).cloned());
                },
                Fold::CloseAll => state.closed.extend(all.filter(|p| p.starts_with(&id)).cloned()),
                Fold::Every => state.closed.extend(all.cloned()),
                Fold::None => state.closed.clear(),
                // The innermost that are open; the outermost that are closed.
                Fold::More => {
                    let deepest = parents.iter().filter(|(p, _)| !state.closed.contains(p)).map(|(_, d)| *d).max();
                    state.closed.extend(parents.iter().filter(|(_, d)| Some(*d) == deepest).map(|(p, _)| p.clone()));
                },
                Fold::Less => {
                    let first = parents.iter().filter(|(p, _)| state.closed.contains(p)).map(|(_, d)| *d).min();
                    for (p, _) in parents.iter().filter(|(_, d)| Some(*d) == first) {
                        state.closed.remove(p);
                    }
                },
                Fold::Toggle | Fold::ToggleAll => {},
            }
            if matches!(how, Fold::Close | Fold::CloseAll) {
                at = here;
            }
        }
        self.draw(at.as_deref())
    }

    /// Change what of it is shown.
    fn filtered(&self, change: impl FnOnce(&mut State)) -> Result<()> {
        let at = self.at_cursor();
        change(&mut self.state.borrow_mut());
        self.draw(at.as_deref())
    }

    fn next_severity(&self) -> Result<()> {
        self.filtered(|s| s.severity = Some(s.severity.unwrap_or(0) + 1).filter(|n| *n <= 4))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fold {
    Open,
    OpenAll,
    Close,
    CloseAll,
    Toggle,
    ToggleAll,
    Every,
    None,
    More,
    Less,
}

type Run = fn(&View) -> Result<()>;

const KEYS: &[(&[&str], &str, Run)] = &[
    (&["<CR>", "<2-LeftMouse>"], "Go there; open or close what isn't a place", |v| v.jump(How::Here, false)),
    (&["o"], "Go there, and close the list", |v| v.jump(How::Here, true)),
    (&["<C-s>"], "Go there in a split", |v| v.jump(How::Split, false)),
    (&["<C-v>"], "Go there in a vertical split", |v| v.jump(How::Vsplit, false)),
    (&["<C-t>"], "Go there in a tab", |v| v.jump(How::ReuseTab, false)),
    (&["}", "]]"], "Next item", |v| v.step(true)),
    (&["{", "[["], "Previous item", |v| v.step(false)),
    (&["p"], "Preview", |_| show_place()),
    (&["P"], "Preview while moving /toggle", |_| {
        set_preview(!previews());
        if previews() { show_place() } else { Ok(()) }
    }),
    (&["<C-f>"], "Scroll the preview down", |_| preview::scroll(true)),
    (&["<C-b>"], "Scroll the preview up", |_| preview::scroll(false)),
    (&["gb"], "Only this file's /toggle", |v| v.filtered(|s| s.here = !s.here)),
    (&["s"], "Only errors, only warnings, …", |v| v.next_severity()),
    (&["za"], "Open or close", |v| v.fold(Fold::Toggle)),
    (&["zA"], "Open or close, with all in it", |v| v.fold(Fold::ToggleAll)),
    (&["zo"], "Open", |v| v.fold(Fold::Open)),
    (&["zO"], "Open, with all in it", |v| v.fold(Fold::OpenAll)),
    (&["zc"], "Close", |v| v.fold(Fold::Close)),
    (&["zC"], "Close, with all in it", |v| v.fold(Fold::CloseAll)),
    (&["zm"], "Close one level more", |v| v.fold(Fold::More)),
    (&["zM"], "Close all", |v| v.fold(Fold::Every)),
    (&["zr"], "Open one level more", |v| v.fold(Fold::Less)),
    (&["zR"], "Open all", |v| v.fold(Fold::None)),
    (&["r"], "Refresh", |v| ask(v.list)),
    (&["R"], "Keep it up to date /toggle", |v| {
        v.filtered(|s| s.still = !s.still)?;
        if v.state.borrow().still { Ok(()) } else { ask(v.list) }
    }),
    (&["<Esc>"], "Back to the file", |_| {
        preview::hide();
        Ok(place::main_or_new()?.focus()?)
    }),
    (&["q"], "Close the list", |v| close(v.list)),
    (&["?"], "These keys", |_| {
        let keys: Vec<(String, &str)> = KEYS.iter().map(|(lhs, desc, _)| (lhs.join(" "), *desc)).collect();
        help::show("List keys", &keys)
    }),
];

fn keys(buf: Buffer) -> Result<()> {
    for (all, desc, run) in KEYS {
        for lhs in *all {
            let opts = KeymapOpts { silent: true, nowait: true, desc: Some((*desc).into()), ..Default::default() };
            buf.set_keymap_fn(Mode::Normal, lhs, &opts, || {
                if let Some(view) = of_window(Window::current()) {
                    report(run(&view));
                }
            })?;
        }
    }
    Ok(())
}
