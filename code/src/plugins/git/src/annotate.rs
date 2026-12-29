//! Who changed the lines: after the cursor's one, in a popup, and beside the
//! whole file.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use wl_nvim::extmark::{Chunk, Extmark, HlMode, Namespace, VirtTextPos};
use wl_nvim::lua::{self, Timer};
use wl_nvim::{Augroup, Autocmd, Buffer, KeymapOpts, Mode, Window, editor, vimscript};
use wl_utils::git;
use wp_ui::nvim::WindowOptions;
use wp_ui::nvim::render::render;
use wp_ui::text::{Line, Span, display_width};
use wp_ui::{Error, Result};

use crate::blame::{self, Blame, Commit, ago, fill};
use crate::draw::{AUTHOR, BLAME, DATE, SHA};
use crate::files::{self, File, iconv};
use crate::popup::{self, What};
use crate::setup::{config, report};
use crate::{text, view};

/// Longer names are cut.
const MAX_AUTHOR: usize = 20;

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// `file` as git would have it, to blame it with what isn't committed.
fn content(file: &File) -> Option<Vec<u8>> {
    let index = file.base.index.as_ref()?;
    text::encode(&file.text, &index.format, &iconv)
}

/// Ask who changed the lines of `file` (or one, from 1), then `done`.
fn ask(
    file: &File,
    line: Option<usize>,
    done: impl FnOnce(std::result::Result<Blame, String>) + 'static,
) -> Result<()> {
    if file.base.committed.is_none() {
        return Err(Error::invalid("this file was never committed"));
    }
    let content = content(file).ok_or_else(|| Error::invalid("git doesn't have this file as text"))?;
    let place = file.base.place.clone();
    let work = move || place.blame(&content, line).map(|out| blame::parse(&out));
    Ok(lua::background(work, done)?)
}

// ---- After the cursor's line ------------------------------------------------

thread_local! {
    static LINE: Cell<bool> = const { Cell::new(false) };
    static TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
    /// Where it is shown.
    static SHOWN: Cell<Option<Buffer>> = const { Cell::new(None) };
}

fn namespace() -> Namespace {
    Namespace::create("abstract_git_blame")
}

fn hide() {
    if let Some(buf) = SHOWN.take().filter(|b| b.is_valid()) {
        let _ = buf.clear_namespace(namespace(), ..);
    }
}

pub fn set_line_blame(on: bool) {
    LINE.set(on);
    line_soon();
}

/// Show who changed the cursor's line, or stop.
pub fn toggle_line_blame() -> Result<()> {
    set_line_blame(!LINE.get());
    Ok(())
}

/// The cursor moved: say it of the line it rests on.
pub fn line_soon() {
    hide();
    TIMER.take();
    if LINE.get() && files::is_enabled() {
        let timer = Timer::once(config().line_blame_delay_ms, || {
            let _ = line();
        });
        TIMER.set(timer.ok());
    }
}

fn line() -> Result<()> {
    let (win, buf) = (Window::current(), Buffer::current());
    if editor::mode() != "n" {
        return Ok(());
    }
    // Not `current()`, which asks git, and waits.
    let Some(file) = files::get(buf) else { return Ok(()) };
    let (line, tick) = (win.cursor()?.0, buf.changedtick()?);
    if line > file.text.len() {
        return Ok(());
    }
    ask(&file, Some(line), move |blame| {
        let here = || Ok::<_, Error>(Window::current() == win && win.cursor()?.0 == line && buf.changedtick()? == tick);
        let Some(commit) = blame.ok().and_then(|b| b.commits.into_iter().next()) else { return };
        if LINE.get() && Buffer::current() == buf && here().unwrap_or(false) {
            hide();
            let says = fill(&config().line_blame_format, &commit, now());
            let mark = Extmark {
                virt_text: vec![Chunk::new(format!("  {says}"), Some(BLAME))],
                virt_text_pos: VirtTextPos::Eol,
                hl_mode: Some(HlMode::Combine),
                ..Default::default()
            };
            if buf.set_extmark(namespace(), line - 1, 0, &mark).is_ok() {
                SHOWN.set(Some(buf));
            }
        }
    })
}

