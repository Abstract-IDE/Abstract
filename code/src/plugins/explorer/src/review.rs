//! The review: a tab for going through what changed. The explorer on the
//! left shows the git source; beside it, the file as it was at HEAD and as
//! it is now, side by side in diff mode. Opening a file from the tree shows
//! its diff there; closing the explorer (`q`) closes the review, and the
//! explorer goes back to how it was before.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wl_nvim::{Buffer, TabPage, Window, vimscript};
use wp_ui::nvim::Timer;
use wp_ui::view::Level;
use wp_ui::{Error, Result, lua};

use crate::config::Source;
use crate::explorer::{self, message, report, with_state};
use crate::git::git;
use crate::hl;
use crate::model::Kind;
use crate::render;

/// The tab variable a tab line can show as the tab's name (Abstract's
/// tabby setup does).
pub const TAB_NAME_VAR: &str = "abstract_tab_name";
const TAB_NAME: &str = "Review";
/// What the HEAD side's buffers are named under.
const SCHEME: &str = "abstract-review://";
/// How long the review waits for git's answer to show the first file.
const FIRST_FILE_WAIT_MS: u64 = 5000;

struct Review {
    tab: TabPage,
    /// The file at HEAD (left) and as it is now (right).
    base: Window,
    work: Window,
    /// The explorer before the review: put back when it closes.
    was_open: bool,
    source: Source,
    /// Waiting for git's answer, to show the first changed file.
    waiting: Option<Timer>,
    /// The file shown (relative to its repository), and whether it is gone
    /// from the work tree: what the panes' titles say.
    shown: Option<(String, bool)>,
}

