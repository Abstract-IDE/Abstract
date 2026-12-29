//! Neovim's own quickfix and location list windows: the places in them shown
//! as you move, entries marked to make a list of them, and more ways to go
//! there.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use wl_nvim::extmark::{Extmark, Namespace};
use wl_nvim::{Buffer, KeymapOpts, Mode, Window, lua, option, vimscript};
use wp_seek::{Picker, PickerOptions, Preview};
use wp_ui::theme::groups;
use wp_ui::widget::MenuItem;
use wp_ui::{Error, Result};

use crate::place::{self, How};
use crate::setup::{config, inform, report};
use crate::stack::{Entry, Stack};
use crate::{help, preview, view};

const MARK: &str = "●";
/// Rows of the filter's preview.
const PREVIEW_ROWS: u16 = 12;

thread_local! {
    /// The marked entries of each list (by its id), as long as it is the
    /// same (its `changedtick`).
    static MARKS: RefCell<HashMap<i64, (i64, BTreeSet<usize>)>> = RefCell::default();
}

fn namespace() -> Namespace {
    Namespace::create("abstract_lists_marks")
}

/// The list the cursor is in.
fn current() -> Option<(Window, Stack)> {
    let win = Window::current();
    Some((win, Stack::of(win).ok()??))
}

/// A quickfix buffer was filled.
pub fn attach(buf: Buffer) -> Result<()> {
    for (all, desc, run) in KEYS {
        for lhs in *all {
            let modes: &[Mode] = if *lhs == "<Tab>" { &[Mode::Normal, Mode::Visual] } else { &[Mode::Normal] };
            let opts = KeymapOpts { silent: true, nowait: true, desc: Some((*desc).into()), ..Default::default() };
            for mode in modes {
                buf.set_keymap_fn(*mode, lhs, &opts, || {
                    if let Some((win, stack)) = current() {
                        report(run(win, stack));
                    }
                })?;
            }
        }
    }
    // Its window may only just be made.
    Ok(lua::schedule(move || {
        for win in Window::list().into_iter().filter(|w| w.buffer().is_ok_and(|b| b == buf)) {
            report(dress(win));
        }
    })?)
}

/// The window of a list: what it is of along its top, and as high as the
/// list needs.
fn dress(win: Window) -> Result<()> {
    let Some(stack) = Stack::of(win)? else { return Ok(()) };
    let about = stack.about()?;
    let title = about.title.replace('%', "%%");
    let title = if title.is_empty() { "Quickfix".into() } else { title };
    let mut heading = format!("%#{}# {title}  %#{}#{}", groups::TITLE, groups::ACCENT, about.size);
    if about.of > 1 {
        heading += &format!("  %#{}#list {} of {}", groups::MUTED, about.nr, about.of);
    }
    win.set_local_option("winbar", heading + "%*")?;
    draw_marks(win, stack)?;

    let most = config().quickfix_height;
    // The list it was last made fit for: one resized since stays so.
    let now = format!("{}:{}", about.id, about.size);
    if most == 0 || win.var::<String>("abstract_lists_fit").is_ok_and(|was| was == now) {
        return Ok(());
    }
    win.set_var("abstract_lists_fit", now)?;
    // Beside others, not below them: its height is theirs.
    let whole = option::get::<i64>("lines")? - option::get::<i64>("cmdheight")? - 4;
    if i64::from(win.height()?) < whole {
        win.set_height(u32::try_from(about.size).unwrap_or(most).clamp(1, most) + 1)?;
    }
    Ok(())
}

/// Show the place the cursor is on.
pub fn show_place() -> Result<()> {
    let Some((win, stack)) = current() else { return Ok(()) };
    let place = entry(win, stack)?.and_then(|e| e.place);
    match place.zip(main(stack)) {
        Some((place, main)) => preview::show(main, &place),
        None => {
            preview::hide();
            Ok(())
        },
    }
}

fn entry(win: Window, stack: Stack) -> Result<Option<Entry>> {
    stack.entry(win.cursor()?.0)
}

/// The window its places open in.
fn main(stack: Stack) -> Option<Window> {
    stack
        .file_window()
        .filter(|w| w.tabpage().is_ok_and(|t| t == wl_nvim::TabPage::current()))
        .or_else(place::main)
}

fn jump(win: Window, stack: Stack, how: How, close_it: bool, stay: bool) -> Result<()> {
    let Some(place) = entry(win, stack)?.and_then(|e| e.place) else { return Ok(()) };
    preview::hide();
    stack.select(win.cursor()?.0)?;
    let main = match main(stack) {
        Some(main) => main,
        None => place::main_or_new()?,
    };
    if close_it {
        main.focus()?;
        win.close(false)?;
    }
    place.open(main, how)?;
    if stay {
        win.focus()?;
    }
    Ok(())
}

