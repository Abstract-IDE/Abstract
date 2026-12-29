//! The menus: what is beside a part of the bar, to go to instead.

use std::path::Path;

use mlua::Function;
use wl_nvim::lua::vim_fn;
use wl_nvim::{Buffer, Window, vimscript};
use wp_ui::geometry::{Position, Size};
use wp_ui::widget::{Menu, MenuItem, MenuOptions};
use wp_ui::{Result, icons};

use crate::bar::{self, Bar};
use crate::setup::report;
use crate::source;
use crate::symbols::{Symbol, along, siblings};

const MAX_WIDTH: u32 = 60;
const MAX_HEIGHT: u32 = 15;

/// The menu of the innermost symbol the cursor is in; of the file when it is
/// in none.
pub fn pick() -> Result<()> {
    let win = Window::current();
    let Some(bar) = bar::get(win) else { return Ok(()) };
    open(win, bar.symbols.len())
}

/// The menu of a part of a window's bar: 0 is the file, then the symbols.
pub fn open(win: Window, part: usize) -> Result<()> {
    let Some(bar) = bar::get(win).filter(|_| win.is_valid()) else { return Ok(()) };
    let (row, col) = win.position()?;
    let col = col + bar.starts.get(part).copied().flatten().unwrap_or(1);
    // Under the bar, its names under the part's.
    let at = Position::Beside { row: row as u32, col: (col as u32).saturating_sub(3) };
    // Its buffer isn't a file's.
    let buf = win.buffer()?;
    if part == 0 {
        return if buf.buftype()? == wl_nvim::Buftype::Normal { files(win, buf, at) } else { Ok(()) };
    }
    let depth = part - 1;
    let Some(symbol) = bar.symbols.get(depth) else { return Ok(()) };
    match &bar.tree {
        Some((_, way)) => level(win, bar.clone(), way[..=depth].to_vec(), at),
        None => {
            let (row, col) = win.cursor()?;
            let list = source::beside(buf, (row - 1, col), depth)?;
            let selected = list.iter().position(|s| s.start == symbol.start && s.end == symbol.end);
            let chosen = list.clone();
            let go = move |i: usize| report(jump(win, chosen[i].at, "utf-8"));
            let click = go.clone();
            menu(&list, selected.unwrap_or(0), at)?.on_click(move |i, _| click(i)).open(move |i| {
                i.map(&go);
            })
        },
    }
}

fn menu(symbols: &[Symbol], selected: usize, position: Position) -> Result<Menu<usize>> {
    let items = symbols.iter().enumerate().map(|(i, s)| {
        let more = if s.children.is_empty() { "" } else { " ›" };
        MenuItem::new(format!("{} {}{more}", s.kind.look().0, s.name.replace('\n', " ")), i)
    });
    let menu = Menu::new(items.collect(), options(position))?;
    menu.selected().set(selected);
    Ok(menu)
}

fn options(position: Position) -> MenuOptions {
    MenuOptions { size: Size::fit_content(MAX_WIDTH, MAX_HEIGHT), position, ..Default::default() }
}

/// The symbols beside the last one of `way`, that one selected; `l` goes to
/// those in one, `h` back out. A click goes in too, or there when there is
/// nothing in it.
fn level(win: Window, bar: Bar, way: Vec<usize>, at: Position) -> Result<()> {
    let Some((tree, _)) = bar.tree.clone() else { return Ok(()) };
    let list = siblings(&tree.symbols, &way);
    let mut menu = menu(list, way.last().copied().unwrap_or(0), at)?;
    // Into the symbol `i`; whether there is something in it.
    let enter = {
        let (tree, bar, way) = (tree.clone(), bar.clone(), way.clone());
        move |i: usize| {
            let mut way = way.clone();
            way.pop();
            way.push(i);
            let inside = along(&tree.symbols, &way).last().is_some_and(|s| !s.children.is_empty());
            if inside {
                way.push(0);
                report(level(win, bar.clone(), way, at));
            }
            inside
        }
    };
    let go = {
        let way = way.clone();
        move |i: usize| {
            if let Some(symbol) = siblings(&tree.symbols, &way).get(i) {
                report(jump(win, symbol.at, &tree.encoding));
            }
        }
    };
    for key in ["l", "<Right>"] {
        let (enter, bar, way) = (enter.clone(), bar.clone(), way.clone());
        menu = menu.on_item(key, move |i, _| {
            // Nothing in it: the same menu again.
            if !enter(i) {
                let mut way = way.clone();
                way.pop();
                way.push(i);
                report(level(win, bar.clone(), way, at));
            }
        });
    }
    for key in ["h", "<Left>"] {
        let (bar, way) = (bar.clone(), way.clone());
        menu = menu.on_item(key, move |i, _| {
            let mut way = way.clone();
            way.pop();
            if way.is_empty() {
                way.push(i);
            }
            report(level(win, bar.clone(), way, at));
        });
    }
    let click = go.clone();
    menu.on_click(move |i, _| {
        if !enter(i) {
            click(i);
        }
    })
    .open(move |i| {
        i.map(&go);
    })
}

fn jump(win: Window, (row, col): (usize, usize), encoding: &str) -> Result<()> {
    if !win.is_valid() {
        return Ok(());
    }
    let buf = win.buffer()?;
    // The text may have changed since.
    let row = row.min(buf.line_count()?.saturating_sub(1));
    let line = buf.line(row)?.unwrap_or_default();
    let byte: Function = vim_fn("str_byteindex")?;
    let col = if encoding == "utf-8" { col } else { byte.call((line, encoding, col, false))? };
    win.focus()?;
    // `<C-o>` comes back.
    vimscript::command("normal! m'")?;
    win.set_cursor(row + 1, col)?;
    Ok(vimscript::command("normal! zv")?)
}

/// The files in the same directory.
fn files(win: Window, buf: Buffer, at: Position) -> Result<()> {
    let name = buf.name()?;
    let path = Path::new(&name);
    let (Some(dir), Some(file)) = (path.parent(), path.file_name().and_then(|f| f.to_str())) else { return Ok(()) };
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    let mut names: Vec<String> = entries
        .flatten()
        // Through links too.
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    let selected = names.iter().position(|n| n == file).unwrap_or(0);
    let items = names.into_iter().map(|n| {
        let icon = icons::file(&n).map(|(icon, _)| icon).unwrap_or_default();
        MenuItem::new(format!("{icon} {n}"), n)
    });
    let menu = Menu::new(items.collect(), options(at))?;
    menu.selected().set(selected);
    let (dir, file) = (dir.to_path_buf(), file.to_string());
    let edit = move |chosen: String| {
        if chosen == file || !win.is_valid() {
            return;
        }
        report((|| {
            win.focus()?;
            let path: String = vimscript::call("fnameescape", (dir.join(chosen).to_string_lossy().as_ref(),))?;
            Ok(vimscript::command(&format!("edit {path}"))?)
        })());
    };
    let click = edit.clone();
    menu.on_click(move |_, chosen| click(chosen)).open(move |chosen| {
        chosen.map(&edit);
    })
}
