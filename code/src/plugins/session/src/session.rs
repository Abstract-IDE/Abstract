//! Saving, loading and deleting sessions.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use wl_nvim::lua::{Level, notify_titled};
use wl_nvim::{Buffer, Buftype, option, vimscript};
use wl_utils::paths;
use wp_seek::{Picker, PickerOptions};
use wp_ui::geometry::{Dim, Size};
use wp_ui::text::display_width;
use wp_ui::widget::MenuItem;
use wp_ui::{Error, Result};

use crate::files::{self, Saved};
use crate::setup::{config, report};

/// The widest a directory is shown.
const WIDEST: usize = 80;

thread_local! {
    /// The session saved or loaded last: the one Neovim is in.
    static CURRENT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

fn say(msg: &str) -> Result<()> {
    Ok(notify_titled(msg, Level::Info, "Session")?)
}

fn io(what: &str, path: &Path, e: std::io::Error) -> Error {
    Error::invalid(format!("couldn't {what} {}: {e}", path.display()))
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

fn sessions_dir() -> Result<PathBuf> {
    match config().dir {
        Some(dir) => Ok(vimscript::call::<String>("expand", (dir.to_string_lossy().into_owned(),))?.into()),
        None => {
            let data: String = vimscript::call("stdpath", ("data",))?;
            Ok(Path::new(&data).join(".cache/sessions"))
        },
    }
}

/// The session of the current directory, saved or not.
fn here() -> Result<PathBuf> {
    let cwd: String = vimscript::call("getcwd", ())?;
    Ok(sessions_dir()?.join(files::file_name(&cwd)))
}

fn saved() -> Result<Vec<Saved>> {
    let dir = sessions_dir()?;
    files::list(&dir, &home()).map_err(|e| io("read", &dir, e))
}

fn escaped(path: &Path) -> Result<String> {
    Ok(vimscript::call("fnameescape", (path.to_string_lossy().into_owned(),))?)
}

// ============================================================================
// Saving
// ============================================================================

fn ignored(buf: Buffer) -> bool {
    buf.option::<String>("filetype").is_ok_and(|ft| config().ignore_filetypes.contains(&ft))
}

/// Whether `buf` is a file to come back to.
fn worth_saving(buf: Buffer) -> bool {
    buf.option::<bool>("buflisted").unwrap_or(false)
        && buf.buftype().is_ok_and(|t| t == Buftype::Normal)
        && buf.name().is_ok_and(|n| !n.is_empty())
        && !ignored(buf)
}

/// Save the session of the current directory.
pub fn save() -> Result<()> {
    write()?;
    say("Saved")
}

fn write() -> Result<()> {
    let file = here()?;
    let dir = sessions_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| io("create", &dir, e))?;
    // The user's own, for a `:mksession` of theirs.
    let options: String = option::get("sessionoptions")?;
    option::set("sessionoptions", config().options.join(","))?;
    let made = vimscript::command(&format!("mksession! {}", escaped(&file)?));
    option::set("sessionoptions", options)?;
    made?;
    CURRENT.set(Some(file));
    Ok(())
}

/// Save when there is something to: on the way out, and before another is
/// loaded.
pub fn autosave() -> Result<()> {
    if !config().autosave || !Buffer::list().into_iter().any(worth_saving) {
        return Ok(());
    }
    // Written by `git commit`, say: not to come back to. They are about to
    // be gone anyway.
    for buf in Buffer::list().into_iter().filter(|&b| ignored(b)) {
        buf.delete(true)?;
    }
    write()
}

// ============================================================================
// Loading
// ============================================================================

/// Load the session in `file`, in place of what is open.
fn load(file: &Path) -> Result<()> {
    let modified =
        |b: &Buffer| b.option::<bool>("modified").unwrap_or(false) && b.buftype().is_ok_and(|t| t == Buftype::Normal);
    let unsaved = Buffer::list().iter().filter(|b| modified(b)).count();
    if unsaved > 0 {
        let files = if unsaved == 1 { "a file".into() } else { format!("{unsaved} files") };
        let question = format!("Save the changes in {files} first?");
        match vimscript::call::<i64>("confirm", (question, "&Yes\n&No\n&Cancel")).unwrap_or(0) {
            // Where one can't be saved, nothing is lost: it stops here.
            1 => vimscript::command("silent wall")?,
            2 => {},
            _ => return Ok(()),
        }
    }
    // Loading the one this Neovim is in is to go back to it. The current
    // directory's (after a `:cd` there) is where it would be saved: what is
    // open now would replace what is about to be loaded.
    if CURRENT.with(|c| c.borrow().as_deref() != Some(file)) && here()? != file {
        autosave()?;
    }
    close_files()?;

    // Before: what it saves on the way out is this one's.
    CURRENT.set(Some(file.to_path_buf()));
    // A file open in another Neovim: no question for each.
    let shortmess: String = option::get("shortmess")?;
    option::set("shortmess", format!("{shortmess}A"))?;
    let loaded = vimscript::command(&format!("silent source {}", escaped(file)?));
    option::set("shortmess", shortmess)?;
    Ok(loaded?)
}

/// Close the files (and help) open now. Terminals go on; the session closes
/// their windows.
fn close_files() -> Result<()> {
    let current = Buffer::current();
    let mut files: Vec<Buffer> = Buffer::list()
        .into_iter()
        .filter(|b| b.buftype().is_ok_and(|t| matches!(t, Buftype::Normal | Buftype::Help)))
        .collect();
    // The current one last: none of the others gets entered on the way.
    files.sort_by_key(|&b| b == current);
    for buf in files.into_iter().filter(|b| b.is_valid()) {
        buf.delete(true)?;
    }
    Ok(())
}

/// Load the session of the current directory.
pub fn load_here() -> Result<()> {
    let file = here()?;
    if file.is_file() { load(&file) } else { say("None saved for this directory") }
}

/// Load the one saved last.
pub fn load_last() -> Result<()> {
    match saved()?.first() {
        Some(last) => load(&last.file),
        None => say("None saved yet"),
    }
}

/// Choose a session to load.
pub fn pick() -> Result<()> {
    let current = CURRENT.with(|c| c.borrow().clone());
    let others = saved()?.into_iter().filter(|s| Some(&s.file) != current.as_ref()).collect();
    choose(" Sessions ", others, |s| load(&s.file))
}

// ============================================================================
// Deleting
// ============================================================================

fn forget(file: &Path) -> Result<()> {
    std::fs::remove_file(file).map_err(|e| io("delete", file, e))?;
    CURRENT.with(|c| {
        c.borrow_mut().take_if(|c| c == file);
    });
    Ok(())
}

/// Choose sessions to delete, one after the other.
pub fn delete() -> Result<()> {
    choose(" Delete a session ", saved()?, |s| {
        forget(&s.file)?;
        if saved()?.is_empty() { Ok(()) } else { delete() }
    })
}

/// Delete the session of the current directory.
pub fn delete_here() -> Result<()> {
    let file = here()?;
    if !file.is_file() {
        return say("None saved for this directory");
    }
    forget(&file)?;
    say("Deleted")
}

// ============================================================================
// Choosing
// ============================================================================

fn choose(title: &str, sessions: Vec<Saved>, then: fn(Saved) -> Result<()>) -> Result<()> {
    if sessions.is_empty() {
        return say("No other session is saved");
    }
    let home = home();
    let items = sessions.into_iter().map(|s| MenuItem::new(paths::display(&s.dir, &home, WIDEST), s)).collect();
    open(title, items, then)
}

type Run = fn() -> Result<()>;

/// Choose what to do with sessions.
pub fn actions() -> Result<()> {
    let all: [(&str, Run); 6] = [
        ("Load a session", pick),
        ("Load this directory's session", load_here),
        ("Load the last session", load_last),
        ("Save this directory's session", save),
        ("Delete sessions", delete),
        ("Delete this directory's session", delete_here),
    ];
    open(" Session ", all.into_iter().map(|(label, run)| MenuItem::new(label, run)).collect(), |run| run())
}

fn open<T: Clone + 'static>(title: &str, items: Vec<MenuItem<T>>, then: fn(T) -> Result<()>) -> Result<()> {
    let widest = items.iter().map(|i| u32::from(display_width(&i.label))).max().unwrap_or(0);
    let rows = (items.len() as u32).clamp(1, 15);
    let options = PickerOptions {
        title: Some(title.into()),
        // The gutter; the prompt and the rule under it.
        size: Size { width: Dim::Cells((widest + 2).clamp(30, WIDEST as u32 + 2)), height: Dim::Cells(rows + 2) },
        ..Default::default()
    };
    Picker::new(items, options).open(move |chosen| {
        if let Some(chosen) = chosen {
            report(then(chosen));
        }
    })
}
