//! What the explorer's keys do: opening, moving around the tree, and file
//! operations (asked for through ab-nui's input and menu).

use std::path::{Path, PathBuf};

use wl_nvim::{Buffer, Window, vimscript};
use wp_ui::geometry::{Dim, Position, Size};
use wp_ui::text::{Line, Span, display_width};
use wp_ui::view::Level;
use wp_ui::widget::{Input, InputOptions, Menu, MenuItem, MenuOptions, Popup, PopupOptions};
use wp_ui::{Error, Result};

use crate::config::{Action, Side, Source};
use crate::explorer::{self, Clip, Filter, message, report, with_state};
use crate::model::{Kind, Row};

/// How a file opens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Edit,
    Split,
    VSplit,
    Tab,
}

/// File-system errors as the plugin's errors.
trait Io<T> {
    fn io(self) -> Result<T>;
}

impl<T> Io<T> for std::io::Result<T> {
    fn io(self) -> Result<T> {
        self.map_err(|e| Error::invalid(e.to_string()))
    }
}

/// The row under the cursor.
pub fn current_row() -> Option<Row> {
    // The selection (scrolling may have moved the cursor away from it).
    let selected = with_state(|s| {
        let p = s.selected.as_ref()?;
        s.rows.iter().find(|r| r.path == *p).cloned()
    })
    .flatten();
    selected.or_else(cursor_row)
}

/// The row under the cursor.
pub fn cursor_row() -> Option<Row> {
    let win = explorer::window()?;
    let (line, _) = win.cursor().ok()?;
    with_state(|s| s.rows.get(explorer::line_to_row(line)?).cloned()).flatten()
}

/// The directory an operation on the current row works in: the row's own
/// (or the root's) for a directory, the file's directory for a file.
fn target_dir(row: Option<&Row>) -> PathBuf {
    match row {
        Some(r) if r.is_dir() => r.path.clone(),
        Some(r) => r.path.parent().map(Path::to_path_buf).unwrap_or_default(),
        None => with_state(|s| s.root.clone()).unwrap_or_default(),
    }
}

pub fn run(action: Action) {
    report(try_run(action));
}

fn try_run(action: Action) -> Result<()> {
    let row = current_row();
    match action {
        Action::Open => match &row {
            Some(r) if r.kind == Kind::Root => Ok(()),
            Some(r) if r.is_dir() => toggle(r),
            Some(r) => open_file(&r.path, How::Edit),
            None => Ok(()),
        },
        Action::OpenSplit => open_row(row, How::Split),
        Action::OpenVSplit => open_row(row, How::VSplit),
        Action::OpenTab => open_row(row, How::Tab),
        Action::Expand => match &row {
            Some(r) if matches!(r.kind, Kind::Dir { open: false, .. }) => toggle(r),
            // Open already: down to its first child.
            Some(r) if r.is_dir() => move_cursor(1),
            Some(r) => open_file(&r.path, How::Edit),
            None => Ok(()),
        },
        Action::Collapse => match &row {
            Some(r) if matches!(r.kind, Kind::Dir { open: true, .. }) => toggle(r),
            Some(r) => to_parent(r),
            None => Ok(()),
        },
        Action::ToggleNode => match &row {
            Some(r) if matches!(r.kind, Kind::Dir { .. }) => toggle(r),
            _ => Ok(()),
        },
        Action::CloseAllNodes => {
            with_state(|s| {
                s.expanded.clear();
                let dirs: std::collections::HashSet<PathBuf> =
                    s.rows.iter().filter(|r| matches!(r.kind, Kind::Dir { .. })).map(|r| r.path.clone()).collect();
                s.collapsed.insert(s.source, dirs);
            });
            explorer::render()?;
            explorer::fit_names();
            Ok(())
        },
        Action::ExpandAllNodes => expand_all(target_dir(row.as_ref())),
        Action::TogglePreview => explorer::toggle_preview(),
        Action::Add => add(row.as_ref(), false),
        Action::AddDirectory => add(row.as_ref(), true),
        Action::Delete => delete(row),
        Action::Rename => rename(row),
        Action::Copy => copy_or_move(row, false),
        Action::Move => copy_or_move(row, true),
        Action::CopyToClipboard => clip(row, Clip::Copy),
        Action::CutToClipboard => clip(row, Clip::Cut),
        Action::Paste => paste(row.as_ref()),
        Action::YankPath => yank_path(row),
        Action::ToggleHidden => {
            with_state(|s| s.show_hidden = !s.show_hidden);
            explorer::refresh();
            Ok(())
        },
        Action::Filter => filter(),
        Action::ClearFilter => {
            with_state(|s| s.filter = None);
            explorer::render()
        },
        Action::Refresh => {
            explorer::refresh();
            Ok(())
        },
        Action::NavigateUp => {
            let Some(root) = with_state(|s| s.root.clone()) else { return Ok(()) };
            if let Some(parent) = root.parent() {
                explorer::set_root(parent.to_path_buf());
                select(root.clone());
                explorer::refresh();
            }
            Ok(())
        },
        Action::ProjectRoot => project_root(),
        Action::SetRoot => {
            let dir = target_dir(row.as_ref());
            explorer::set_root(dir);
            explorer::refresh();
            Ok(())
        },
        Action::ShowInfo => show_info(row),
        Action::PrevGitChange => jump_git_change(false),
        Action::NextGitChange => jump_git_change(true),
        Action::PrevSource => switch_source(false),
        Action::NextSource => switch_source(true),
        Action::Review => crate::review::open(),
        Action::Help => help(),
        Action::Close if crate::review::is_here() => crate::review::close(),
        Action::Close => {
            explorer::close();
            Ok(())
        },
    }
}

