//! Tagging files and going to them.

use std::cell::{Cell, RefCell};
use std::path::Path;

use wl_nvim::lua::{Level, notify_titled};
use wl_nvim::{Buffer, Buftype, Window, vimscript};
use wp_ui::{Error, Result};

use crate::scope::{Place, Scope};
use crate::setup::config;
use crate::store;
use crate::tags::{self, Tag};

/// The tags of the current directory, as last read.
struct Known {
    cwd: String,
    place: Place,
    tags: Vec<Tag>,
}

thread_local! {
    static KNOWN: RefCell<Option<Known>> = const { RefCell::new(None) };
    /// The scope chosen in the list, over the configured one.
    static SCOPE: Cell<Option<Scope>> = const { Cell::new(None) };
}

pub fn scope() -> Scope {
    SCOPE.get().unwrap_or_else(|| config().scope)
}

pub fn set_scope(scope: Scope) {
    SCOPE.set(Some(scope));
    forget();
    redraw();
}

/// Read the tags again the next time: another Neovim, or `git checkout`, may
/// have changed them.
pub fn forget() {
    KNOWN.take();
}

fn redraw() {
    // The status line's; what it shows is right again soon anyway.
    let _ = vimscript::command("redrawstatus!");
}

pub fn say(msg: &str) -> Result<()> {
    Ok(notify_titled(msg, Level::Info, "Grapple")?)
}

pub fn failed(e: wl_db::Error) -> Error {
    Error::invalid(e.to_string())
}

/// `f` on the tags of the current directory, and whose they are.
fn with_tags<T>(f: impl FnOnce(&Place, &[Tag]) -> T) -> Result<T> {
    let cwd: String = vimscript::call("getcwd", ())?;
    let known = match KNOWN.take().filter(|k| k.cwd == cwd) {
        Some(known) => known,
        None => {
            let place = scope().at(Path::new(&cwd));
            let tags = store::load(&place).map_err(failed)?;
            Known { cwd, place, tags }
        },
    };
    let out = f(&known.place, &known.tags);
    KNOWN.set(Some(known));
    Ok(out)
}

/// Whose tags are in use.
pub fn here() -> Result<Place> {
    with_tags(|place, _| place.clone())
}

/// Change the tags of `place`.
pub fn update<T>(place: &Place, f: impl FnOnce(&mut Vec<Tag>) -> T) -> Result<T> {
    let (out, tags) = store::update(place, f).map_err(failed)?;
    KNOWN.with(|k| {
        if let Some(known) = k.borrow_mut().as_mut().filter(|k| k.place == *place) {
            known.tags = tags;
        }
    });
    redraw();
    Ok(out)
}

/// The file in `buf`.
fn file_in(buf: Buffer) -> Option<String> {
    let file = buf.buftype().is_ok_and(|t| t == Buftype::Normal);
    buf.name().ok().filter(|n| file && !n.is_empty())
}

/// Tag the current file, or remove its tag.
pub fn toggle() -> Result<()> {
    let Some(path) = file_in(Buffer::current()) else { return say("Only files can be tagged") };
    let cursor = Window::current().cursor()?;
    update(&here()?, |tags| tags::toggle(tags, &path, cursor))?;
    Ok(())
}

/// Go to the nth tag (from 1).
pub fn select(n: usize) -> Result<()> {
    let tag = with_tags(|_, tags| tags.get(n.wrapping_sub(1)).cloned())?;
    match tag {
        Some(tag) => open(&tag, "edit"),
        None => say(&format!("No tag {n} here")),
    }
}

/// Go to the next tag, or the one before.
pub fn cycle(forward: bool) -> Result<()> {
    let path = file_in(Buffer::current()).unwrap_or_default();
    let next = with_tags(|_, tags| {
        tags::next(tags.len(), tags::position(tags, &path), forward).and_then(|i| tags.get(i).cloned())
    })?;
    match next {
        Some(tag) => open(&tag, "edit"),
        None => say("No tags here"),
    }
}

/// Open a tagged file with `how` (`edit`, `split`, `vsplit`, `tabedit`), the
/// cursor where it was.
pub fn open(tag: &Tag, how: &str) -> Result<()> {
    let buf = Buffer::list().into_iter().find(|b| b.name().is_ok_and(|n| n == tag.path));
    // Loaded, it knows better; the file it is in already isn't read again.
    let loaded = buf.is_some_and(Buffer::is_loaded);
    if buf == Some(Buffer::current()) && how == "edit" {
        return Ok(());
    }
    let path: String = vimscript::call("fnameescape", (tag.path.as_str(),))?;
    match buf.filter(|_| loaded && how == "edit") {
        Some(buf) => vimscript::command(&format!("buffer {}", buf.id()))?,
        None => vimscript::command(&format!("{how} {path}"))?,
    }
    if !loaded {
        let (win, buf) = (Window::current(), Buffer::current());
        // Shorter now, perhaps.
        let row = tag.cursor.0.clamp(1, buf.line_count()?);
        let len = buf.line(row - 1)?.unwrap_or_default().len();
        win.set_cursor(row, tag.cursor.1.min(len))?;
    }
    Ok(())
}

/// Leaving `buf`: remember where the cursor was, if it is tagged.
pub fn remember(buf: Buffer) -> Result<()> {
    let Some(path) = file_in(buf).filter(|_| buf == Buffer::current()) else { return Ok(()) };
    let cursor = Window::current().cursor()?;
    let moved =
        with_tags(|place, tags| tags.iter().any(|t| t.path == path && t.cursor != cursor).then(|| place.clone()))?;
    if let Some(place) = moved {
        update(&place, |tags| {
            if let Some(tag) = tags.iter_mut().find(|t| t.path == path) {
                tag.cursor = cursor;
            }
        })?;
    }
    Ok(())
}

/// The tags at a glance, seen from the file `path`: ` 1 [2] 3 `, with an
/// icon. Empty when there are none.
pub fn status(path: &str) -> String {
    // Asked on every redraw: not the place to complain.
    with_tags(|_, tags| tags::summary(tags, path)).unwrap_or_default()
}
