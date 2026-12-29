//! A directory as text: its names are the lines of a buffer. What is changed
//! there is done to the files by `:w`, for all such buffers at once: a line
//! that went from one to another moves its file.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use wl_nvim::extmark::{Chunk, Extmark, Namespace, VirtTextPos};
use wl_nvim::{Buffer, Buftype, KeymapOpts, Mode, TabPage, Window, editor, vimscript};
use wp_ui::geometry::{Dim, Position, Size};
use wp_ui::nvim::{self, Augroup, Border};
use wp_ui::text::{Line, Span, display_width};
use wp_ui::view::{CodeView, Level, Surface};
use wp_ui::widget::{Menu, MenuItem, MenuOptions, Popup, PopupOptions};
use wp_ui::{Error, Result};

use crate::disk;
use crate::explorer::{self, message, report, with_state};
use crate::fs;
use crate::hl;
use crate::plan::{self, Op, Wanted};
use crate::text;

pub const FILETYPE: &str = "abstract_directory";
const SCHEME: &str = "dir://";

/// A file or directory that was in some buffer.
#[derive(Clone)]
struct Known {
    path: PathBuf,
    is_dir: bool,
    /// Where it leads, a link.
    link: Option<String>,
}

/// A directory's buffer.
#[derive(Clone, Default)]
struct Dir {
    path: PathBuf,
    /// What was put in its text.
    shown: Vec<usize>,
    /// How many were not.
    hidden: usize,
    /// The text as it was drawn.
    drawn: Vec<String>,
    /// The buffer it was opened from.
    from: Option<Buffer>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Name,
    Newest,
    Largest,
}

struct Preview {
    surface: Surface,
    view: CodeView,
    path: Option<PathBuf>,
}

thread_local! {
    /// By the number in their mark. They follow what is done to the files, so
    /// that text brought back by an undo is still about the right ones.
    static KNOWN: RefCell<Vec<Known>> = const { RefCell::new(Vec::new()) };
    static IDS: RefCell<HashMap<PathBuf, usize>> = RefCell::default();
    static DIRS: RefCell<HashMap<Buffer, Dir>> = RefCell::default();
    static HIDDEN: Cell<bool> = const { Cell::new(false) };
    static ORDER: Cell<Order> = const { Cell::new(Order::Name) };
    /// The entry to go to in the directory that opens.
    static SELECT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static PREVIEW: RefCell<Option<Preview>> = const { RefCell::new(None) };
}

fn ns() -> Namespace {
    Namespace::create("abstract_directory")
}

fn known(id: usize) -> Option<Known> {
    KNOWN.with_borrow(|k| k.get(id).cloned())
}

fn dir_of(buf: Buffer) -> Option<Dir> {
    DIRS.with_borrow(|d| d.get(&buf).cloned())
}

fn is_modified(buf: Buffer) -> bool {
    buf.option("modified").unwrap_or(false)
}

/// Without `.` and `..`, or a `/` at its end.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {},
            Component::ParentDir => {
                out.pop();
            },
            part => out.push(part),
        }
    }
    out
}

fn buffer_name(dir: &Path) -> String {
    let path = dir.to_string_lossy();
    format!("{SCHEME}{}/", path.trim_end_matches('/'))
}

fn cwd() -> PathBuf {
    PathBuf::from(vimscript::call::<String>("getcwd", ()).unwrap_or_default())
}

// ---- Opening ----------------------------------------------------------------

/// The directory of the current file, the cursor on the file; from a
/// directory, the one it is in.
pub fn open_here() -> Result<()> {
    let here = Window::current();
    let is_side = |w: Window| {
        w.is_float() || w.buffer().is_ok_and(explorer::is_ours) || w.option::<bool>("winfixwidth").unwrap_or(false)
    };
    if is_side(here) {
        to_file_window()?;
    }
    let buf = Buffer::current();
    if let Some(dir) = dir_of(buf) {
        return match dir.path.parent() {
            Some(parent) => open_at(parent, Some(&dir.path)),
            None => Ok(()),
        };
    }
    let name = PathBuf::from(buf.name().unwrap_or_default());
    match name
        .parent()
        .filter(|d| buf.buftype().ok() == Some(Buftype::Normal) && d.is_absolute() && d.is_dir())
    {
        Some(dir) => open_at(dir, Some(&name)),
        None => open_at(&cwd(), None),
    }
}