// ============================================================================
// Opening and moving around
// ============================================================================

fn open_row(row: Option<Row>, how: How) -> Result<()> {
    match row {
        Some(r) if !r.is_dir() => open_file(&r.path, how),
        _ => Ok(()),
    }
}

/// Open `path` in the window files go to (made when there is none).
fn open_file(path: &Path, how: How) -> Result<()> {
    // In the review, a file opens as its diff.
    if how == How::Edit && crate::review::is_here() {
        return crate::review::show(path);
    }
    let file: String = vimscript::call("fnameescape", (path.to_string_lossy().into_owned(),))?;
    if how == How::Tab {
        vimscript::command(&format!("tabedit {file}"))?;
    } else {
        let target = with_state(|s| s.last_win).flatten().filter(|w| w.is_valid() && Some(*w) != explorer::window());
        match target {
            Some(w) => w.focus()?,
            None => {
                // No window for files: one beside the explorer.
                let side = with_state(|s| s.config.side).unwrap_or(Side::Left);
                let place = if side == Side::Left { "botright" } else { "topleft" };
                vimscript::command(&format!("{place} vsplit"))?;
                vimscript::command("wincmd =")?;
            },
        }
        match how {
            How::Split => vimscript::command("split")?,
            How::VSplit => vimscript::command("vsplit")?,
            _ => {},
        }
        vimscript::command(&format!("edit {file}"))?;
    }
    explorer::remember_window(Window::current());
    explorer::fit_names();
    if with_state(|s| s.config.close_on_open).unwrap_or(false) {
        explorer::close();
    }
    Ok(())
}

/// Open or close directory `row`.
fn toggle(row: &Row) -> Result<()> {
    with_state(|s| {
        if s.source == Source::Filesystem && s.filter.is_none() {
            if !s.expanded.remove(&row.path) {
                s.expanded.insert(row.path.clone());
            }
        } else {
            let c = s.collapsed.entry(s.source).or_default();
            if !c.remove(&row.path) {
                c.insert(row.path.clone());
            }
        }
    });
    explorer::render()?;
    // Its files are a level deeper: their names in view (or, closed, back).
    explorer::fit_names();
    Ok(())
}

fn move_cursor(by: i64) -> Result<()> {
    let Some(win) = explorer::window() else { return Ok(()) };
    let (line, col) = win.cursor()?;
    let n = with_state(|s| s.rows.len()).unwrap_or(0) as i64;
    let to = (line as i64 + by).clamp(1, n.max(1));
    Ok(win.set_cursor(to as usize, col)?)
}

