//! The Neovim side: the filetype rule, and what a big file turns off.

use std::cell::Cell;

use mlua::{Function, Table};
use wl_nvim::lua::{self, Level};
use wl_nvim::{Augroup, Autocmd, Buffer, Window, vimscript};

use crate::config::Config;
use crate::detect::{FILETYPE, is_big};

/// Give big files the filetype `bigfile`, and set them up when they get it.
/// Called again, the new config replaces the old.
pub fn setup(config: Config) {
    if let Err(e) = try_setup(config) {
        let _ = lua::notify_titled(&e.to_string(), Level::Error, "Big File");
    }
}

fn try_setup(config: Config) -> wl_nvim::Result<()> {
    add_filetype_rule(config.clone())?;
    let group = Augroup::create("ABSTRACT_BIGFILE", true)?;
    Autocmd::new(["FileType"])
        .pattern(FILETYPE)
        .group(group)
        .desc("Abstract: set up a big file")
        .create(move |args| on_big(args.buf, config.notify))?;
    Ok(())
}

/// `vim.filetype.add({ pattern = { [".*"] = { rule } } })`: the rule runs on
/// every file and answers `bigfile` for big ones (nothing otherwise, so the
/// other rules decide).
fn add_filetype_rule(config: Config) -> wl_nvim::Result<()> {
    let l = lua::lua();
    let rule = l.create_function(move |_, (path, buf): (Option<String>, Option<i64>)| {
        Ok(match (path, buf) {
            (Some(path), Some(buf)) => detect(&path, Buffer::from_id(buf), &config),
            _ => None,
        })
    })?;
    let entry = l.create_sequence_from([rule])?;
    let pattern = l.create_table()?;
    pattern.set(".*", entry)?;
    let spec = l.create_table()?;
    spec.set("pattern", pattern)?;
    lua::vim()?.get::<Table>("filetype")?.get::<Function>("add")?.call::<()>(spec)?;
    Ok(())
}

thread_local! {
    /// Set while asking what a big file's own filetype is: the rule stays
    /// out of it then. (Not "the buffer is `bigfile` already": a reload
    /// (`:edit`, `:checktime`) must find it big again.)
    static ASKING_REAL: Cell<bool> = const { Cell::new(false) };
}

/// `bigfile` when `path`, read into `buf`, is big.
fn detect(path: &str, buf: Buffer, config: &Config) -> Option<&'static str> {
    if ASKING_REAL.with(Cell::get) {
        return None;
    }
    // Only the file the buffer holds (not a path matched for another reason).
    let name = buf.name().ok()?;
    let normalized: String = lua::vim()
        .and_then(|v| Ok(v.get::<Table>("fs")?.get::<Function>("normalize")?.call::<String>(name)?))
        .ok()?;
    if normalized != path {
        return None;
    }
    let size: i64 = vimscript::call("getfsize", (path,)).ok()?;
    if size <= 0 {
        return None;
    }
    let lines = buf.line_count().ok()? as u64;
    is_big(size as u64, lines, config).then_some(FILETYPE)
}

/// Turn off, for `buf`, what is slow on a big file.
fn on_big(buf: Buffer, notify: bool) {
    if notify {
        let name: String =
            vimscript::call("fnamemodify", (buf.name().unwrap_or_default(), ":p:~:.")).unwrap_or_default();
        let msg = format!("Big file detected `{name}`.\nSome Neovim features have been **disabled**.");
        let _ = lua::notify_titled(&msg, Level::Warn, "Big File");
    }
    let _ = buf.call(move || {
        // Matching parens gives up at once, in this buffer only
        // (`:NoMatchParen` would turn it off everywhere).
        buf.set_var("matchparen_timeout", 1)?;
        buf.set_var("matchparen_insert_timeout", 1)?;
        // No completion (blink reads it): its buffer source would scan it all.
        buf.set_var("completion", false)?;
        let win = Window::current();
        win.set_local_option("foldmethod", "manual")?;
        win.set_local_option("statuscolumn", "")?;
        win.set_local_option("conceallevel", 0)?;
        buf.set_var("minianimate_disable", true)?;
        Ok(())
    });
    // Plain syntax highlighting for the filetype it would have had, once
    // the `FileType` event is over.
    let _ = lua::schedule(move || {
        if !buf.is_valid() {
            return;
        }
        let real = real_filetype(buf).unwrap_or_default();
        let _ = buf.set_option("syntax", real);
    });
}

/// The filetype `buf` would have if it weren't big (`vim.filetype.match`:
/// the rule above answers nothing for a buffer already `bigfile`).
fn real_filetype(buf: Buffer) -> Option<String> {
    let l = lua::lua();
    let args = l.create_table().ok()?;
    args.set("buf", buf.id()).ok()?;
    let filetype = lua::vim().ok()?.get::<Table>("filetype").ok()?;
    let matcher = filetype.get::<Function>("match").ok()?;
    ASKING_REAL.with(|a| a.set(true));
    let ft = matcher.call::<Option<String>>(args);
    ASKING_REAL.with(|a| a.set(false));
    ft.ok().flatten()
}