// ---- In a popup -------------------------------------------------------------

/// Show the commit that last changed the cursor's line. Again, to go into the
/// popup: there, `<CR>` shows all of the commit.
pub fn line_popup() -> Result<()> {
    if popup::enter(What::Blame)? {
        return Ok(());
    }
    let (buf, file) = files::current()?;
    let win = Window::current();
    let line = win.cursor()?.0;
    let root = file.base.place.root.clone();
    ask(&file, Some(line.min(file.text.len().max(1))), move |blame| {
        // Elsewhere by now.
        if Window::current() == win && Buffer::current() == buf && win.cursor().is_ok_and(|c| c.0 == line) {
            report(blame.map_err(Error::invalid).and_then(|b| commit_popup(b, root)));
        }
    })
}

fn commit_popup(blame: Blame, root: PathBuf) -> Result<()> {
    let Some(commit) = blame.commits.into_iter().next() else { return Ok(()) };
    if !commit.exists() {
        return popup::show(What::Blame, "Blame", &[Line::raw("Not committed yet")], true, None);
    }
    let args = ["show", "-s", "--date=format:%Y-%m-%d %H:%M", "--format=%ad%n%B", &commit.sha];
    let out = git::run(&root, args).map_err(Error::invalid)?;
    let out = String::from_utf8_lossy(&out);
    let (date, message) = out.trim_end().split_once('\n').unwrap_or((&out, ""));
    let mut lines = vec![
        Line::from_spans([
            Span::hl(commit.short(), SHA),
            Span::raw("  "),
            Span::hl(&commit.author, AUTHOR),
            Span::hl(format!("  {date} ({})", ago(commit.time, now())), DATE),
        ]),
        Line::empty(),
    ];
    lines.extend(message.lines().map(Line::raw));
    let show: Rc<dyn Fn() -> Result<()>> = Rc::new(move || view::show_in(&root, &commit.sha));
    popup::show(What::Blame, "Blame", &lines, true, Some(show))
}

// ---- Beside the file --------------------------------------------------------