/// The cursor to `row`'s directory.
fn to_parent(row: &Row) -> Result<()> {
    let Some(parent) = row.path.parent() else { return Ok(()) };
    let at = with_state(|s| s.rows.iter().position(|r| r.path == parent)).flatten();
    match (at, explorer::window()) {
        (Some(i), Some(win)) => Ok(win.set_cursor(explorer::row_to_line(i), 0)?),
        _ => Ok(()),
    }
}

/// Put the cursor on `path` at the next draw.
/// The root back to the project of the file you are in (the one files
/// open in), else of the root; the tree opened to that file.
pub fn project_root() -> Result<()> {
    let Some((project, root, win)) = with_state(|s| (s.config.project.clone(), s.root.clone(), s.last_win)) else {
        return Ok(());
    };
    let Some(project) = project else {
        message("no project finder set (`project`)", Level::Warn);
        return Ok(());
    };
    let file = win
        .filter(|w| w.is_valid())
        .and_then(|w| w.buffer().ok())
        .filter(|b| b.buftype().ok() == Some(wl_nvim::Buftype::Normal))
        .and_then(|b| b.name().ok())
        .filter(|n| !n.is_empty())
        .map(PathBuf::from);
    let Some(top) = file.as_deref().and_then(|f| project.root_of(f)).or_else(|| project.root_of(&root)) else {
        message("not in a project", Level::Info);
        return Ok(());
    };
    explorer::set_root(top.clone());
    match file.filter(|f| f.starts_with(&top)) {
        Some(f) => explorer::reveal(&f),
        None => {
            explorer::refresh();
            Ok(())
        },
    }
}

fn select(path: PathBuf) {
    with_state(|s| s.set_pending_select(path));
}

/// Open every directory below `dir` (hidden ones only when shown; at most
/// a few thousand).
fn expand_all(dir: PathBuf) -> Result<()> {
    let mut queue = vec![dir];
    let mut opened = 0;
    while let Some(d) = queue.pop() {
        if opened > 2000 {
            break;
        }
        let kids = with_state(|s| s.visible_children(&d)).unwrap_or_default();
        with_state(|s| s.expanded.insert(d.clone()));
        opened += 1;
        queue.extend(kids.into_iter().filter(|(e, _)| e.is_dir).map(|(e, _)| e.path));
    }
    with_state(|s| s.source = Source::Filesystem);
    explorer::render()?;
    explorer::fit_names();
    Ok(())
}

fn switch_source(forward: bool) -> Result<()> {
    with_state(|s| {
        let list = &s.config.sources;
        if list.is_empty() {
            return;
        }
        let at = list.iter().position(|x| *x == s.source).unwrap_or(0);
        let n = list.len();
        s.source = list[if forward { (at + 1) % n } else { (at + n - 1) % n }];
    });
    explorer::render()
}

fn jump_git_change(forward: bool) -> Result<()> {
    let Some(win) = explorer::window() else { return Ok(()) };
    let (line, _) = win.cursor()?;
    let hit = with_state(|s| {
        let n = s.rows.len();
        let cur = explorer::line_to_row(line).unwrap_or(0);
        let order: Vec<usize> = (1..=n).map(|k| if forward { (cur + k) % n } else { (cur + n - k % n) % n }).collect();
        order.into_iter().find(|&i| {
            let row = s.rows[i].clone();
            !row.is_dir() && s.gits.status(&row.path).is_some_and(|st| st.change != crate::git::Change::Ignored)
        })
    })
    .flatten();
    match hit {
        Some(i) => Ok(win.set_cursor(explorer::row_to_line(i), 0)?),
        None => Ok(()),
    }
}

