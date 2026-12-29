//! Both ends of a tag renamed as one: when insert mode starts in a tag's
//! name, its other end is looked up; when it ends, that one gets the name
//! too.

use std::cell::RefCell;

use wl_nvim::extmark::{Extmark, Namespace};
use wl_nvim::{Buffer, Window, vimscript};
use wp_ui::Result;

use crate::ops::Loaded;
use crate::setup::config;
use crate::tags;
use crate::text::Edit;

/// The two ends, marked where their `<` is.
struct Ends {
    buf: Buffer,
    changing: u32,
    other: u32,
    /// The other's name.
    name: String,
}

thread_local! {
    static ENDS: RefCell<Option<Ends>> = const { RefCell::new(None) };
}

fn namespace() -> Namespace {
    Namespace::create("abstract_surround_tags")
}

/// Insert mode starts.
pub fn remember() -> Result<()> {
    let buf = Buffer::current();
    ENDS.set(None);
    if !config().rename_tags.contains(&buf.option::<String>("filetype")?) || !buf.option::<bool>("modifiable")? {
        return Ok(());
    }
    // From the line alone, first: most of the time it is no tag.
    let (row, col) = Window::current().cursor()?;
    let line = buf.line(row - 1)?.unwrap_or_default();
    if !line.is_char_boundary(col) || tags::start_of_name(&line, col).is_none() {
        return Ok(());
    }
    let w = Loaded::new()?;
    let s = &w.text.s;
    let Some(start) = tags::start_of_name(s, w.text.cursor) else { return Ok(()) };
    let Some(other) = other_end(s, start) else { return Ok(()) };
    let ns = namespace();
    buf.clear_namespace(ns, ..)?;
    let mark = |at: usize| {
        let (row, col) = w.position(at);
        buf.set_extmark(ns, row, col, &Extmark::default())
    };
    let (changing, name) = (mark(start)?, s[other.name].to_string());
    ENDS.set(Some(Ends { buf, changing, other: mark(other.whole.start)?, name }));
    Ok(())
}

fn other_end(s: &str, start: usize) -> Option<tags::Tag> {
    let tags = tags::scan(s, Some(start));
    let i = tags.iter().position(|t| t.whole.start == start)?;
    Some(tags[tags::partner(s, &tags, i)?].clone())
}

/// Insert mode ends.
pub fn follow() -> Result<()> {
    let Some(ends) = ENDS.take() else { return Ok(()) };
    if !ends.buf.is_valid() {
        return Ok(());
    }
    let marks = ends.buf.extmarks(namespace(), None, None)?;
    ends.buf.clear_namespace(namespace(), ..)?;
    if ends.buf != Buffer::current() {
        return Ok(());
    }
    let w = Loaded::new()?;
    let s = &w.text.s;
    let at = |id: u32| marks.iter().find(|m| m.id == id).map(|m| w.offset(m.row, m.col));
    let (Some(changing), Some(other)) = (at(ends.changing), at(ends.other)) else { return Ok(()) };
    // Still the same two tags: what was typed may have been anything.
    let Some((name, _)) = tags::name_at(s, changing) else { return Ok(()) };
    let Some(end) = other_end(s, changing).filter(|t| t.whole.start == other) else { return Ok(()) };
    let name = &s[name];
    if s[end.name.clone()] != ends.name || *name == ends.name || !name.starts_with(char::is_alphabetic) {
        return Ok(());
    }
    // One `u` for both. It can't be joined to nothing, or to an undo.
    let _ = vimscript::command("silent! undojoin");
    w.apply(&[Edit::new(end.name, name)])
}