/// Edit `dir` in the window files open in.
pub fn open_dir(dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        return Err(Error::invalid(format!("{} is not a directory", dir.display())));
    }
    let here = Window::current();
    if here.is_float() || here.buffer().is_ok_and(explorer::is_ours) {
        to_file_window()?;
    }
    open_at(dir, None)
}

/// To the window files open in, made if there is none.
fn to_file_window() -> Result<()> {
    let fits = |w: &Window| w.is_valid() && !w.is_float() && !w.buffer().is_ok_and(explorer::is_ours);
    let tab = TabPage::current();
    let last = with_state(|s| s.last_win).flatten().filter(|w| fits(w) && w.tabpage().is_ok_and(|t| t == tab));
    match last.or_else(|| tab.windows().unwrap_or_default().into_iter().find(fits)) {
        Some(win) => Ok(win.focus()?),
        None => Ok(vimscript::command("botright vsplit | enew")?),
    }
}

fn open_at(dir: &Path, select: Option<&Path>) -> Result<()> {
    let dir = clean(&if dir.is_absolute() { dir.to_path_buf() } else { cwd().join(dir) });
    if !dir.is_dir() {
        return Err(Error::invalid(format!("{} is not a directory", dir.display())));
    }
    let here = Buffer::current();
    // From one directory to another, `'#'` stays the file.
    let (from, keep) = dir_of(here).map_or((Some(here), ""), |d| (d.from, "keepalt "));
    SELECT.set(select.map(Path::to_path_buf));
    let buf = Buffer::from_id(vimscript::call("bufadd", (buffer_name(&dir),))?);
    // Not `win.set_buffer()`: `'#'` and the jumps are to be right.
    vimscript::command(&format!("{keep}buffer {}", buf.id()))?;
    DIRS.with_borrow_mut(|d| {
        if let Some(d) = d.get_mut(&buf) {
            d.from = from.filter(|f| *f != buf);
        }
    });
    select_wanted(buf);
    Ok(())
}

/// The cursor on what [`SELECT`] says.
fn select_wanted(buf: Buffer) {
    let Some(path) = SELECT.take() else { return };
    let Some(id) = IDS.with_borrow(|ids| ids.get(&path).copied()) else { return };
    let row = buf.lines(..).unwrap_or_default().iter().position(|l| text::find(l).is_some_and(|(_, i)| i == id));
    if let Some(row) = row {
        let _ = Window::current().set_cursor(row + 1, text::MARK);
    }
}

// ---- Its text ---------------------------------------------------------------

/// The number of `entry`.
fn learn(entry: &fs::Entry) -> usize {
    let link = entry.is_link.then(|| std::fs::read_link(&entry.path).map(|l| l.to_string_lossy().into_owned()));
    let new = Known { path: entry.path.clone(), is_dir: entry.is_dir, link: link.and_then(|l| l.ok()) };
    KNOWN.with_borrow_mut(|known| {
        let id = IDS.with_borrow_mut(|ids| *ids.entry(entry.path.clone()).or_insert(known.len()));
        match known.get_mut(id) {
            Some(k) => *k = new,
            None => known.push(new),
        }
        id
    })
}

/// What is in `dir`, sorted, and how many are hidden.
fn list(dir: &Path) -> (Vec<fs::Entry>, usize) {
    let by_name = with_state(|s| s.config.hide_by_name.clone()).unwrap_or_default();
    let dirs_first = with_state(|s| s.config.dirs_first).unwrap_or(true);
    let mut entries = fs::list(dir);
    let all = entries.len();
    if !HIDDEN.get() {
        entries.retain(|e| !e.name.starts_with('.') && !by_name.contains(&e.name));
    }
    fs::sort(&mut entries, dirs_first);
    let order = ORDER.get();
    if order != Order::Name {
        let meta = |e: &fs::Entry| e.path.symlink_metadata().ok();
        entries.sort_by_cached_key(|e| {
            let m = meta(e);
            let key = match order {
                Order::Newest => m
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos()),
                _ => m.map_or(0, |m| u128::from(m.len())),
            };
            (dirs_first && !e.is_dir, std::cmp::Reverse(key))
        });
    }
    let hidden = all - entries.len();
    (entries, hidden)
}

