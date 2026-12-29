//! What is done with changes: going through them, staging, throwing away.

use std::collections::HashSet;
use std::ops::RangeInclusive;

use wl_nvim::lua::{Level, notify_titled};
use wl_nvim::{Buffer, Hunk, Window, editor, option, vimscript};
use wl_utils::git;
use wp_ui::text::{Line, Span, display_width};
use wp_ui::{Error, Result, lua};

use crate::draw;
use crate::files::{self, File, iconv};
use crate::hunks;
use crate::popup::{self, What};
use crate::repo;
use crate::text::{self, Text};
use crate::watch;

/// Lines given by hand, from 1; none: the change the cursor is on.
pub type Lines = Option<(usize, usize)>;

/// The row of the cursor, from 0.
fn row() -> Result<usize> {
    Ok(Window::current().cursor()?.0 - 1)
}

fn wrong(what: impl Into<String>) -> Error {
    Error::invalid(what)
}

/// The rows to work on: `lines`, or those of the hunk at the cursor, if any.
fn picked(hunks: &[Hunk], lines: Lines, row: usize) -> Option<RangeInclusive<usize>> {
    let picked = match lines {
        Some((first, last)) => first.min(last).max(1) - 1..=first.max(last).max(1) - 1,
        None => {
            let rows = hunks::rows(&hunks[hunks::at(hunks, row)?]);
            rows.start..=rows.end - 1
        },
    };
    let touches = |h: &Hunk| hunks::rows(h).any(|row| picked.contains(&row));
    hunks.iter().any(touches).then_some(picked)
}

/// Go to the next change, or the one before, `count` times. In a diff, that
/// is Neovim's own `]c`.
pub fn step(forward: bool, count: usize) -> Result<()> {
    let win = Window::current();
    if win.option::<bool>("diff")? {
        let key = if forward { "]c" } else { "[c" };
        return Ok(vimscript::command(&format!("normal! {}{key}", count.max(1)))?);
    }
    let (_, file) = files::current()?;
    let row = row()?;
    match hunks::step(&file.hunks, row, forward, count, option::get("wrapscan")?) {
        Some(to) => {
            // `<C-o>` comes back.
            vimscript::command("normal! m'")?;
            win.set_cursor(to + 1, 0)?;
            Ok(vimscript::command("normal! ^zv")?)
        },
        None => Ok(notify_titled("No more changes", Level::Info, "Git")?),
    }
}

/// Go to the next change, as many times as the count typed says.
pub fn next() -> Result<()> {
    step(true, wp_ui::nvim::count1())
}

pub fn previous() -> Result<()> {
    step(false, wp_ui::nvim::count1())
}

/// Select the change the cursor is on (a text object).
pub fn select() -> Result<()> {
    let (_, file) = files::current()?;
    let Some(i) = hunks::at(&file.hunks, row()?) else { return Ok(()) };
    if file.hunks[i].new.is_empty() {
        // Nothing left to select.
        return Ok(());
    }
    if editor::mode().starts_with(['v', 'V', '\u{16}']) {
        vimscript::command("execute \"normal! \\<Esc>\"")?;
    }
    let rows = hunks::rows(&file.hunks[i]);
    Ok(vimscript::command(&format!("normal! {}GV{}G", rows.start + 1, rows.end))?)
}

/// Stage `text` as the file.
fn write(buf: Buffer, file: &File, text: Text) -> Result<()> {
    let (Some(index), Some(entry)) = (&file.base.index, &file.base.entry) else {
        return Err(wrong("git doesn't have this file as text"));
    };
    let content = text::encode(&text, &index.format, &iconv)
        .ok_or_else(|| wrong("there are characters the file's encoding doesn't have"))?;
    let entry = file.base.place.write(&entry.mode, &content).map_err(wrong)?;
    files::set_index(buf, file, entry, text)
}

