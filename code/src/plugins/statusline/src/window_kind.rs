//! [`WindowKind`]: a kind of window, told by what its buffer is.

use mlua::Table;
use wl_nvim::{Buffer, Buftype};

/// A kind of window, told by its buffer: by filetype (a picker's prompt) or
/// by buftype (a terminal, which has no filetype of its own).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Filetype(String),
    Buftype(Buftype),
}

impl WindowKind {
    /// Whether a window showing `buf` is of this kind.
    pub fn matches(&self, buf: Buffer) -> bool {
        match self {
            WindowKind::Filetype(ft) => buf.filetype().is_ok_and(|f| f == *ft),
            WindowKind::Buftype(bt) => buf.buftype().is_ok_and(|b| b == *bt),
        }
    }

    /// From Lua: `{ filetype = "seek" }` or `{ buftype = "terminal" }`.
    pub fn from_lua(t: &Table) -> Option<Self> {
        if let Ok(ft) = t.get::<String>("filetype") {
            return Some(WindowKind::Filetype(ft));
        }
        t.get::<String>("buftype").ok()?.parse().ok().map(WindowKind::Buftype)
    }
}