fn line_of(id: usize) -> String {
    let Some(k) = known(id) else { return String::new() };
    format!("{}{}{}", text::mark(id), plan::shown_name(&k.path), if k.is_dir { "/" } else { "" })
}

/// Read the directory into its buffer again. What was changed there is gone
/// (an undo brings it back).
fn read(buf: Buffer) -> Result<()> {
    let Some(dir) = dir_of(buf) else { return Ok(()) };
    let (entries, hidden) = list(&dir.path);
    let shown: Vec<usize> = entries.iter().map(learn).collect();
    let lines: Vec<String> = shown.iter().map(|id| line_of(*id)).collect();
    DIRS.with_borrow_mut(|d| {
        if let Some(d) = d.get_mut(&buf) {
            (d.shown, d.hidden) = (shown, hidden);
        }
    });
    let lines = if lines.is_empty() { vec![String::new()] } else { lines };
    if buf.lines(..)? != lines {
        // The cursors stay on their files.
        let on = |w: &Window| {
            let row = w.cursor().ok()?.0;
            Some((*w, row, text::find(&buf.line(row - 1).ok()??).map(|(_, id)| id)))
        };
        let wins: Vec<_> = windows(buf).iter().filter_map(on).collect();
        buf.set_lines(.., &lines)?;
        forget_drawn(buf);
        for (win, row, id) in wins {
            let at = id.and_then(|id| lines.iter().position(|l| text::find(l).is_some_and(|(_, i)| i == id)));
            let row = at.map_or(row.min(lines.len()), |i| i + 1);
            let _ = win.set_cursor(row, text::name_start(&lines[row - 1]));
        }
    }
    buf.set_option("modified", false)?;
    draw(buf)?;
    for win in windows(buf) {
        dress(win, buf)?;
    }
    Ok(())
}

fn windows(buf: Buffer) -> Vec<Window> {
    Window::list().into_iter().filter(|w| w.buffer().is_ok_and(|b| b == buf)).collect()
}

/// `dir://…` is to be read (`BufReadCmd`).
fn load(buf: Buffer, name: &str) -> Result<()> {
    let asked = PathBuf::from(name.strip_prefix(SCHEME).unwrap_or(name));
    let path = clean(&if asked.is_absolute() { asked } else { cwd().join(asked) });
    let proper = buffer_name(&path);
    if buf.name()? != proper {
        if Buffer::list().into_iter().any(|b| b.name().is_ok_and(|n| n == proper)) {
            // It is open already.
            return nvim::schedule(move || {
                if windows(buf).contains(&Window::current()) {
                    report(open_at(&path, None));
                }
                let _ = buf.delete(true);
            });
        }
        buf.set_name(&proper)?;
    }
    buf.set_option("buftype", "acwrite")?;
    buf.set_option("bufhidden", "hide")?;
    buf.set_option("buflisted", false)?;
    buf.set_option("swapfile", false)?;
    if !path.is_dir() {
        buf.set_option("modified", false)?;
        return Err(Error::invalid(format!("{} is not a directory", path.display())));
    }
    let from = dir_of(buf).and_then(|d| d.from);
    DIRS.with_borrow_mut(|d| d.insert(buf, Dir { path, from, ..Default::default() }));
    // Reading it is nothing to undo.
    let levels: i64 = buf.option("undolevels")?;
    buf.set_option("undolevels", -1)?;
    let done = read(buf);
    buf.set_option("undolevels", levels)?;
    done?;
    if buf.option::<String>("filetype")? != FILETYPE {
        buf.set_option("filetype", FILETYPE)?;
        keys(buf)?;
    }
    Ok(())
}