fn filter() -> Result<()> {
    let initial = with_state(|s| {
        s.source = Source::Filesystem;
        s.filter.as_ref().map(|f| f.query.clone()).unwrap_or_default()
    })
    .unwrap_or_default();
    // Typed in place: inside the filter bar's box (the header window's line
    // below its top border, past the border and a space), when there is one.
    let pad = with_state(|s| s.config.filter_margin).unwrap_or(0);
    let place = explorer::header_window().and_then(|w| {
        let (row, col) = w.position().ok()?;
        let bar = usize::from(w.option::<String>("winbar").is_ok_and(|b| !b.is_empty()));
        Some((row + bar + 1, col + pad + 2, (w.width().ok()? as usize).saturating_sub(2 * pad + 4)))
    });
    let opts = match place {
        Some((row, col, width)) => InputOptions {
            title: None,
            width: Size { width: Dim::Cells(width.max(4) as u32), height: Dim::Cells(1) },
            position: Position::At { row: row as f64, col: col as f64 },
            border: wp_ui::nvim::Border::None,
            initial,
            vim_modes: true,
        },
        None => InputOptions { title: Some(" Filter ".into()), initial, vim_modes: true, ..Default::default() },
    };
    let input = Input::new(opts)?.on_change(|q| {
        with_state(|s| match s.filter.as_mut() {
            Some(f) => f.query = q.to_string(),
            None => s.filter = Some(Filter::new(q)),
        });
        report(explorer::render());
    });
    input.open(|done| {
        // Cancelled: the tree as it was.
        if done.is_none() {
            with_state(|s| s.filter = None);
        }
        if let Some(w) = explorer::window() {
            let _ = w.focus();
        }
        report(explorer::render());
    })
}

fn help() -> Result<()> {
    let Some(config) = with_state(|s| s.config.clone()) else { return Ok(()) };
    let rows = explorer::help_lines(&config);
    let key_w = rows.iter().map(|(k, _)| display_width(k)).max().unwrap_or(0) as usize;
    let lines: Vec<Line> = rows
        .iter()
        .map(|(keys, what)| {
            Line::from_spans([
                Span::hl(format!(" {keys:<key_w$}  "), crate::hl::SOURCE_ACTIVE),
                Span::raw(format!("{what}  ")),
            ])
        })
        .collect();
    let popup = Popup::new(PopupOptions {
        title: Some(" Explorer keys ".into()),
        size: Size::fit_content(100, lines.len() as u32),
        locked: true,
        close_on_leave: true,
        ..Default::default()
    })?;
    popup.set_content(&lines)?;
    for lhs in ["q", "<Esc>", "?"] {
        let p = popup.clone();
        popup.on_key("n", lhs, move || p.close())?;
    }
    popup.open()
}

fn show_info(row: Option<Row>) -> Result<()> {
    let Some(r) = row else { return Ok(()) };
    let meta = std::fs::symlink_metadata(&r.path).io()?;
    let kind = if meta.file_type().is_symlink() {
        "link"
    } else if meta.is_dir() {
        "directory"
    } else {
        "file"
    };
    let secs = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
    let when: String = secs
        .and_then(|s| vimscript::call("strftime", ("%Y-%m-%d %H:%M:%S", s as i64)).ok())
        .unwrap_or_default();
    let msg = format!("{}\n{kind}, {}\nmodified {when}", r.path.display(), size(meta.len()));
    message(&msg, Level::Info);
    Ok(())
}

fn size(bytes: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < units.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", units[u]) }
}

// ============================================================================
// File operations
// ============================================================================

/// Where prompts and menus go: next to the row they are about.
fn beside_row() -> Position {
    explorer::selected_cell().map_or(Position::Center, |(row, col)| Position::Beside { row, col })
}

/// Ask for a line of text (`initial` filled in); `then` gets it when given.
fn ask(title: &str, initial: String, then: impl Fn(String) -> Result<()> + 'static) -> Result<()> {
    // Edited the Vim way: `<Esc>` to normal mode, `<Esc>`/`q` there cancels.
    let input = Input::new(InputOptions {
        title: Some(format!(" {title} ")),
        width: Size { width: Dim::Fit { min: 40, max: 80 }, height: Dim::Cells(1) },
        position: beside_row(),
        initial,
        vim_modes: true,
        ..Default::default()
    })?;
    input.open(move |text| {
        if let Some(t) = text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            report(then(t));
        }
        if let Some(w) = explorer::window() {
            let _ = w.focus();
        }
    })
}

/// Done: read the tree again, the cursor on `path`.
fn changed(path: Option<PathBuf>) {
    if let Some(p) = path {
        with_state(|s| {
            s.source = Source::Filesystem;
            s.open_to(&p);
            s.set_pending_select(p);
        });
    }
    explorer::refresh();
}