/// Neovim's own way there: it picks the window.
fn enter(win: Window, stack: Stack) -> Result<()> {
    if entry(win, stack)?.is_some_and(|e| e.place.is_some()) {
        preview::hide();
        vimscript::command("execute \"normal! \\<CR>\"")?;
    }
    Ok(())
}

/// The first entry of the next file, or of the one before.
fn next_file(win: Window, stack: Stack, forward: bool) -> Result<()> {
    let files: Vec<Option<Buffer>> = stack.entries()?.into_iter().map(|e| e.place.and_then(|p| p.buf)).collect();
    if let Some(row) = file_start(&files, win.cursor()?.0 - 1, forward) {
        win.set_cursor(row + 1, 0)?;
    }
    Ok(())
}

/// Where the next (or the previous) run of one file starts; texts that are no
/// place are skipped.
fn file_start<T: PartialEq>(files: &[Option<T>], at: usize, forward: bool) -> Option<usize> {
    let starts = files.iter().enumerate().filter_map(|(i, file)| {
        let file = file.as_ref()?;
        let before = files[..i].iter().rev().find_map(Option::as_ref);
        (before != Some(file)).then_some(i)
    });
    let starts: Vec<usize> = starts.collect();
    if forward {
        starts.into_iter().find(|i| *i > at)
    } else {
        // Not of the file the cursor is in, wherever in it.
        let own = starts.iter().rposition(|i| *i <= at)?;
        own.checked_sub(1).map(|i| starts[i])
    }
}

/// The list before this one, or after it.
fn history(win: Window, stack: Stack, older: bool) -> Result<()> {
    let about = stack.about()?;
    let n = wp_ui::nvim::count1();
    let to = if older { about.nr.saturating_sub(n).max(1) } else { (about.nr + n).min(about.of) };
    if to == about.nr || about.of == 0 {
        inform(if older { "This is the oldest list" } else { "This is the newest list" });
        return Ok(());
    }
    let name = match (stack, older) {
        (Stack::Quickfix, true) => "colder",
        (Stack::Quickfix, false) => "cnewer",
        (Stack::Location(_), true) => "lolder",
        (Stack::Location(_), false) => "lnewer",
    };
    preview::hide();
    vimscript::command(&format!("silent {}{name}", to.abs_diff(about.nr)))?;
    dress(win)
}

// ---- Marks ------------------------------------------------------------------

fn marks(stack: Stack) -> Result<BTreeSet<usize>> {
    let about = stack.about()?;
    let known = MARKS.with_borrow(|m| m.get(&about.id).cloned());
    Ok(known.filter(|(tick, _)| *tick == about.tick).map(|(_, marks)| marks).unwrap_or_default())
}

fn set_marks(win: Window, stack: Stack, marks: BTreeSet<usize>) -> Result<()> {
    let about = stack.about()?;
    MARKS.with_borrow_mut(|m| m.insert(about.id, (about.tick, marks)));
    draw_marks(win, stack)
}

fn draw_marks(win: Window, stack: Stack) -> Result<()> {
    let buf = win.buffer()?;
    buf.clear_namespace(namespace(), ..)?;
    let count = buf.line_count()?;
    for nr in marks(stack)?.into_iter().filter(|nr| *nr <= count) {
        let mark =
            Extmark { sign_text: Some(MARK.into()), sign_hl_group: Some(groups::ACCENT.into()), ..Default::default() };
        buf.set_extmark(namespace(), nr - 1, 0, &mark)?;
    }
    Ok(())
}

/// Mark the cursor's entry or the selected ones, or unmark them, and go on.
fn mark(win: Window, stack: Stack, down: bool) -> Result<()> {
    let line = |of: &str| vimscript::call::<usize>("line", (of,));
    let (at, other) = (line(".")?, line("v")?);
    let mut marks = marks(stack)?;
    let lines = at.min(other)..=at.max(other);
    let all = lines.clone().all(|nr| marks.contains(&nr));
    for nr in lines {
        if all {
            marks.remove(&nr);
        } else {
            marks.insert(nr);
        }
    }
    set_marks(win, stack, marks)?;
    if at != other || wl_nvim::editor::mode().starts_with(['v', 'V', '\u{16}']) {
        return Ok(vimscript::command("execute \"normal! \\<Esc>\"")?);
    }
    let last = win.buffer()?.line_count()?;
    let to = if down { (at + 1).min(last) } else { at.saturating_sub(1).max(1) };
    Ok(win.set_cursor(to, 0)?)
}

