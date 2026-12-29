//! The bars: worked out when something they say changes, and set as the
//! window's own `'winbar'`, which Neovim then draws by itself.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use wl_nvim::{Buffer, Buftype, TabPage, Window, editor, lua, vimscript};
use wp_ui::{Result, icons};

use crate::config::Config;
use crate::line::{self, Part};
use crate::source::{self, Tree};
use crate::symbols::{Symbol, along, path};
use crate::treesitter;

/// Moving the cursor doesn't wait for this; many moves are one.
const UPDATE_AFTER_MS: u64 = 30;
const TERMINAL_ICON: &str = "\u{f489}";

/// What a window's bar was made of.
#[derive(Clone, Default)]
pub struct Bar {
    /// The symbols the cursor is in, from the outermost.
    pub symbols: Vec<Symbol>,
    /// All of them, and the way to those; `None`: from the syntax tree.
    pub tree: Option<(Rc<Tree>, Vec<usize>)>,
    /// The column of the file, and of each symbol.
    pub starts: Vec<Option<usize>>,
}

thread_local! {
    static BARS: RefCell<HashMap<Window, Bar>> = RefCell::default();
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    /// An update is to come: of this window, or of all.
    static SOON: Cell<Option<bool>> = const { Cell::new(None) };
}

pub fn get(win: Window) -> Option<Bar> {
    BARS.with_borrow(|b| b.get(&win).cloned())
}

pub fn is_enabled() -> bool {
    ENABLED.get()
}

/// Turn the bars on or off.
pub fn set_enabled(on: bool) {
    ENABLED.set(on);
    if on {
        source::refresh(Buffer::current());
        update_soon(true);
        return;
    }
    BARS.with_borrow_mut(HashMap::clear);
    for win in Window::list() {
        let _ = remove(win);
    }
}

/// Update the window with the cursor, or `all` on screen, in a moment.
pub fn update_soon(all: bool) {
    if !is_enabled() {
        return;
    }
    let waiting = SOON.replace(Some(all || SOON.get() == Some(true)));
    if waiting.is_none() {
        let update = || {
            let all = SOON.take() == Some(true);
            if is_enabled() && !editor::exiting() {
                update(all);
            }
        };
        if lua::defer(UPDATE_AFTER_MS, update).is_err() {
            SOON.set(None);
        }
    }
}

fn update(all: bool) {
    let config = crate::config();
    let wins = if all { TabPage::current().windows().unwrap_or_default() } else { vec![Window::current()] };
    for win in wins {
        // One that is just closing has nothing to say.
        let _ = update_window(win, &config);
    }
    if all {
        BARS.with_borrow_mut(|b| b.retain(|win, _| win.is_valid()));
        source::forget_gone();
    }
}

fn is_ours(bar: &str) -> bool {
    bar.contains(line::CLICK)
}

fn remove(win: Window) -> Result<()> {
    if is_ours(&win.option::<String>("winbar")?) {
        win.set_local_option("winbar", "")?;
    }
    Ok(())
}

/// The first part, for the windows that have a bar: those of a file, and
/// terminals.
fn file(win: Window, buf: Buffer, config: &Config) -> Result<Option<Part>> {
    let special: String = vimscript::call("win_gettype", (win.id(),))?;
    if win.is_float() || !special.is_empty() || config.ignore_filetypes.contains(&buf.filetype()?) {
        return Ok(None);
    }
    let name = buf.name()?;
    let name_hl = line::FILE.to_string();
    match buf.buftype()? {
        Buftype::Normal if !name.is_empty() => {
            let name = name.rsplit('/').next().unwrap_or_default().to_string();
            let (icon, icon_hl) = icons::file(&name).unwrap_or_default();
            Ok(Some(Part { icon, icon_hl, name, name_hl, modified: buf.option("modified")? }))
        },
        Buftype::Terminal => {
            // Without one of its own, it is the buffer's name.
            let title = buf.var::<String>("term_title").ok().filter(|t| !t.is_empty() && *t != name);
            let name = title.unwrap_or_else(|| name.rsplit(':').next().unwrap_or_default().to_string());
            Ok(Some(Part { icon: TERMINAL_ICON.into(), icon_hl: line::NAME.into(), name, name_hl, modified: false }))
        },
        _ => Ok(None),
    }
}

fn update_window(win: Window, config: &Config) -> Result<()> {
    let current: String = win.option("winbar")?;
    if !current.is_empty() && !is_ours(&current) {
        return Ok(());
    }
    let buf = win.buffer()?;
    let Some(file) = file(win, buf, config)? else {
        BARS.with_borrow_mut(|b| b.remove(&win));
        return remove(win);
    };
    let mut bar = Bar::default();
    if config.symbols && buf.buftype()? == Buftype::Normal {
        let (row, col) = win.cursor()?;
        let pos = (row - 1, col);
        match source::tree(buf)? {
            Some(tree) => {
                let way = path(&tree.symbols, pos);
                bar.symbols = along(&tree.symbols, &way).into_iter().cloned().collect();
                bar.tree = Some((tree, way));
            },
            // A text without a parser, or a parser that fails: the file only.
            None => bar.symbols = treesitter::around(buf, pos).unwrap_or_default(),
        }
        // Their own are in the tree.
        bar.symbols.iter_mut().for_each(|s| s.children.clear());
    }
    let mut parts = vec![file];
    parts.extend(bar.symbols.iter().map(|s| {
        let (icon, hl) = s.kind.look();
        let name_hl = line::NAME.into();
        Part { icon: icon.into(), icon_hl: hl.into(), name: s.name.clone(), name_hl, modified: false }
    }));
    let (text, starts) = line::render(&parts, &config.separator, win.width()? as usize);
    bar.starts = starts;
    BARS.with_borrow_mut(|b| b.insert(win, bar));
    if text != current {
        win.set_local_option("winbar", text)?;
    }
    Ok(())
}