fn add(row: Option<&Row>, dir_only: bool) -> Result<()> {
    let dir = target_dir(row);
    // By name: the prompt is next to it in the tree.
    let shown = dir.file_name().map_or_else(|| crate::fs::display(&dir), |n| n.to_string_lossy().into_owned());
    let title = if dir_only {
        format!("Add directory in {shown}")
    } else {
        format!("Add in {shown} (end with / for a directory)")
    };
    ask(&title, String::new(), move |name| {
        let path = dir.join(&name);
        if path.exists() {
            return Err(Error::invalid(format!("{} already exists", path.display())));
        }
        if dir_only || name.ends_with('/') {
            std::fs::create_dir_all(&path).io()?;
        } else {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).io()?;
            }
            std::fs::File::create(&path).io()?;
        }
        changed(Some(path));
        Ok(())
    })
}

fn delete(row: Option<Row>) -> Result<()> {
    let Some(r) = row.filter(|r| r.kind != Kind::Root) else { return Ok(()) };
    let path = r.path.clone();
    let menu = Menu::new(
        vec![MenuItem::new("No", false), MenuItem::new(format!("Yes, delete {}", r.name), true)],
        MenuOptions {
            title: Some(format!(" Delete {}? ", r.name)),
            size: Size { width: Dim::Fit { min: 24, max: 80 }, height: Dim::Cells(2) },
            position: beside_row(),
            ..Default::default()
        },
    )?;
    menu.open(move |yes| {
        if yes != Some(true) {
            return;
        }
        let res = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        match res {
            Ok(()) => {
                wipe_buffers(&path);
                changed(path.parent().map(Path::to_path_buf));
            },
            Err(e) => message(&format!("delete {}: {e}", path.display()), Level::Error),
        }
    })
}

fn rename(row: Option<Row>) -> Result<()> {
    let Some(r) = row.filter(|r| r.kind != Kind::Root) else { return Ok(()) };
    let from = r.path.clone();
    ask(&format!("Rename {}", r.name), r.name.clone(), move |name| {
        let to = from.parent().map(|p| p.join(&name)).unwrap_or_else(|| PathBuf::from(&name));
        move_path(&from, &to)?;
        changed(Some(to));
        Ok(())
    })
}

/// Copy or move the row to a path asked for (relative to the root).
fn copy_or_move(row: Option<Row>, moving: bool) -> Result<()> {
    let Some(r) = row.filter(|r| r.kind != Kind::Root) else { return Ok(()) };
    let root = with_state(|s| s.root.clone()).unwrap_or_default();
    let from = r.path.clone();
    let rel = crate::fs::relative(&from, &root).to_string_lossy().into_owned();
    let title = if moving { format!("Move {}", r.name) } else { format!("Copy {}", r.name) };
    ask(&title, rel, move |dest| {
        let to = if Path::new(&dest).is_absolute() { PathBuf::from(&dest) } else { root.join(&dest) };
        if to == from {
            return Ok(());
        }
        if to.exists() {
            return Err(Error::invalid(format!("{} already exists", to.display())));
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).io()?;
        }
        if moving {
            move_path(&from, &to)?
        } else {
            copy_path(&from, &to)?
        }
        changed(Some(to));
        Ok(())
    })
}

fn clip(row: Option<Row>, how: Clip) -> Result<()> {
    let Some(r) = row.filter(|r| r.kind != Kind::Root) else { return Ok(()) };
    let n = with_state(|s| {
        // Again on the same item: off the clipboard.
        match s.clipboard.iter().position(|(p, c)| *p == r.path && *c == how) {
            Some(i) => {
                s.clipboard.remove(i);
            },
            None => {
                s.clipboard.retain(|(p, _)| *p != r.path);
                s.clipboard.push((r.path.clone(), how));
            },
        }
        s.clipboard.len()
    })
    .unwrap_or(0);
    let verb = if how == Clip::Copy { "copy" } else { "cut" };
    message(&format!("{n} item(s) on the clipboard (last: {verb} {})", r.name), Level::Info);
    Ok(())
}