/// Stage the change the cursor is on, or the changed ones among `lines`. Where
/// all is staged, unstage it.
pub fn stage(lines: Lines) -> Result<()> {
    let (buf, file) = files::current()?;
    if file.base.entry.is_none() {
        return stage_file();
    }
    let Some(index) = &file.base.index else { return Err(wrong("git doesn't have this file as text")) };
    let row = row()?;
    if let Some(picked) = picked(&file.hunks, lines, row) {
        let text = hunks::apply(&index.text, &file.text, &file.hunks, |row| picked.contains(&row));
        return write(buf, &file, text);
    }
    // The staged hunks there, by the rows they have in the index.
    let (first, last) = lines.unwrap_or((row + 1, row + 1));
    let rows: HashSet<usize> =
        (first.min(last)..=first.max(last)).filter_map(|l| hunks::back(&file.hunks, l.max(1) - 1)).collect();
    let undone: Vec<&Hunk> =
        file.base.staged.iter().filter(|h| hunks::rows(h).any(|row| rows.contains(&row))).collect();
    if undone.is_empty() {
        return Err(wrong("no change here"));
    }
    if undone.len() == file.base.staged.len() {
        // A file that is new goes out of the index.
        return unstage_file();
    }
    let committed = file.base.committed.as_ref().map(|c| c.text.clone()).unwrap_or_default();
    let keep = |row: usize| !undone.iter().any(|h| hunks::rows(h).contains(&row));
    write(buf, &file, hunks::apply(&committed, &index.text, &file.base.staged, keep))
}

/// Stage the whole file, as it is in the buffer.
pub fn stage_file() -> Result<()> {
    let (buf, file) = files::current()?;
    if file.base.index.is_some() {
        return write(buf, &file, (*file.text).clone());
    }
    if buf.option("modified")? {
        return Err(wrong("save the file first"));
    }
    file.base.place.add().map_err(wrong)?;
    watch::changed(&file.base.place.git_dir);
    Ok(())
}

/// Stage nothing of the file.
pub fn unstage_file() -> Result<()> {
    let (_, file) = files::current()?;
    file.base.place.unstage().map_err(wrong)?;
    watch::changed(&file.base.place.git_dir);
    Ok(())
}

/// Put the change the cursor is on, or the changed ones among `lines`, back to
/// how it is staged. `u` undoes it.
pub fn reset(lines: Lines) -> Result<()> {
    let (buf, file) = files::current()?;
    let picked = picked(&file.hunks, lines, row()?).ok_or_else(|| wrong("no change here"))?;
    put_back(buf, &file, |row| picked.contains(&row))
}

/// Put the whole file back to how it is staged. `u` undoes it.
pub fn reset_file() -> Result<()> {
    let (buf, file) = files::current()?;
    if file.base.index.is_none() {
        return Err(wrong("git doesn't have this file as text"));
    }
    put_back(buf, &file, |_| true)
}

fn put_back(buf: Buffer, file: &File, picked: impl Fn(usize) -> bool) -> Result<()> {
    let Some(index) = &file.base.index else { return Ok(()) };
    let win = Window::current();
    let (line, col) = win.cursor()?;
    // From the last, so that the rows of the others hold.
    for h in file.hunks.iter().rev().filter(|h| hunks::rows(h).any(&picked)) {
        let lines = hunks::mix(&index.text, &file.text, h, |row| !picked(row));
        // An empty buffer has a line all the same, which the first ones
        // replace.
        let rows = if file.text.len() == 0 { 0..1 } else { h.new.clone() };
        buf.set_line_bytes(rows, lines)?;
        if h.new.end == file.text.len() && picked(hunks::rows(h).end - 1) && index.text.eol() != file.text.eol() {
            buf.set_option("endofline", index.text.eol())?;
            buf.set_option("fixendofline", index.text.eol())?;
        }
    }
    let line = line.min(buf.line_count()?);
    win.set_cursor(line, col)?;
    files::compare_soon(buf);
    Ok(())
}

