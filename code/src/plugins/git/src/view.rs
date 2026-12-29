//! Other versions of a file, and commits, in windows.

use std::path::Path;

use wl_nvim::{Autocmd, Buffer, KeymapOpts, Mode, TabPage, Window, vimscript};
use wl_utils::git;
use wp_ui::{Error, Result};

use crate::files::{self, iconv};
use crate::setup::report;
use crate::text::{self, Text};

/// A buffer of `text` that goes when it is no longer shown; `q` closes its
/// window.
pub fn scratch(name: &str, text: &Text, filetype: &str, close: fn() -> Result<()>) -> Result<Buffer> {
    let buf = Buffer::scratch()?;
    buf.set_line_bytes(.., text.lines(0..text.len()))?;
    buf.set_option("bufhidden", "wipe")?;
    buf.set_option("modifiable", false)?;
    // Two can't share a name: the first keeps it.
    let _ = buf.set_name(name);
    if !filetype.is_empty() {
        buf.set_option("filetype", filetype)?;
    }
    let opts = KeymapOpts { silent: true, nowait: true, desc: Some("Close".into()), ..Default::default() };
    buf.set_keymap_fn(Mode::Normal, "q", &opts, move || report(close()))?;
    Ok(buf)
}

/// Compare the file with how it is staged, or how it was at `rev`, side by
/// side.
pub fn diff(rev: &str) -> Result<()> {
    let (buf, file) = files::current()?;
    let work = Window::current();
    let base = &file.base;
    let (text, what) = if rev.is_empty() {
        let index = base.index.as_ref().ok_or_else(|| Error::invalid("git doesn't have this file as text"))?;
        (index.text.clone(), "staged")
    } else {
        let blob = base.place.read(rev).map_err(Error::invalid)?;
        let dos = buf.option::<String>("fileformat")? == "dos";
        (text::decode(&blob, dos, &buf.option::<String>("fileencoding")?, &iconv).0, rev)
    };
    let name = format!("abstract-git://{} @ {what}", base.place.file.display());
    let filetype: String = buf.option("filetype")?;
    let old = scratch(&name, &text, &filetype, || Ok(Window::current().close(true)?))?;
    vimscript::command("leftabove vsplit")?;
    let side = Window::current();
    side.set_buffer(old)?;
    // As many rows above the text as the file has.
    if !work.option::<String>("winbar")?.is_empty() {
        side.set_local_option("winbar", format!(" {}", what.replace('%', "%%")))?;
    }
    for win in [side, work] {
        win.call(|| vimscript::command("diffthis"))?;
    }
    // One side alone is no diff.
    Autocmd::new(["BufWipeout"]).buffer(old).once().create(move |_| {
        let _ = wl_nvim::lua::schedule(move || {
            if work.is_valid() {
                let _ = work.call(|| vimscript::command("diffoff"));
            }
        });
    })?;
    Ok(work.focus()?)
}

/// Show a commit, in a tab of its own: its message and what it changed.
pub fn show(rev: &str) -> Result<()> {
    let root = match files::get(Buffer::current()) {
        Some(file) => file.base.place.root.clone(),
        None => std::env::current_dir()
            .ok()
            .and_then(|dir| git::root(&dir))
            .ok_or_else(|| Error::invalid("not in a git repository"))?,
    };
    show_in(&root, if rev.is_empty() { "HEAD" } else { rev })
}

pub fn show_in(root: &Path, rev: &str) -> Result<()> {
    // `--end-of-options`: a revision is no option.
    let args = ["show", "--no-color", "--no-ext-diff", "--stat", "--patch", "--end-of-options", rev];
    let out = git::run(root, args).map_err(Error::invalid)?;
    let name = format!("abstract-git://{rev}");
    let close = || {
        // The last tab can't close.
        if TabPage::count() > 1 {
            return Ok(vimscript::command("tabclose")?);
        }
        Ok(vimscript::command("enew")?)
    };
    let buf = scratch(&name, &Text::new(out), "git", close)?;
    vimscript::command("tabnew")?;
    let empty = Buffer::current();
    Window::current().set_buffer(buf)?;
    Ok(empty.delete(true)?)
}