thread_local! {
    static REVIEW: RefCell<Option<Review>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Review) -> R) -> Option<R> {
    REVIEW.with(|r| r.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Whether the current tab is the review's.
pub fn is_here() -> bool {
    with(|r| r.tab == TabPage::current()).unwrap_or(false)
}

/// Open the review in a tab of its own (or go back to it), showing the first
/// changed file.
pub fn open() -> Result<()> {
    if let Some(tab) = with(|r| r.tab).filter(|t| t.is_valid()) {
        vimscript::command(&format!("tabnext {}", tab.number()?))?;
        return Ok(());
    }
    let cwd = std::env::current_dir().map_err(|e| Error::invalid(e.to_string()))?;
    let status = git(&cwd, &["status", "--porcelain"]).ok_or_else(|| Error::invalid("not in a git repository"))?;
    if status.iter().all(u8::is_ascii_whitespace) {
        message("Nothing changed", Level::Info);
        return Ok(());
    }

    let was_open = explorer::is_visible();
    let source = with_state(|s| s.source).unwrap_or(Source::Filesystem);
    vimscript::command("tabnew")?;
    vimscript::command(&format!("let t:{TAB_NAME_VAR} = '{TAB_NAME}'"))?;
    let work = Window::current();
    vimscript::command("leftabove vsplit")?;
    let base = Window::current();
    for w in [base, work] {
        own_winbar(w)?;
    }
    REVIEW.with(|r| {
        *r.borrow_mut() =
            Some(Review { tab: TabPage::current(), base, work, was_open, source, waiting: None, shown: None });
    });

    // The explorer comes along, on what changed.
    with_state(|s| s.source = Source::GitStatus);
    explorer::open(None, false)?;
    explorer::remember_window(work);
    explorer::render()?;
    show_first_when_known()
}

/// Show the tree's first file once git has answered (at once when it has).
fn show_first_when_known() -> Result<()> {
    if let Some(path) = first_file() {
        return show(&path);
    }
    let waited = Rc::new(Cell::new(0u64));
    const STEP: u64 = 50;
    let timer = Timer::interval(STEP, move || {
        waited.set(waited.get() + STEP);
        let found = first_file();
        if found.is_none() && waited.get() < FIRST_FILE_WAIT_MS && is_open() {
            return;
        }
        if let Some(t) = with(|r| r.waiting.take()).flatten() {
            let _ = t.close();
        }
        if let Some(path) = found.filter(|_| is_here()) {
            report(show(&path));
        }
    })?;
    with(|r| r.waiting = Some(timer));
    Ok(())
}

fn is_open() -> bool {
    with(|r| r.tab.is_valid()).unwrap_or(false)
}

/// The first file in the tree.
fn first_file() -> Option<PathBuf> {
    with_state(|s| s.rows.iter().find(|r| r.kind == Kind::File).map(|r| r.path.clone())).flatten()
}

/// Show `path`'s changes: HEAD on the left, the file on the right, in diff
/// mode; the cursor on its first change.
pub fn show(path: &Path) -> Result<()> {
    let (base, work) = panes()?;
    for w in [base, work] {
        w.call(|| vimscript::command("diffoff"))?;
    }
    let (root, rel) =
        repo_path(path).unwrap_or_else(|| (path.parent().map(Path::to_path_buf).unwrap_or_default(), file_name(path)));

    // The left: the file at HEAD (empty when it is new).
    let head = git(&root, &["show", &format!("HEAD:{rel}")]).unwrap_or_default();
    let buf = scratch(&text_lines(&head))?;
    base.set_buffer(buf)?;
    // Named once the one it replaces is gone (two can't share a name); the
    // tab line shows its last part, `picker.rs @ HEAD`.
    buf.set_name(&format!("{SCHEME}{rel} @ HEAD"))?;
    if let Some(ft) = filetype(path) {
        buf.set_option("filetype", ft)?;
    }

    // The right: the file, or (deleted) nothing.
    if path.exists() {
        let file: String = vimscript::call("fnameescape", (path.to_string_lossy().into_owned(),))?;
        work.call(move || vimscript::command(&format!("edit {file}")))?;
    } else {
        let gone = scratch(&[])?;
        work.set_buffer(gone)?;
        gone.set_name(&format!("{SCHEME}{rel} (deleted)"))?;
    }
    with(|r| r.shown = Some((rel.clone(), !path.exists())));
    retitle();

    for w in [base, work] {
        w.call(|| vimscript::command("diffthis"))?;
    }
    work.call(|| {
        vimscript::command("normal! gg")?;
        // A change on the first line is the first change already.
        let on_first: i64 = vimscript::eval("diff_hlID(1, 1) + diff_filler(1)")?;
        if on_first == 0 {
            vimscript::command("silent! normal! ]c")?;
        }
        Ok(())
    })?;
    work.focus()?;
    explorer::remember_window(work);
    Ok(())
}

/// The two panes, made again when one was closed.
fn panes() -> Result<(Window, Window)> {
    let (mut base, mut work) = with(|r| (r.base, r.work)).ok_or_else(|| Error::invalid("no review open"))?;
    let tab = TabPage::current();
    let here = |w: Window| w.is_valid() && w.tabpage().ok() == Some(tab);
    if !here(work) {
        if here(base) {
            base.focus()?;
            vimscript::command("rightbelow vnew")?;
        } else {
            vimscript::command("botright vnew")?;
        }
        work = Window::current();
        own_winbar(work)?;
    }
    if !here(base) {
        work.focus()?;
        vimscript::command("leftabove vnew")?;
        base = Window::current();
        own_winbar(base)?;
    }
    vimscript::command("wincmd =")?;
    with(|r| {
        r.base = base;
        r.work = work;
    });
    Ok((base, work))
}

/// Close the review's tab (the explorer is put back by
/// [`after_window_closed`]).
pub fn close() -> Result<()> {
    let Some(tab) = with(|r| r.tab).filter(|t| t.is_valid()) else { return Ok(()) };
    // The last tab can't close: another one first.
    if TabPage::count() == 1 {
        vimscript::command("tabnew")?;
    }
    vimscript::command(&format!("tabclose {}", tab.number()?))?;
    Ok(())
}

/// After a window closed: when the review's tab is gone, the explorer goes
/// back to how it was (open on its source, or closed).
pub fn after_window_closed() {
    if with(|r| r.tab.is_valid()).unwrap_or(true) {
        return;
    }
    let Some(review) = REVIEW.with(|r| r.borrow_mut().take()) else { return };
    if let Some(t) = review.waiting {
        let _ = t.close();
    }
    with_state(|s| s.source = review.source);
    if review.was_open {
        report(explorer::open(None, false));
    } else {
        explorer::close();
    }
}

/// A buffer of `lines` that goes when it is no longer shown.
fn scratch(lines: &[String]) -> Result<Buffer> {
    let buf = Buffer::create(false, true)?;
    buf.set_lines(.., lines)?;
    buf.set_option("bufhidden", "wipe")?;
    buf.set_option("modifiable", false)?;
    Ok(buf)
}

/// A pane's winbar is the review's: set before a file shows in it, so a
/// winbar plugin (dropbar) leaves the window alone.
fn own_winbar(win: Window) -> Result<()> {
    Ok(win.set_local_option("winbar", " ")?)
}

/// Title the panes for the file shown, fitted to their widths (again after
/// a resize).
pub fn retitle() {
    let Some((base, work, Some((rel, deleted)))) = with(|r| (r.base, r.work, r.shown.clone())) else { return };
    for (win, label) in [(base, "HEAD"), (work, if deleted { "deleted" } else { "working tree" })] {
        if let Ok(width) = win.width() {
            let _ = win.set_local_option("winbar", title(&rel, label, width as usize));
        }
    }
}

/// A pane's title: the file's icon and path, cut from the left so its name
/// stays (`…/src/picker.rs`), and on the right what the pane shows.
fn title(rel: &str, label: &str, width: usize) -> String {
    let esc = |s: &str| s.replace('%', "%%");
    let name = file_name(Path::new(rel));
    let (icon, icon_hl) = wp_ui::icons::file(&name).unwrap_or_else(|| (String::new(), String::new()));
    let icon = if icon.is_empty() { String::new() } else { format!("%#{icon_hl}#{icon}%* ") };
    // A space each side, the icon (two cells), two before the label.
    let room = width.saturating_sub(label.chars().count() + 6);
    let path = render::truncate_start(rel, room);
    let (dir, name) = path.rsplit_once('/').map_or((String::new(), path.clone()), |(d, n)| (format!("{d}/"), n.into()));
    format!(" {icon}%#{}#{}%#{}#{}%*%=%#{}#{label}%* ", hl::HIDDEN, esc(&dir), hl::FILE, esc(&name), hl::HIDDEN)
}

/// Even out the two panes (after the explorer took or gave back its
/// columns).
pub fn balance() {
    if is_here() {
        let _ = vimscript::command("wincmd =");
    }
}

/// The repository `path` is in, and `path` relative to it.
fn repo_path(path: &Path) -> Option<(PathBuf, String)> {
    let top = git(path.parent()?, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(String::from_utf8_lossy(&top).trim());
    let rel = path.strip_prefix(&root).ok()?.to_string_lossy().into_owned();
    Some((root, rel))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Neovim's filetype for `path` (by its name and extension).
fn filetype(path: &Path) -> Option<String> {
    let l = lua::lua().ok()?;
    let f: mlua::Function = l.load("return function(p) return vim.filetype.match({ filename = p }) end").eval().ok()?;
    f.call::<Option<String>>(path.to_string_lossy().into_owned()).ok().flatten()
}

/// `bytes` as lines (no last empty one for the final newline).
fn text_lines(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines: Vec<String> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::text_lines;

    #[test]
    fn titles_keep_the_file_name_when_narrow() {
        let plain = |t: String| {
            let mut out = String::new();
            let mut rest = t.as_str();
            while let Some(i) = rest.find("%") {
                out.push_str(&rest[..i]);
                let after = &rest[i + 1..];
                rest = match after.chars().next() {
                    Some('#') => after[1..].split_once('#').map_or("", |(_, r)| r),
                    Some(_) => &after[1..],
                    None => "",
                };
            }
            out + rest
        };
        let wide = plain(super::title("code/src/plugins/seek/src/picker.rs", "HEAD", 80));
        assert!(wide.contains("code/src/plugins/seek/src/picker.rs") && wide.trim_end().ends_with("HEAD"));
        let narrow = plain(super::title("code/src/plugins/seek/src/picker.rs", "HEAD", 24));
        assert!(narrow.contains("…") && narrow.contains("picker.rs"), "{narrow}");
    }

    #[test]
    fn a_final_newline_is_not_a_line() {
        assert_eq!(text_lines(b"a\nb\n"), vec!["a", "b"]);
        assert_eq!(text_lines(b"a\r\nb"), vec!["a", "b"]);
        assert!(text_lines(b"").is_empty());
    }
}