struct Pane {
    win: Window,
    file: Window,
    group: Augroup,
    /// The file's window's own, put back.
    options: Vec<(&'static str, bool)>,
}

thread_local! {
    static PANE: RefCell<Option<Pane>> = const { RefCell::new(None) };
}

const BOUND: [(&str, bool); 4] = [("scrollbind", true), ("cursorbind", true), ("wrap", false), ("foldenable", false)];

pub fn close_pane() {
    let Some(pane) = PANE.take() else { return };
    let _ = pane.group.delete();
    if pane.file.is_valid() {
        for (name, was) in pane.options {
            let _ = pane.file.set_local_option(name, was);
        }
    }
    if pane.win.is_valid() {
        let _ = pane.win.close(true);
    }
}

/// Show, beside the file, who changed each of its lines; or stop.
pub fn toggle_pane() -> Result<()> {
    if PANE.with(|p| p.borrow().is_some()) {
        close_pane();
        return Ok(());
    }
    let (buf, file) = files::current()?;
    let (win, tick) = (Window::current(), buf.changedtick()?);
    let root = file.base.place.root.clone();
    ask(&file, None, move |blame| {
        if Window::current() == win && buf.changedtick().is_ok_and(|t| t == tick) {
            report(blame.map_err(Error::invalid).and_then(|b| open_pane(win, buf, b, root)));
        }
    })
}

fn open_pane(win: Window, buf: Buffer, blame: Blame, root: PathBuf) -> Result<()> {
    let lines = pane_lines(&blame, now());
    let width = lines.iter().map(|l| l.width() as u32).max().unwrap_or(1);
    let pane_buf = Buffer::scratch()?;
    pane_buf.set_option("bufhidden", "wipe")?;
    render(pane_buf, Namespace::create("abstract_git_pane"), &lines)?;
    pane_buf.set_option("modifiable", false)?;

    let cursor = win.cursor()?;
    let bar = !win.option::<String>("winbar")?.is_empty();
    let first = win.visible_lines()?.0;
    vimscript::command("leftabove vsplit")?;
    let pane = Window::current();
    pane.set_buffer(pane_buf)?;
    // A row of its own above the text, when the file has one.
    let winbar = Some(if bar { " Blame" } else { "" });
    WindowOptions { winbar, winfixwidth: Some(true), ..WindowOptions::bare() }.apply(pane)?;
    pane.set_width(width + 1)?;
    let options = BOUND.iter().map(|(name, _)| Ok((*name, win.option(name)?))).collect::<Result<Vec<_>>>()?;
    for w in [pane, win] {
        w.view_line(Some(first))?;
        w.set_cursor(cursor.0, 0)?;
        for (name, on) in BOUND {
            w.set_local_option(name, on)?;
        }
    }
    win.set_cursor(cursor.0, cursor.1)?;

    let opts = |desc: &str| KeymapOpts { silent: true, nowait: true, desc: Some(desc.into()), ..Default::default() };
    pane_buf.set_keymap_fn(Mode::Normal, "q", &opts("Close"), close_pane)?;
    pane_buf.set_keymap_fn(Mode::Normal, "<CR>", &opts("Show the commit"), move || {
        let commit = pane.cursor().ok().and_then(|(line, _)| blame.lines.get(line - 1)).map(|i| &blame.commits[*i]);
        if let Some(commit) = commit.filter(|c| c.exists()) {
            report(view::show_in(&root, &commit.sha));
        }
    })?;

    let group = Augroup::create("AbstractGitBlame", true)?;
    let end = || {
        let _ = lua::schedule(close_pane);
    };
    // The lines are not beside their own any more.
    Autocmd::new(["TextChanged", "TextChangedI"]).buffer(buf).group(group).create(move |_| end())?;
    Autocmd::new(["BufWinLeave"]).buffer(buf).group(group).create(move |_| end())?;
    Autocmd::new(["WinClosed"]).group(group).create(move |args| {
        if [pane, win].iter().any(|w| w.id().to_string() == args.matched) {
            end();
        }
    })?;
    PANE.set(Some(Pane { win: pane, file: win, group, options }));
    win.focus()?;
    Ok(vimscript::command("syncbind")?)
}

/// A line for each of the file's; those of one commit in a row say it once.
fn pane_lines(blame: &Blame, now: i64) -> Vec<Line> {
    let author = |c: &Commit| {
        let name = if c.exists() { c.author.as_str() } else { "Not committed yet" };
        if name.chars().count() <= MAX_AUTHOR {
            return name.to_string();
        }
        name.chars().take(MAX_AUTHOR - 1).chain(['…']).collect()
    };
    let authors: Vec<String> = blame.commits.iter().map(author).collect();
    let widest = authors.iter().map(|a| display_width(a) as usize).max().unwrap_or(0);
    let mut last = None;
    let line = |i: &usize| {
        let commit = &blame.commits[*i];
        if last.replace(*i) == Some(*i) {
            return Line::from_spans([Span::hl("│", DATE)]);
        }
        let pad = " ".repeat(widest - display_width(&authors[*i]) as usize);
        if !commit.exists() {
            return Line::from_spans([Span::hl(format!("{:8}  {}", "", authors[*i]), DATE)]);
        }
        Line::from_spans([
            Span::hl(commit.short(), SHA),
            Span::hl(format!("  {}{pad}  ", authors[*i]), AUTHOR),
            Span::hl(ago(commit.time, now), DATE),
        ])
    };
    blame.lines.iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_is_said_once_in_a_row() {
        let commit =
            |sha: &str, author: &str| Commit { sha: sha.repeat(40), author: author.into(), ..Default::default() };
        let blame = Blame {
            commits: vec![commit("a", "Ann"), commit("b", "A name that is much too long"), commit("0", "x")],
            lines: vec![0, 0, 1, 0, 2],
        };
        let lines: Vec<String> = pane_lines(&blame, 60).iter().map(Line::text).collect();
        assert_eq!(
            lines,
            [
                "aaaaaaaa  Ann                   1 minute ago",
                "│",
                "bbbbbbbb  A name that is much…  1 minute ago",
                "aaaaaaaa  Ann                   1 minute ago",
                "          Not committed yet",
            ]
        );
    }
}