/// A new list, of the marked entries or of the others.
fn narrow(stack: Stack, marked: bool) -> Result<()> {
    let marks = marks(stack)?;
    if marks.is_empty() {
        inform("Nothing is marked: <Tab> marks an entry");
        return Ok(());
    }
    if !marked && marks.len() == stack.about()?.size {
        inform("All are marked: nothing would be left");
        return Ok(());
    }
    preview::hide();
    stack.narrow(|nr| marks.contains(&nr) == marked)
}

// ---- The filter -------------------------------------------------------------

/// Find an entry by typing, and go there.
fn filter(win: Window, stack: Stack) -> Result<()> {
    preview::hide();
    let lines = win.buffer()?.lines(..)?;
    let entries = Rc::new(stack.entries()?);
    let is_place = |i: &usize| entries.get(*i).is_some_and(|e| e.place.is_some());
    let items = lines.into_iter().enumerate().filter(|(i, _)| is_place(i)).map(|(i, l)| MenuItem::new(l, i));
    let opts = PickerOptions { title: Some(" Go to ".into()), ..Default::default() };
    let of = entries.clone();
    let show = move |i: &usize| {
        let place = of.get(*i)?.place.as_ref()?;
        let buf = preview::copy(place).ok()?;
        Some(Preview { buf, at: Some((place.row, place.col)), to: place.end })
    };
    Picker::new(items.collect(), opts).preview(PREVIEW_ROWS, show).open(move |chosen| {
        let Some(i) = chosen.filter(|_| win.is_valid()) else { return };
        report((|| {
            win.focus()?;
            win.set_cursor(i + 1, 0)?;
            enter(win, stack)
        })());
    })
}

// ---- The keys ---------------------------------------------------------------

type Run = fn(Window, Stack) -> Result<()>;

const KEYS: &[(&[&str], &str, Run)] = &[
    (&["<CR>"], "Go there", enter),
    (&["o"], "Go there, where it is open already; close the list", |w, s| jump(w, s, How::Reuse, true, false)),
    (&["O"], "Go there, and close the list", |w, s| jump(w, s, How::Here, true, false)),
    (&["<C-s>"], "Go there in a split", |w, s| jump(w, s, How::Split, false, false)),
    (&["<C-v>"], "Go there in a vertical split", |w, s| jump(w, s, How::Vsplit, false, false)),
    (&["<C-t>"], "Go there in a tab, or where it is open already", |w, s| jump(w, s, How::ReuseTab, false, false)),
    (&["t"], "Go there in a new tab", |w, s| jump(w, s, How::Tab, false, false)),
    (&["T"], "Open it in a new tab, and stay", |w, s| jump(w, s, How::Tab, false, true)),
    (&["<C-n>"], "Next file", |w, s| next_file(w, s, true)),
    (&["<C-p>"], "Previous file", |w, s| next_file(w, s, false)),
    (&["<Tab>"], "Mark (or the selected ones), and go down", |w, s| mark(w, s, true)),
    (&["<S-Tab>"], "Mark, and go up", |w, s| mark(w, s, false)),
    (&["z<Tab>"], "Unmark all", |w, s| set_marks(w, s, BTreeSet::new())),
    (&["zn"], "A new list of the marked", |_, s| narrow(s, true)),
    (&["zN"], "A new list of those not marked", |_, s| narrow(s, false)),
    (&["zf"], "Find one by typing", filter),
    (&["<"], "The list before this", |w, s| history(w, s, true)),
    (&[">"], "The list after this", |w, s| history(w, s, false)),
    (&["p"], "Preview", |_, _| show_place()),
    (&["P"], "Preview while moving /toggle", |_, _| {
        view::set_preview(!view::previews());
        if view::previews() { show_place() } else { Ok(()) }
    }),
    (&["<C-f>"], "Scroll the preview down", |_, _| preview::scroll(true)),
    (&["<C-b>"], "Scroll the preview up", |_, _| preview::scroll(false)),
    (&["q"], "Close the list", |w, _| {
        preview::hide();
        w.close(false).map_err(|_| Error::invalid("the last window can't close"))
    }),
    (&["?"], "These keys", |_, _| {
        let keys: Vec<(String, &str)> = KEYS.iter().map(|(lhs, desc, _)| (lhs.join(" "), *desc)).collect();
        help::show("Quickfix keys", &keys)
    }),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_start_where_another_ends() {
        let files = [Some(1), Some(1), None, Some(1), Some(2), Some(2), Some(1)];
        assert_eq!(file_start(&files, 0, true), Some(4));
        assert_eq!(file_start(&files, 4, true), Some(6));
        assert_eq!(file_start(&files, 6, true), None);
        assert_eq!(file_start(&files, 6, false), Some(4));
        assert_eq!(file_start(&files, 5, false), Some(0));
        assert_eq!(file_start(&files, 3, false), None);
        assert_eq!(file_start::<i32>(&[None], 0, false), None);
    }
}
