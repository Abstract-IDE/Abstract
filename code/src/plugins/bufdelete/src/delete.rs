//! Deleting buffers while the window layout stays as it is.
//!
//! Every window showing the buffer is given another one first: its
//! alternate buffer when that is listed, otherwise the listed buffer used
//! most recently, otherwise a new empty one. Then the buffer is deleted
//! (`:bdelete!`) or wiped (`:bwipeout!`).

use wl_nvim::{Buffer, Dict, Window, vimscript};

/// What [`delete`] deletes, and how.
#[derive(Clone, Copy, Debug, Default)]
pub struct Opts {
    /// The buffer; `None` is the current one.
    pub buf: Option<Buffer>,
    /// Delete it even when it has unsaved changes, without asking.
    pub force: bool,
    /// Wipe it (`:bwipeout`) instead of deleting it (`:bdelete`).
    pub wipe: bool,
}

/// Delete a buffer, keeping its windows open. A buffer with unsaved changes
/// asks first, unless `force`: save, discard, or cancel.
pub fn delete(opts: Opts) -> wl_nvim::Result<()> {
    let buf = opts.buf.unwrap_or_else(Buffer::current);
    if !buf.is_valid() {
        return Ok(());
    }
    if !opts.force && buf.option::<bool>("modified").unwrap_or(false) && !save_or_discard(buf)? {
        return Ok(());
    }

    let fallback = match most_recent_listed(buf)? {
        Some(b) => b,
        None => Buffer::create(true, false)?,
    };
    let windows: Vec<i64> = vimscript::call("win_findbuf", (buf.id(),))?;
    for win in windows.into_iter().map(Window::from_id) {
        let next = alternate_of(win, buf)?.unwrap_or(fallback);
        win.set_buffer(next)?;
    }

    if buf.is_valid() {
        let cmd = if opts.wipe { "bwipeout!" } else { "bdelete!" };
        // A buffer an autocommand already removed is not an error.
        let _ = vimscript::command(&format!("{cmd} {}", buf.id()));
    }
    Ok(())
}

/// Delete every listed buffer but the current one.
pub fn other(opts: Opts) -> wl_nvim::Result<()> {
    let current = Buffer::current();
    delete_each(opts, |b| b != current)
}

/// Delete every listed buffer.
pub fn all(opts: Opts) -> wl_nvim::Result<()> {
    delete_each(opts, |_| true)
}

fn delete_each(opts: Opts, keep: impl Fn(Buffer) -> bool) -> wl_nvim::Result<()> {
    let bufs: Vec<Buffer> = Buffer::list().into_iter().filter(|&b| keep(b)).collect();
    for buf in bufs {
        // Each deletion can remove others (autocommands): check again.
        if buf.is_valid() && listed(buf) {
            delete(Opts { buf: Some(buf), ..opts })?;
        }
    }
    Ok(())
}

fn listed(buf: Buffer) -> bool {
    buf.option::<bool>("buflisted").unwrap_or(false)
}

/// Ask whether to save `buf` first: `true` to go on (saved, or changes
/// discarded), `false` to keep it. `<Esc>` and `<C-c>` cancel.
fn save_or_discard(buf: Buffer) -> wl_nvim::Result<bool> {
    let name: String = vimscript::call("bufname", (buf.id(),)).unwrap_or_default();
    let shown = if name.is_empty() { "[No Name]".to_string() } else { name };
    let question = format!("Save changes to \"{shown}\"?");
    // An interrupt while asking (`<C-c>`) is an error: a cancel.
    let choice: i64 = vimscript::call("confirm", (question, "&Yes\n&No\n&Cancel")).unwrap_or(0);
    match choice {
        1 => {
            buf.call(|| vimscript::command("write"))?;
            Ok(true)
        },
        2 => Ok(true),
        _ => Ok(false),
    }
}

/// The listed buffer, other than `buf`, used most recently.
fn most_recent_listed(buf: Buffer) -> wl_nvim::Result<Option<Buffer>> {
    let mut filter = Dict::new();
    filter.insert("buflisted", 1);
    let info: Vec<Dict> = vimscript::call("getbufinfo", (filter,))?;
    Ok(info
        .iter()
        .filter_map(|b| Some((b.get_as::<i64>("bufnr")?, b.get_as::<i64>("lastused").unwrap_or(0))))
        .filter(|&(nr, _)| nr != buf.id())
        .max_by_key(|&(_, used)| used)
        .map(|(nr, _)| Buffer::from_id(nr)))
}

/// `win`'s alternate buffer (`#`), when it is listed and not `buf`.
fn alternate_of(win: Window, buf: Buffer) -> wl_nvim::Result<Option<Buffer>> {
    // `bufnr('#')` is per window: ask in it.
    let nr = std::rc::Rc::new(std::cell::Cell::new(-1i64));
    let out = nr.clone();
    win.call(move || {
        out.set(vimscript::call("bufnr", ("#",))?);
        Ok(())
    })?;
    let alt = nr.get();
    if alt < 0 || alt == buf.id() {
        return Ok(None);
    }
    let alt = Buffer::from_id(alt);
    Ok((alt.is_valid() && listed(alt)).then_some(alt))
}
