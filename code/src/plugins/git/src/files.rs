//! The files being followed: what git has of each, and what changed since.
//!
//! What git has is read on a thread, when a file is opened and when its
//! repository changes ([`crate::watch`]). The text is compared with it after
//! every change.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use wl_nvim::lua::{self, Timer};
use wl_nvim::{Buffer, Buftype, Hunk, diff, vimscript};
use wp_ui::{Error, Result};

use crate::hunks::{self, Counts};
use crate::repo::{self, Entry, Loaded, Place};
use crate::setup::{config, report};
use crate::text::{self, Format, Text};
use crate::{draw, watch};

/// A version git has of a file, as text of the buffer's kind.
#[derive(Debug)]
pub struct Version {
    pub text: Text,
    pub format: Format,
}

/// What git has.
#[derive(Clone, Debug)]
pub struct Base {
    pub place: Place,
    pub head: String,
    pub entry: Option<Entry>,
    /// What is staged; `None` when git doesn't have the file, or it is no
    /// text.
    pub index: Option<Rc<Version>>,
    pub committed: Option<Rc<Version>>,
    /// From what is committed to what is staged.
    pub staged: Vec<Hunk>,
}

/// A buffer's file, as last compared.
#[derive(Clone, Debug)]
pub struct File {
    pub base: Rc<Base>,
    pub text: Rc<Text>,
    /// From what is staged to the buffer.
    pub hunks: Rc<Vec<Hunk>>,
    pub counts: Counts,
}

#[derive(Default)]
struct Slot {
    file: Option<File>,
    /// Counts the loads: an answer to an old question is not taken.
    load: u64,
    /// Compares the text a moment after it changed.
    timer: Option<Timer>,
}

/// The branch of a file, and how many of its lines aren't staged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// The branch, or the commit when on none.
    pub head: String,
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
}

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static SLOTS: RefCell<HashMap<Buffer, Slot>> = RefCell::default();
}

fn slot<R>(buf: Buffer, f: impl FnOnce(&mut Slot) -> R) -> Option<R> {
    SLOTS.with(|s| s.borrow_mut().get_mut(&buf).map(f))
}

pub fn is_enabled() -> bool {
    ENABLED.get()
}

/// Follow the open files, or none.
pub fn set_enabled(on: bool) {
    if ENABLED.replace(on) == on {
        return;
    }
    if on {
        Buffer::list().into_iter().filter(|b| b.is_loaded()).for_each(load);
    } else {
        let all: Vec<Buffer> = SLOTS.with(|s| s.borrow().keys().copied().collect());
        all.into_iter().for_each(forget);
        watch::stop();
        redraw_status();
    }
}

/// The file in `buf`, if it is in a repository.
pub fn get(buf: Buffer) -> Option<File> {
    slot(buf, |s| s.file.clone()).flatten()
}

/// The file in the current buffer, as it is right now.
pub fn current() -> Result<(Buffer, File)> {
    let buf = Buffer::current();
    let file = get(buf).ok_or_else(|| Error::invalid("not a file in a git repository"))?;
    if !file.base.place.is_current(file.base.entry.as_ref()) {
        // Something was staged elsewhere, just now.
        let path = PathBuf::from(buf.name()?);
        slot(buf, |s| s.load += 1);
        accept(buf, repo::load(&path))?;
    } else {
        compare(buf)?;
    }
    Ok((buf, get(buf).ok_or_else(|| Error::invalid("not in the repository any more"))?))
}

pub fn status(buf: Buffer) -> Option<Status> {
    let file = get(buf)?;
    let Counts { added, changed, removed } = file.counts;
    Some(Status { head: file.base.head.clone(), added, changed, removed })
}

/// The buffers whose files are in the repository with this `.git`.
pub fn of(git_dir: &std::path::Path) -> Vec<Buffer> {
    let here = |s: &Slot| s.file.as_ref().is_some_and(|f| f.base.place.git_dir == git_dir);
    SLOTS.with(|s| s.borrow().iter().filter(|(_, s)| here(s)).map(|(b, _)| *b).collect())
}

/// The path of the file in `buf`, if it is one to follow.
fn path(buf: Buffer) -> Option<PathBuf> {
    let name = buf.name().ok().filter(|n| !n.is_empty() && !n.contains("://"))?;
    // Lines that end in CR alone are no lines to git.
    let followed =
        buf.is_loaded() && buf.buftype().ok()? == Buftype::Normal && buf.option::<String>("fileformat").ok()? != "mac";
    followed.then(|| name.into())
}

/// Ask git about the file in `buf`; the signs follow.
pub fn load(buf: Buffer) {
    if !is_enabled() {
        return;
    }
    let Some(path) = path(buf) else { return forget(buf) };
    let load = SLOTS.with(|s| {
        let mut slots = s.borrow_mut();
        let slot = slots.entry(buf).or_default();
        slot.load += 1;
        slot.load
    });
    let asked = lua::background(
        move || repo::load(&path),
        move |loaded| {
            if slot(buf, |s| s.load) == Some(load) && buf.is_valid() {
                report(accept(buf, loaded));
            }
        },
    );
    report(asked.map_err(Into::into));
}

