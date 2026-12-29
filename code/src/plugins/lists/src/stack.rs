//! Neovim's own lists: the quickfix list, and each window's location list.

use mlua::{Table, Value};
use wl_nvim::lua::{self, vim_fn};
use wl_nvim::{Buffer, Window};
use wp_ui::Result;

use crate::place::Place;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stack {
    Quickfix,
    /// The location list of this window (or shown in it).
    Location(Window),
}

/// An entry of one.
pub struct Entry {
    /// `None` when it is only a text.
    pub place: Option<Place>,
    pub text: String,
    /// As a diagnostic's.
    pub severity: Option<u8>,
}

/// What there is to know of the list in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    pub id: i64,
    pub title: String,
    pub size: usize,
    /// Its number, and how many there are.
    pub nr: usize,
    pub of: usize,
    /// Changes when its entries do.
    pub tick: i64,
}

impl Stack {
    /// The one shown in a window.
    pub fn of(win: Window) -> Result<Option<Self>> {
        let kind: String = wl_nvim::vimscript::call("win_gettype", (win.id(),))?;
        Ok(match kind.as_str() {
            "quickfix" => Some(Self::Quickfix),
            "loclist" => Some(Self::Location(win)),
            _ => None,
        })
    }

    fn get(self, what: Table) -> Result<Table> {
        Ok(match self {
            Self::Quickfix => vim_fn("fn.getqflist")?.call(what)?,
            Self::Location(win) => vim_fn("fn.getloclist")?.call((win.id(), what))?,
        })
    }

    fn set(self, action: &str, what: Table) -> Result<()> {
        let none = lua::lua().create_table()?;
        match self {
            Self::Quickfix => vim_fn("fn.setqflist")?.call::<Value>((none, action, what))?,
            Self::Location(win) => vim_fn("fn.setloclist")?.call::<Value>((win.id(), none, action, what))?,
        };
        Ok(())
    }

    pub fn about(self) -> Result<About> {
        let what = lua::lua().create_table()?;
        for key in ["id", "title", "size", "nr", "changedtick"] {
            what.set(key, 0)?;
        }
        let of = lua::lua().create_table()?;
        of.set("nr", "$")?;
        let t = self.get(what)?;
        Ok(About {
            id: t.get("id")?,
            title: t.get("title")?,
            size: t.get("size")?,
            nr: t.get("nr")?,
            of: self.get(of)?.get("nr")?,
            tick: t.get("changedtick")?,
        })
    }

    /// The window a location list belongs to.
    pub fn file_window(self) -> Option<Window> {
        let Self::Location(win) = self else { return None };
        let what = lua::lua().create_table().ok()?;
        what.set("filewinid", 0).ok()?;
        // Its own window, asked in that one, is 0.
        let id: i64 = self.get(what).ok()?.get("filewinid").ok()?;
        let of = if id == 0 { win } else { Window::from_id(id) };
        Some(of).filter(|w| w.is_valid())
    }

    fn items(self) -> Result<Vec<Table>> {
        let what = lua::lua().create_table()?;
        what.set("items", 0)?;
        let items: Table = self.get(what)?.get("items")?;
        Ok(items.sequence_values::<Table>().collect::<mlua::Result<_>>()?)
    }

    pub fn entries(self) -> Result<Vec<Entry>> {
        self.items()?.iter().map(entry).collect()
    }

    /// Entry `nr` (from 1).
    pub fn entry(self, nr: usize) -> Result<Option<Entry>> {
        let what = lua::lua().create_table()?;
        what.set("idx", nr)?;
        what.set("items", 0)?;
        let items: Table = self.get(what)?.get("items")?;
        items.get::<Option<Table>>(1)?.as_ref().map(entry).transpose()
    }

    /// Make entry `nr` the one `:cnext` goes on from.
    pub fn select(self, nr: usize) -> Result<()> {
        let what = lua::lua().create_table()?;
        what.set("idx", nr)?;
        self.set("a", what)
    }

    /// A new list of the entries that `keep` wants, by their number.
    pub fn narrow(self, keep: impl Fn(usize) -> bool) -> Result<()> {
        let items = self.items()?.into_iter().enumerate().filter(|(i, _)| keep(i + 1)).map(|(_, item)| item);
        let l = lua::lua();
        let what = l.create_table()?;
        what.set("items", l.create_sequence_from(items)?)?;
        what.set("title", self.about()?.title)?;
        self.set(" ", what)
    }
}

fn entry(t: &Table) -> Result<Entry> {
    let number = |key: &str| t.get::<Option<i64>>(key).ok().flatten().unwrap_or(0).max(0) as usize;
    let text = t.get::<Option<mlua::String>>("text")?.map(|s| s.to_string_lossy()).unwrap_or_default();
    let severity = match t.get::<Option<String>>("type")?.unwrap_or_default().as_str() {
        "E" | "e" => Some(1),
        "W" | "w" => Some(2),
        "I" | "i" => Some(3),
        "N" | "n" | "H" | "h" => Some(4),
        _ => None,
    };
    let buf = Some(Buffer::from_id(number("bufnr") as i64)).filter(|b| b.id() > 0 && b.is_valid());
    let place = buf.map(|buf| {
        let row = number("lnum").max(1);
        let end = Some((number("end_lnum"), number("end_col").saturating_sub(1)));
        Place {
            file: buf.name().unwrap_or_default(),
            buf: Some(buf),
            row,
            col: number("col").saturating_sub(1),
            end: end.filter(|e| e.0 >= row),
            encoding: None,
        }
    });
    Ok(Entry { place, text, severity })
}