fn paste(row: Option<&Row>) -> Result<()> {
    let dir = target_dir(row);
    let items = with_state(|s| std::mem::take(&mut s.clipboard)).unwrap_or_default();
    if items.is_empty() {
        message("the clipboard is empty", Level::Warn);
        return Ok(());
    }
    let mut last = None;
    for (from, how) in items {
        let Some(name) = from.file_name() else { continue };
        let to = unique(&dir.join(name));
        let res = match how {
            Clip::Copy => copy_path(&from, &to),
            Clip::Cut => move_path(&from, &to),
        };
        match res {
            Ok(()) => last = Some(to),
            Err(e) => message(&format!("paste {}: {e}", from.display()), Level::Error),
        }
    }
    changed(last);
    Ok(())
}

/// `path`, or `name copy`, `name copy 2`… when it is taken.
fn unique(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    (1..)
        .map(|n| if n == 1 { format!("{stem} copy{ext}") } else { format!("{stem} copy {n}{ext}") })
        .map(|name| dir.join(name))
        .find(|p| !p.exists())
        .unwrap_or_else(|| path.to_path_buf())
}

fn yank_path(row: Option<Row>) -> Result<()> {
    let Some(r) = row else { return Ok(()) };
    let root = with_state(|s| s.root.clone()).unwrap_or_default();
    let choices = [
        ("name", r.name.clone()),
        ("relative", crate::fs::relative(&r.path, &root).to_string_lossy().into_owned()),
        ("absolute", r.path.to_string_lossy().into_owned()),
    ];
    let menu = Menu::new(
        choices.iter().map(|(k, v)| MenuItem::new(format!("{k}: {v}"), v.clone())).collect(),
        MenuOptions {
            title: Some(" Yank ".into()),
            size: Size { width: Dim::Fit { min: 20, max: 100 }, height: Dim::Cells(3) },
            position: beside_row(),
            ..Default::default()
        },
    )?;
    menu.open(|text| {
        let Some(text) = text else { return };
        let _ = vimscript::call::<i64>("setreg", ("\"", text.clone()));
        // The system clipboard, when there is one.
        let _ = vimscript::call::<i64>("setreg", ("+", text.clone()));
        message(&format!("yanked {text}"), Level::Info);
    })
}

/// Move (rename) a file or directory, also across file systems; open
/// buffers follow it.
fn move_path(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        return Err(Error::invalid(format!("{} already exists", to.display())));
    }
    if std::fs::rename(from, to).is_err() {
        copy_path(from, to)?;
        if from.is_dir() { std::fs::remove_dir_all(from).io()? } else { std::fs::remove_file(from).io()? }
    }
    rename_buffers(from, to);
    Ok(())
}

fn copy_path(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to).io()?;
        for entry in std::fs::read_dir(from).io()? {
            let entry = entry.io()?;
            copy_path(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(from, to).io()?;
    }
    Ok(())
}

/// Buffers of files below `old` now under `new` (reloaded, when unchanged).
fn rename_buffers(old: &Path, new: &Path) {
    for buf in Buffer::list() {
        let Some(name) = buf.name().ok().map(PathBuf::from) else { continue };
        let Ok(rest) = name.strip_prefix(old) else { continue };
        let target = if rest.as_os_str().is_empty() { new.to_path_buf() } else { new.join(rest) };
        if buf.set_name(&target.to_string_lossy()).is_err() {
            continue;
        }
        if buf.is_loaded() && !buf.option::<bool>("modified").unwrap_or(true) {
            let _ = wp_ui::lua::lua().and_then(|l| {
                let f: mlua::Function = l
                    .load("function(b) vim.api.nvim_buf_call(b, function() vim.cmd('silent! edit!') end) end")
                    .eval()?;
                Ok(f.call::<()>(buf.id())?)
            });
        }
    }
}

/// Wipe the buffers of files below `path` (deleted).
fn wipe_buffers(path: &Path) {
    for buf in Buffer::list() {
        if buf.name().is_ok_and(|n| Path::new(&n).starts_with(path)) {
            let _ = buf.delete(true);
        }
    }
}