/// Take what git said about the file in `buf`.
fn accept(buf: Buffer, loaded: Option<Loaded>) -> Result<()> {
    let Some(loaded) = loaded else {
        let known = slot(buf, |s| s.file.take()).flatten().is_some();
        if known {
            draw::clear(buf);
            redraw_status();
        }
        return Ok(());
    };
    watch::start(&loaded.place.git_dir);
    let dos = buf.option::<String>("fileformat")? == "dos";
    let encoding: String = buf.option("fileencoding")?;
    let version = |blob: Option<Vec<u8>>| {
        // What git takes for binary, and what is being merged, has no signs.
        blob.filter(|b| !b.iter().take(8000).any(|b| *b == 0) && !loaded.conflict).map(|blob| {
            let (text, format) = text::decode(&blob, dos, &encoding, &iconv);
            Rc::new(Version { text, format })
        })
    };
    let (index, committed) = (version(loaded.index), version(loaded.committed));
    let staged = staged(committed.as_deref(), index.as_deref())?;
    let Loaded { place, head, entry, .. } = loaded;
    set(buf, Base { place, head, entry, index, committed, staged })
}

/// From what is committed (nothing, of a new file) to what is staged.
fn staged(committed: Option<&Version>, index: Option<&Version>) -> Result<Vec<Hunk>> {
    let Some(index) = index else { return Ok(Vec::new()) };
    Ok(diff::hunks(committed.map_or(&[], |c| c.text.bytes()), index.text.bytes())?)
}

/// `buf`'s file has a new base.
fn set(buf: Buffer, base: Base) -> Result<()> {
    let base = Rc::new(base);
    let head = slot(buf, |s| s.file.as_ref().map(|f| f.base.head.clone())).flatten();
    let same_head = head.as_deref() == Some(&base.head);
    slot(buf, |s| {
        let file = File { base, text: Rc::default(), hunks: Rc::default(), counts: Counts::default() };
        let before = s.file.replace(file);
        // Until it is compared, the line keeps what it says.
        if let (Some(before), Some(file)) = (before, &mut s.file) {
            file.counts = before.counts;
        }
    });
    compare(buf)?;
    if !same_head {
        redraw_status();
    }
    Ok(())
}

/// The file in `buf` now has `text` staged, as `entry`.
pub fn set_index(buf: Buffer, file: &File, entry: Entry, text: Text) -> Result<()> {
    let Some(index) = &file.base.index else { return Ok(()) };
    let index = Rc::new(Version { text, format: index.format.clone() });
    let staged = staged(file.base.committed.as_deref(), Some(&index))?;
    // What is being read may be from before.
    slot(buf, |s| s.load += 1);
    set(buf, Base { entry: Some(entry), index: Some(index), staged, ..(*file.base).clone() })
}

/// The text of `buf`, as it would be written.
fn read(buf: Buffer, index: Option<&Text>) -> Result<Text> {
    let mut bytes = buf.bytes(..)?;
    if bytes == b"\n" && index.is_none_or(|t| t.bytes() != b"\n") {
        // One empty line is how Neovim shows none.
        bytes.clear();
    }
    // Writing adds a missing newline: a change, but only once there are others.
    let fixed = || Ok::<_, Error>(buf.option("fixendofline")? && !buf.option::<bool>("binary")?);
    let eol = buf.option("endofline")? || buf.option("modified")? && fixed()?;
    if !eol {
        bytes.pop();
    }
    Ok(Text::new(bytes))
}

/// Compare `buf` with what is staged, and draw the signs.
fn compare(buf: Buffer) -> Result<()> {
    let Some(file) = get(buf).filter(|_| buf.is_loaded()) else { return Ok(()) };
    let config = config();
    let index = file.base.index.as_ref().map(|i| &i.text);
    let text = if buf.line_count()? > config.max_lines { Text::default() } else { read(buf, index)? };
    let hunks = match index {
        Some(index) if buf.line_count()? <= config.max_lines => diff::hunks(index.bytes(), text.bytes())?,
        _ => Vec::new(),
    };
    let counts = hunks::count(&hunks);
    let changed = counts != file.counts;
    let file = File { text: Rc::new(text), hunks: Rc::new(hunks), counts, ..file };
    draw::signs(buf, &file, &config)?;
    slot(buf, |s| s.file = Some(file));
    if changed {
        redraw_status();
    }
    Ok(())
}

/// Compare `buf` once its text has rested.
pub fn compare_soon(buf: Buffer) {
    if get(buf).is_none() {
        return;
    }
    let timer = Timer::once(config().update_ms, move || report(compare(buf)));
    // The one before is stopped.
    slot(buf, |s| s.timer = timer.ok());
}

pub fn forget(buf: Buffer) {
    let slot = SLOTS.with(|s| s.borrow_mut().remove(&buf));
    if slot.is_some_and(|s| s.file.is_some()) && buf.is_valid() {
        draw::clear(buf);
    }
}

fn redraw_status() {
    let _ = vimscript::command("redrawstatus!");
}

/// Neovim's `iconv`, for what [`text`] can't read by itself.
pub fn iconv(text: &[u8], from: &str, to: &str) -> Option<Vec<u8>> {
    let l = lua::lua();
    let out: Option<mlua::String> = lua::vim_fn("iconv").ok()?.call((l.create_string(text).ok()?, from, to)).ok()?;
    let out = out?.as_bytes().to_vec();
    // It puts a `?` where it can't.
    let marks = |t: &[u8]| t.iter().filter(|b| **b == b'?').count();
    (marks(&out) == marks(text)).then_some(out)
}