/// Show the change the cursor is on: the lines it took out and put in. Again,
/// to go into the popup.
pub fn preview() -> Result<()> {
    if popup::enter(What::Hunk)? {
        return Ok(());
    }
    let (buf, file) = files::current()?;
    let row = row()?;
    if let (Some(i), Some(index)) = (hunks::at(&file.hunks, row), &file.base.index) {
        let title = format!("Change {} of {}", i + 1, file.hunks.len());
        return popup::show(What::Hunk, &title, &lines(buf, &index.text, &file.text, &file.hunks[i])?, false, None);
    }
    let staged = hunks::back(&file.hunks, row).and_then(|row| hunks::at(&file.base.staged, row));
    if let (Some(i), Some(index)) = (staged, &file.base.index) {
        let committed = file.base.committed.as_ref().map(|c| c.text.clone()).unwrap_or_default();
        let title = format!("Staged {} of {}", i + 1, file.base.staged.len());
        let lines = lines(buf, &committed, &index.text, &file.base.staged[i])?;
        return popup::show(What::Hunk, &title, &lines, false, None);
    }
    Err(wrong("no change here"))
}

/// A hunk as in a diff, with what differs within its lines marked.
fn lines(buf: Buffer, old: &Text, new: &Text, h: &Hunk) -> Result<Vec<Line>> {
    let tab = " ".repeat(buf.option::<i64>("tabstop")?.max(1) as usize);
    let read = |text: &Text, rows: std::ops::Range<usize>| -> Vec<String> {
        text.lines(rows).map(|l| String::from_utf8_lossy(l).replace('\t', &tab)).collect()
    };
    let (old, new) = (read(old, h.old.clone()), read(new, h.new.clone()));
    let differing: Vec<_> = old.iter().zip(&new).map(|(a, b)| hunks::differing(a, b)).collect();
    // Coloured to the edge of the popup.
    let width = old.iter().chain(&new).map(|l| display_width(l) as usize).max().unwrap_or(0) + 2;
    let line = |mark: &str, text: &str, part: Option<std::ops::Range<usize>>, line: &'static str, inner| {
        let part = part.unwrap_or(0..0);
        let pad = width.saturating_sub(display_width(text) as usize + 1);
        Line::from_spans([
            Span::hl(format!("{mark}{}", &text[..part.start]), line),
            Span::hl(&text[part.clone()], inner),
            Span::hl(format!("{}{}", &text[part.end..], " ".repeat(pad)), line),
        ])
    };
    let part = |i: usize| differing.get(i).cloned().flatten();
    let removed = old
        .iter()
        .enumerate()
        .map(|(i, l)| line("-", l, part(i).map(|p| p.0), draw::REMOVED_LINE, draw::REMOVED_TEXT));
    let added = new
        .iter()
        .enumerate()
        .map(|(i, l)| line("+", l, part(i).map(|p| p.1), draw::ADDED_LINE, draw::ADDED_TEXT));
    Ok(removed.chain(added).collect())
}

/// Every change in the repository that isn't staged, as saved, in the
/// quickfix list.
pub fn list() -> Result<()> {
    let root = match files::get(Buffer::current()) {
        Some(file) => Some(file.base.place.root.clone()),
        None => std::env::current_dir().ok().and_then(|dir| git::root(&dir)),
    };
    let root = root.ok_or_else(|| wrong("not in a git repository"))?;
    let changes = repo::changes(&root).map_err(wrong)?;
    if changes.is_empty() {
        return Ok(notify_titled("Nothing changed", Level::Info, "Git")?);
    }
    let l = lua::lua()?;
    let items = l.create_table()?;
    for change in changes {
        let item = l.create_table()?;
        item.set("filename", l.create_string(root.join(&change.file).as_os_str().as_encoded_bytes())?)?;
        item.set("lnum", change.line)?;
        if change.added > 0 {
            item.set("end_lnum", change.line + change.added - 1)?;
        }
        item.set("text", change.text)?;
        items.push(item)?;
    }
    let what = l.create_table()?;
    what.set("title", "Git changes")?;
    what.set("items", items)?;
    let empty = l.create_table()?;
    wl_nvim::lua::vim_fn("fn.setqflist")?.call::<mlua::Value>((empty, " ", what))?;
    Ok(vimscript::command("botright copen")?)
}