/// How a window shows a directory; what it shows next has its own options.
fn dress(win: Window, buf: Buffer) -> Result<()> {
    let Some(dir) = dir_of(buf) else { return Ok(()) };
    win.set_local_option("conceallevel", 3)?;
    win.set_local_option("concealcursor", "nvic")?;
    for off in ["wrap", "spell", "list", "number", "relativenumber", "foldenable"] {
        win.set_local_option(off, false)?;
    }
    win.set_local_option("signcolumn", "no")?;
    win.set_local_option("foldcolumn", "0")?;
    let path = fs::display(&dir.path).replace('%', "%%");
    let hidden = if dir.hidden > 0 { format!("%#{}#  {} hidden", hl::HIDDEN, dir.hidden) } else { String::new() };
    let slash = if path.ends_with('/') { "" } else { "/" };
    win.set_local_option("winbar", format!(" %#{}#{path}{slash}{hidden}", hl::ROOT))?;
    Ok(())
}

/// All lines are to be drawn again.
fn forget_drawn(buf: Buffer) {
    DIRS.with_borrow_mut(|d| {
        if let Some(d) = d.get_mut(&buf) {
            d.drawn.clear();
        }
    });
}

/// Colours, icons and where links lead, for the lines that are not as they
/// were drawn.
fn draw(buf: Buffer) -> Result<()> {
    let Some(dir) = dir_of(buf) else { return Ok(()) };
    let lines = buf.lines(..)?;
    let old = &dir.drawn;
    let same = lines.iter().zip(old).take_while(|(a, b)| a == b).count();
    if same == lines.len() && same == old.len() {
        return Ok(());
    }
    let most = lines.len().min(old.len()) - same;
    let tail = lines.iter().rev().zip(old.iter().rev()).take(most).take_while(|(a, b)| a == b).count();
    // A deleted line's marks are left on the one after it.
    let range = same.saturating_sub(1)..(lines.len() - tail + 1).min(lines.len());
    buf.clear_namespace(ns(), range.clone())?;
    let icons = with_state(|s| s.config.icons.clone()).unwrap_or_default();
    for row in range {
        draw_line(buf, row, &lines[row], &dir.path, &icons)?;
    }
    DIRS.with_borrow_mut(|d| {
        if let Some(d) = d.get_mut(&buf) {
            d.drawn = lines;
        }
    });
    Ok(())
}

fn draw_line(buf: Buffer, row: usize, line: &str, dir: &Path, icons: &crate::config::Icons) -> Result<()> {
    let (id, name) = text::parse(line);
    if name.is_empty() && id.is_none() {
        return Ok(());
    }
    let entry = id.and_then(known);
    let at = text::name_start(line);
    if at > 0 {
        let mark = Extmark { end_col: Some(at), conceal: Some(None), ..Default::default() };
        buf.set_extmark(ns(), row, at - text::MARK, &mark)?;
    }
    let is_dir = entry.as_ref().map_or(name.ends_with('/'), |e| e.is_dir);
    let own = entry.as_ref().is_some_and(|e| {
        let shown = plan::shown_name(&e.path);
        e.path.parent() == Some(dir) && name.strip_suffix('/').filter(|_| e.is_dir).unwrap_or(&name) == shown
    });
    let (icon, icon_hl) = if is_dir {
        (icons.folder_closed.clone(), hl::DIRECTORY_ICON.to_string())
    } else {
        icons
            .file_icons
            .then(|| wp_ui::icons::file(&name))
            .flatten()
            .unwrap_or_else(|| (icons.default_file.clone(), hl::FILE_ICON.to_string()))
    };
    let icon = Extmark {
        virt_text: vec![Chunk::new(format!("{icon} "), Some(icon_hl))],
        virt_text_pos: VirtTextPos::Inline,
        right_gravity: Some(false),
        ..Default::default()
    };
    buf.set_extmark(ns(), row, at, &icon)?;
    let group = match &entry {
        None => hl::GIT_ADDED,
        Some(_) if !own => hl::GIT_MODIFIED,
        Some(_) if name.starts_with('.') => hl::HIDDEN,
        Some(e) if e.link.is_some() => hl::SYMLINK,
        Some(e) if e.is_dir => hl::DIRECTORY,
        Some(_) => hl::FILE,
    };
    buf.highlight(ns(), row, 0, line.len(), group)?;
    if let Some(link) = entry.and_then(|e| e.link) {
        let text = vec![Chunk::new(format!("→ {}", link.replace('\n', "␤")), Some(hl::HIDDEN))];
        buf.set_extmark(ns(), row, line.len(), &Extmark { virt_text: text, ..Default::default() })?;
    }
    Ok(())
}

