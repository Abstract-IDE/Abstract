//! The word's man page, read and highlighted by Neovim's `:Man`.

use std::cell::RefCell;
use std::rc::Rc;

use wl_nvim::Buffer;
use wl_nvim::lua;
use wp_ui::Result;

use crate::popup::Content;

/// Tcl's commands have a section of their own; elsewhere it is a command, or
/// the first page there is.
fn page(word: &str, filetype: &str) -> String {
    match filetype {
        "tcl" => format!("{word}(n)"),
        "c" => format!("{word}(3)"),
        _ => format!("{word}(1)"),
    }
}

pub fn is_name(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | ':'))
}

/// The page, `width` cells wide at most. `None` when there is none.
pub fn read(word: &str, filetype: &str, width: u32) -> Result<Option<Content>> {
    let buf = Buffer::scratch()?;
    let page = page(word, filetype);
    let error: Rc<RefCell<Option<String>>> = Rc::default();
    let slot = error.clone();
    buf.call(move || {
        // It asks `man` for the current window's width, or for this one when
        // it is less.
        let read = "local page, width = ...
            local before = vim.env.MANWIDTH
            vim.env.MANWIDTH = width
            local ok, err = pcall(require('man').read_page, page)
            vim.env.MANWIDTH = before
            return not ok and tostring(err) or err";
        *slot.borrow_mut() = lua::lua().load(read).call::<Option<String>>((page, width.to_string()))?;
        Ok(())
    })?;
    // It says so when there is no page; anything else that is wrong is the
    // same to who asks.
    if error.borrow().is_some() || buf.lines(..)?.iter().all(|l| l.trim().is_empty()) {
        buf.delete(true)?;
        return Ok(None);
    }
    Ok(Some(Content::Buffer(buf)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_have_no_spaces_or_quotes() {
        assert!(is_name("ls") && is_name("git-log") && is_name("g++") && is_name("File::Spec"));
        assert!(!is_name("") && !is_name("-l") && !is_name("a b") && !is_name("x(1)"));
    }
}
