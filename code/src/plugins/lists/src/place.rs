//! Somewhere in a file, and going there.

use wl_nvim::lua::vim_fn;
use wl_nvim::{Buffer, Buftype, TabPage, Window, vimscript};
use wp_ui::Result;

use crate::view;

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// Its full path; empty for a buffer without a name.
    pub file: String,
    pub buf: Option<Buffer>,
    /// From 1.
    pub row: usize,
    /// From 0; in bytes, unless there is an `encoding`.
    pub col: usize,
    /// Where it ends: that column isn't part of it.
    pub end: Option<(usize, usize)>,
    /// What the columns count, when not bytes (`utf-16`).
    pub encoding: Option<String>,
}

/// Which window a place opens in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Here,
    /// One that has the file already, if there is one.
    Reuse,
    Split,
    Vsplit,
    Tab,
    /// One that has the file already, in any tab, or a new tab.
    ReuseTab,
}

/// The byte of `col` in `line`, no further than its end.
pub fn byte(line: &str, col: usize, encoding: Option<&str>) -> usize {
    let col = match encoding {
        None | Some("utf-8") => col,
        Some(encoding) => {
            let index = vim_fn("str_byteindex").and_then(|f| Ok(f.call((line, encoding, col, false))?));
            index.unwrap_or(col)
        },
    };
    col.min(line.len())
}

impl Place {
    /// Its buffer, if there is one.
    pub fn known(&self) -> Option<Buffer> {
        if let Some(buf) = self.buf {
            return Some(buf).filter(|b| b.is_valid());
        }
        // Not `bufnr()`, which takes a pattern.
        Buffer::list().into_iter().find(|b| b.name().is_ok_and(|n| n == self.file))
    }

    /// Go there, from the window `main`.
    pub fn open(&self, main: Window, how: How) -> Result<()> {
        let buf = match self.known() {
            Some(buf) => buf,
            None => Buffer::from_id(vimscript::call("bufadd", (self.file.as_str(),))?),
        };
        let shows = |w: &Window| !w.is_float() && w.buffer().is_ok_and(|b| b == buf);
        let has = match how {
            How::Reuse => main.tabpage()?.windows()?.into_iter().find(shows),
            How::ReuseTab => Window::list().into_iter().find(shows),
            _ => None,
        };
        has.unwrap_or(main).focus()?;
        match how {
            How::Split => vimscript::command("split")?,
            How::Vsplit => vimscript::command("vsplit")?,
            How::Tab => vimscript::command("tab split")?,
            How::ReuseTab if has.is_none() => vimscript::command("tab split")?,
            _ => {},
        }
        // `<C-o>` comes back.
        vimscript::command("normal! m'")?;
        let win = Window::current();
        if win.buffer()? != buf {
            buf.set_option("buflisted", true)?;
            vimscript::command(&format!("buffer {}", buf.id()))?;
        }
        // The text may have changed since.
        let row = self.row.clamp(1, buf.line_count()?.max(1));
        let line = buf.line(row - 1)?.unwrap_or_default();
        win.set_cursor(row, byte(&line, self.col, self.encoding.as_deref()))?;
        Ok(vimscript::command("normal! zv")?)
    }
}

/// Whether files open in it: not a list, a sidebar or a float.
fn is_main(win: Window) -> bool {
    let side = || -> Result<bool> {
        Ok(match win.buffer()?.buftype()? {
            Buftype::Quickfix => true,
            Buftype::Nofile | Buftype::Nowrite | Buftype::Prompt => {
                win.option::<bool>("winfixwidth")? || win.option::<bool>("winfixheight")?
            },
            _ => false,
        })
    };
    win.is_valid() && !win.is_float() && !view::is_list(win) && !side().unwrap_or(true)
}

thread_local! {
    static LAST: std::cell::Cell<Option<Window>> = const { std::cell::Cell::new(None) };
}

/// The cursor came to a window. Whether files open in it.
pub fn entered(win: Window) -> bool {
    let main = is_main(win);
    if main {
        LAST.set(Some(win));
    }
    main
}

/// The window of this tab that places open in: the last one that was used.
pub fn main() -> Option<Window> {
    let here = |w: &Window| w.tabpage().is_ok_and(|t| t == TabPage::current());
    let current = Window::current();
    if is_main(current) {
        return Some(current);
    }
    LAST.get().filter(|w| is_main(*w) && here(w)).or_else(|| {
        let wins = TabPage::current().windows().unwrap_or_default();
        wins.into_iter().find(|w| is_main(*w))
    })
}

/// [`main`], made when there is none.
pub fn main_or_new() -> Result<Window> {
    if let Some(win) = main() {
        return Ok(win);
    }
    vimscript::command("topleft new")?;
    Ok(Window::current())
}