/// The text was changed.
fn changed(buf: Buffer) -> Result<()> {
    let Some(dir) = dir_of(buf) else { return Ok(()) };
    // Not while going through what was undone: that would end it.
    let newest = || vimscript::eval::<bool>("undotree().seq_cur == undotree().seq_last ? v:true : v:false");
    let lost = text::heal(&dir.drawn, &buf.lines(..)?);
    if !lost.is_empty() && newest()? {
        let win = Window::current();
        let (row, col) = win.cursor()?;
        for (i, line) in &lost {
            let now = buf.line(*i)?.unwrap_or_default();
            buf.set_lines(*i..*i + 1, [line])?;
            if *i + 1 == row {
                // As far from the end as it was.
                win.set_cursor(row, line.len().saturating_sub(now.len().saturating_sub(col)).max(text::MARK))?;
            }
        }
    }
    // A command may have replaced lines by the same (`:sort`, an undo), which
    // moves their decoration; typing changes no others.
    if !editor::mode().starts_with('i') {
        forget_drawn(buf);
    }
    draw(buf)?;
    keep_off_mark()
}

/// The cursor is never on what isn't seen.
fn keep_off_mark() -> Result<()> {
    let win = Window::current();
    let (row, col) = win.cursor()?;
    let line = win.buffer()?.line(row - 1)?.unwrap_or_default();
    let start = text::name_start(&line);
    if col < start {
        win.set_cursor(row, start)?;
    }
    Ok(())
}

// ---- Writing it -------------------------------------------------------------

struct OnDisk;

impl plan::Disk for OnDisk {
    fn exists(&self, path: &Path) -> bool {
        disk::exists(path)
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

/// What the text of `buf` says.
fn wanted(buf: Buffer) -> Result<plan::Dir> {
    let dir = dir_of(buf).unwrap_or_default();
    let mut lines = Vec::new();
    for (row, line) in buf.lines(..)?.iter().enumerate() {
        let (id, name) = text::parse(line);
        let bad = |why: &str| Error::invalid(format!("{}, line {}: {why}", fs::display(&dir.path), row + 1));
        if name.trim().is_empty() {
            if id.is_some() {
                return Err(bad("the name is empty (delete the line to delete the file)"));
            }
            continue;
        }
        let from = match id {
            Some(id) => Some(known(id).ok_or_else(|| bad("no such file is known here"))?),
            None => None,
        };
        // Two lines made one.
        if from.is_some() && text::find(&name).is_some_and(|(_, id)| known(id).is_some()) {
            return Err(bad("two files in one line"));
        }
        lines.push(Wanted { name, from: from.map(|k| (k.path, k.is_dir)) });
    }
    let shown = dir.shown.iter().filter_map(|id| Some(known(*id)?.path)).collect();
    Ok(plan::Dir { path: dir.path, shown, lines })
}

/// Do what was changed, in all directories.
fn write(buf: Buffer) -> Result<()> {
    let mut bufs: Vec<Buffer> = DIRS.with_borrow(|d| d.keys().copied().collect());
    bufs.retain(|b| b.is_loaded() && (*b == buf || is_modified(*b)));
    bufs.sort_unstable();
    let dirs = bufs.iter().map(|b| wanted(*b)).collect::<Result<Vec<_>>>()?;
    let ops = plan::changes(&dirs, &OnDisk).map_err(Error::invalid)?;
    if !ops.is_empty() {
        let steps = plan::steps(&ops, &aside).map_err(Error::invalid)?;
        let base = dir_of(buf).map(|d| d.path).unwrap_or_default();
        if !crate::confirm::ask(&ops, &base)? {
            message("Nothing was changed", Level::Info);
            return Ok(());
        }
        let (done, error) = disk::apply(&ops, &steps);
        if let Some(e) = error {
            let n = done.len();
            message(&format!("{e}\nStopped after {n} of {}; `u` brings the text back", steps.len()), Level::Error);
        }
    }
    for buf in bufs.into_iter().filter(|b| b.is_valid()) {
        read(buf)?;
    }
    explorer::refresh_soon();
    Ok(())
}

/// A free name beside `path`.
fn aside(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    (0..)
        .map(|n| path.with_file_name(format!(".{name}.{}-{n}", std::process::id())))
        .find(|p| !disk::exists(p))
        .unwrap_or_else(|| path.to_path_buf())
}

/// `done` was done to the files, from here or elsewhere: what is known of
/// them goes along, and so do the directories that are open.
pub fn follow(done: &[Op]) {
    let after = plan::Follow::new(done);
    let gone = KNOWN.with_borrow_mut(|known| {
        let mut gone = Vec::new();
        for (id, k) in known.iter_mut().enumerate() {
            match after.of(&k.path) {
                Some(path) => k.path = path,
                None => gone.push(id),
            }
        }
        IDS.set(known.iter().enumerate().map(|(id, k)| (k.path.clone(), id)).collect());
        gone
    });
    // What is there now goes before what was.
    KNOWN.with_borrow(|known| {
        IDS.with_borrow_mut(|ids| {
            for (id, k) in known.iter().enumerate() {
                if gone.binary_search(&id).is_err() {
                    ids.insert(k.path.clone(), id);
                }
            }
        });
    });
    let dirs: Vec<(Buffer, PathBuf)> = DIRS.with_borrow(|d| d.iter().map(|(b, d)| (*b, d.path.clone())).collect());
    for (buf, path) in dirs {
        match after.of(&path) {
            Some(to) if to == path => {},
            Some(to) => {
                DIRS.with_borrow_mut(|d| {
                    if let Some(d) = d.get_mut(&buf) {
                        d.path = to.clone();
                    }
                });
                let _ = buf.set_name(&buffer_name(&to));
            },
            None => {
                // Where it is on screen, the nearest that is left.
                let left = path.ancestors().find(|p| p.is_dir()).map(Path::to_path_buf);
                for win in windows(buf) {
                    let left = left.clone().unwrap_or_else(cwd);
                    let _ = win.call(move || {
                        report(open_at(&left, None));
                        Ok(())
                    });
                }
                DIRS.with_borrow_mut(|d| d.remove(&buf));
                let _ = buf.delete(true);
            },
        }
    }
    refresh_shown();
}

/// Read those on screen again that have no changes.
pub fn refresh_shown() {
    let bufs: Vec<Buffer> = DIRS.with_borrow(|d| d.keys().copied().collect());
    for buf in bufs {
        if buf.is_loaded() && !is_modified(buf) && !windows(buf).is_empty() {
            report(read(buf));
        }
    }
}

/// Read them all again, shown another way: not over changes.
fn show_otherwise(change: impl FnOnce()) -> Result<()> {
    let buf = Buffer::current();
    if is_modified(buf) {
        message("There are unsaved changes: `:w` or undo them first", Level::Warn);
        return Ok(());
    }
    change();
    read(buf)?;
    refresh_shown();
    Ok(())
}

// ---- Keys -------------------------------------------------------------------

/// The keys, what they do, and how.
type Key = (&'static str, &'static str, fn() -> Result<()>);

const KEYS: &[Key] = &[
    ("<CR>", "open the file / directory", || open_entry("")),
    ("<C-s>", "open in a vertical split", || open_entry("vsplit")),
    ("<C-h>", "open in a split", || open_entry("split")),
    ("<C-t>", "open in a tab", || open_entry("tab split")),
    ("<C-p>", "preview", toggle_preview),
    ("<C-c>", "back to the file", leave),
    ("<C-l>", "read it again", || show_otherwise(|| {})),
    ("-", "the directory it is in", open_here),
    ("_", "the working directory", || open_at(&cwd(), None)),
    ("`", "make it the working directory (:cd)", || change_dir("cd")),
    ("~", "make it the tab's working directory (:tcd)", || change_dir("tcd")),
    ("gs", "sort", sort_menu),
    ("gx", "open with the system's program", open_outside),
    ("g.", "show / hide hidden files", || show_otherwise(|| HIDDEN.set(!HIDDEN.get()))),
    ("g?", "this help", help),
];

fn keys(buf: Buffer) -> Result<()> {
    let opts = |desc: &str| KeymapOpts { silent: true, nowait: true, desc: Some(desc.into()), ..Default::default() };
    for (lhs, desc, f) in KEYS {
        buf.set_keymap_fn(Mode::Normal, lhs, &opts(desc), move || report(f()))?;
    }
    // To the start of the name, not of the line.
    for lhs in ["0", "^", "<Home>"] {
        for mode in [Mode::Normal, Mode::Visual, Mode::OperatorPending] {
            buf.set_keymap_fn(mode, lhs, &opts("Start of the name"), || {
                let _ = to_name();
            })?;
        }
    }
    for (lhs, key, desc) in
        [("I", "i", "Insert before the name"), ("cc", "C", "Another name"), ("S", "C", "Another name")]
    {
        buf.set_keymap_fn(Mode::Normal, lhs, &opts(desc), move || {
            if let Ok((_, _, empty)) = name_here()
                && to_name().is_ok()
            {
                // Before what was typed after it.
                editor::feedkeys(if empty { "A" } else { key }, "ni", false);
            }
        })?;
    }
    Ok(())
}

/// The cursor's line, where its name starts, and whether that is empty.
fn name_here() -> Result<(usize, usize, bool)> {
    let win = Window::current();
    let row = win.cursor()?.0;
    let line = win.buffer()?.line(row - 1)?.unwrap_or_default();
    let start = text::name_start(&line);
    Ok((row, start, start == line.len()))
}

fn to_name() -> Result<()> {
    let (row, start, _) = name_here()?;
    Ok(Window::current().set_cursor(row, start)?)
}

/// The file in the cursor's line.
fn current() -> Option<Known> {
    let row = Window::current().cursor().ok()?.0;
    known(text::find(&Buffer::current().line(row - 1).ok()??)?.1)
}

fn open_entry(split: &str) -> Result<()> {
    let Some(entry) = current() else {
        message("It isn't there yet: `:w` first", Level::Info);
        return Ok(());
    };
    if !disk::exists(&entry.path) {
        return Err(Error::invalid(format!("{} is no longer there", entry.path.display())));
    }
    close_preview();
    if !split.is_empty() {
        vimscript::command(split)?;
    }
    if entry.path.is_dir() {
        return open_at(&entry.path, None);
    }
    let file: String = vimscript::call("fnameescape", (entry.path.to_string_lossy().into_owned(),))?;
    // `'#'` stays the file the directory was opened from.
    Ok(vimscript::command(&format!("keepalt edit {file}"))?)
}

fn leave() -> Result<()> {
    close_preview();
    let from = dir_of(Buffer::current()).and_then(|d| d.from).filter(|b| b.is_valid());
    match from {
        Some(from) => Ok(vimscript::command(&format!("buffer {}", from.id()))?),
        None => Ok(vimscript::command("enew")?),
    }
}

fn change_dir(command: &str) -> Result<()> {
    let Some(dir) = dir_of(Buffer::current()) else { return Ok(()) };
    let path: String = vimscript::call("fnameescape", (dir.path.to_string_lossy().into_owned(),))?;
    vimscript::command(&format!("{command} {path}"))?;
    message(&format!("Working directory: {}", fs::display(&dir.path)), Level::Info);
    Ok(())
}

fn sort_menu() -> Result<()> {
    let orders = [("Name", Order::Name), ("Newest", Order::Newest), ("Largest", Order::Largest)];
    let items = orders.map(|(name, order)| MenuItem::new(name, order)).into();
    let menu = Menu::new(
        items,
        MenuOptions {
            title: Some(" Sort ".into()),
            size: Size { width: Dim::Fit { min: 16, max: 40 }, height: Dim::Cells(3) },
            ..Default::default()
        },
    )?;
    menu.selected().set(orders.iter().position(|(_, o)| *o == ORDER.get()).unwrap_or(0));
    menu.open(|order| {
        if let Some(order) = order {
            report(show_otherwise(|| ORDER.set(order)));
        }
    })
}

fn open_outside() -> Result<()> {
    let Some(entry) = current() else { return Ok(()) };
    let open: mlua::Function = wl_nvim::lua::vim()?.get::<mlua::Table>("ui")?.get("open")?;
    let (_, error): (mlua::Value, Option<String>) = open.call(entry.path.to_string_lossy().as_ref())?;
    error.map_or(Ok(()), |e| Err(Error::invalid(e)))
}

fn help() -> Result<()> {
    let wide = KEYS.iter().map(|(k, ..)| display_width(k)).max().unwrap_or(0) as usize;
    let mut lines: Vec<Line> = KEYS
        .iter()
        .map(|(lhs, desc, _)| {
            Line::from_spans([Span::hl(format!(" {lhs:<wide$}  "), hl::SOURCE_ACTIVE), Span::raw(format!("{desc} "))])
        })
        .collect();
    lines.push(Line::from_spans([Span::raw("")]));
    for note in [
        "Edit the names as text, then :w",
        "A new line: a new file, or a directory with / at its end",
        "dd and p in another directory moves, yy and p copies",
    ] {
        lines.push(Line::from_spans([Span::hl(format!(" {note} "), hl::HIDDEN)]));
    }
    let popup = Popup::new(PopupOptions {
        title: Some(" Directory keys ".into()),
        size: Size::fit_content(100, 40),
        locked: true,
        close_on_leave: true,
        ..Default::default()
    })?;
    popup.set_content(&lines)?;
    for lhs in ["q", "<Esc>", "g?"] {
        let p = popup.clone();
        popup.on_key("n", lhs, move || p.close())?;
    }
    popup.open()
}

// ---- Preview ----------------------------------------------------------------

fn toggle_preview() -> Result<()> {
    if PREVIEW.with_borrow(Option::is_some) {
        close_preview();
        return Ok(());
    }
    let win = Window::current();
    let (row, col) = win.position()?;
    let (w, h) = (win.width()?, win.height()?);
    // The right half of the window.
    let width = (w / 2).max(20);
    let view = CodeView::new()?;
    let widget = view.clone();
    let surface = Surface::float(PopupOptions {
        size: Size { width: Dim::Cells(width.saturating_sub(2)), height: Dim::Cells(h.saturating_sub(3).max(3)) },
        position: Position::At { row: row as f64 + 1.0, col: (col as u32 + w - width) as f64 },
        border: Border::Rounded,
        focusable: false,
        enter: false,
        ..Default::default()
    })?
    .hide_on_esc(false)
    .show(move || widget.widget())?;
    PREVIEW.set(Some(Preview { surface, view, path: None }));
    update_preview()
}

fn close_preview() {
    if let Some(p) = PREVIEW.take() {
        p.surface.close();
    }
}

fn update_preview() -> Result<()> {
    let Some(entry) = current() else { return Ok(()) };
    let view = PREVIEW.with_borrow_mut(|p| {
        let p = p.as_mut().filter(|p| p.path.as_ref() != Some(&entry.path))?;
        p.path = Some(entry.path.clone());
        Some(p.view.clone())
    });
    let Some(view) = view else { return Ok(()) };
    if entry.path.is_dir() {
        let names: Vec<String> = list(&entry.path)
            .0
            .iter()
            .map(|e| format!("{}{}", e.name, if e.is_dir { "/" } else { "" }))
            .collect();
        return view.set_content(&names, "");
    }
    explorer::show_file(&view, &entry.path)
}

// ---- Installing it ----------------------------------------------------------

pub fn install(group: Augroup) -> Result<()> {
    HIDDEN.set(with_state(|s| s.config.show_hidden).unwrap_or(false));
    const ALL: Option<&str> = Some("dir://*");
    let on = |events: &[&str], f: fn(Buffer) -> Result<()>| {
        nvim::autocmd(events, ALL, Some(group), move |args| report(f(args.buf)))
    };
    nvim::autocmd(&["BufReadCmd"], ALL, Some(group), |args| report(load(args.buf, &args.file)))?;
    on(&["BufWriteCmd"], write)?;
    on(&["BufWinEnter"], |buf| dress(Window::current(), buf))?;
    on(&["BufEnter"], |buf| if is_modified(buf) || !buf.is_loaded() { Ok(()) } else { read(buf) })?;
    on(&["TextChanged", "TextChangedI", "TextChangedP"], changed)?;
    on(&["CursorMoved", "CursorMovedI"], |_| {
        keep_off_mark()?;
        update_preview()
    })?;
    on(&["BufLeave", "WinLeave"], |_| {
        close_preview();
        Ok(())
    })?;
    on(&["BufWipeout"], |buf| {
        DIRS.with_borrow_mut(|d| d.remove(&buf));
        Ok(())
    })?;
    Ok(())
}
