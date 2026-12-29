//! Styling them, while Neovim redraws.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use wl_nvim::highlight::{self, Highlight};
use wl_nvim::{
    Buffer, Buftype, Chunk, DecorationProvider, DrawRange, DrawWin, Extmark, HlMode, Namespace, VirtTextPos,
};
use wl_nvim::{option, vimscript};
use wp_ui::{Result, icons};

use crate::config::Config;
use crate::parse::{self, Item, Kind, Row};
use crate::setup::config;

/// Above what Neovim highlights them with (100, treesitter's), below what is
/// searched for or selected.
const PRIORITY: u32 = 110;

const HL_CODE: &str = "AbstractHelpviewCodeBlock";
const HL_LABEL: &str = "AbstractHelpviewLabel";
const HL_CHAPTER: &str = "AbstractHelpviewChapter";
const HL_SECTION: &str = "AbstractHelpviewSection";
const HL_RULE: &str = "AbstractHelpviewRule";
const HL_URL_ICON: &str = "AbstractHelpviewUrlIcon";
const HL_MODELINE: &str = "AbstractHelpviewModeline";

/// Each kind's group, the group its colour is taken from, and whether it is
/// on a background of that colour.
const KINDS: [(Kind, &str, &str, bool); 10] = [
    (Kind::Tag, "AbstractHelpviewTag", "String", true),
    (Kind::Link, "AbstractHelpviewLink", "Function", true),
    (Kind::Option, "AbstractHelpviewOption", "Constant", true),
    (Kind::Code, "AbstractHelpviewCode", "Special", true),
    (Kind::Argument, "AbstractHelpviewArgument", "Type", true),
    (Kind::Key, "AbstractHelpviewKey", "Statement", true),
    (Kind::Note, "AbstractHelpviewNote", "DiagnosticInfo", true),
    (Kind::Warning, "AbstractHelpviewWarning", "DiagnosticWarn", true),
    (Kind::Deprecated, "AbstractHelpviewDeprecated", "DiagnosticError", true),
    (Kind::Url, "AbstractHelpviewUrl", "Underlined", false),
];

/// Where a URL goes, as an icon.
const SITES: [(&str, char); 6] = [
    ("github.com", '\u{f09b}'),
    ("gitlab.com", '\u{f296}'),
    ("neovim.io", '\u{e6ae}'),
    ("vim.org", '\u{e62b}'),
    ("wikipedia.org", '\u{f266}'),
    ("youtube.com", '\u{f16a}'),
];
const LINK_ICON: char = '\u{f0ac}';

/// A page as it was read, until it changes.
struct Page {
    tick: u64,
    rows: Rc<Vec<Row>>,
}

/// What is being drawn.
struct Window {
    rows: Rc<Vec<Row>>,
    /// Its columns.
    width: usize,
    config: Rc<Config>,
}

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(true) };
    static PAGES: RefCell<HashMap<Buffer, Page>> = RefCell::default();
    /// The highlight groups as [`define_groups`] left them.
    static DEFINED: RefCell<HashMap<String, Highlight>> = RefCell::default();
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

pub fn is_enabled() -> bool {
    ENABLED.get()
}

pub fn set_enabled(on: bool) -> Result<()> {
    ENABLED.set(on);
    Ok(vimscript::command("redraw!")?)
}

/// Forget a page that is gone.
pub fn forget(buf: Buffer) {
    PAGES.with(|p| p.borrow_mut().remove(&buf));
}

/// The highlight groups, in the colorscheme's colours. One the user has
/// defined is left alone.
pub fn define_groups() {
    let colors = |group: &str| highlight::get(group, true).unwrap_or_default();
    let light = option::get::<String>("background").is_ok_and(|b| b == "light");
    let normal = colors("Normal");
    let behind = normal.bg.unwrap_or(if light { 0xffffff } else { 0x101010 });
    let text = normal.fg.unwrap_or(if light { 0x202020 } else { 0xd0d0d0 });
    let set = |name: &str, hl: Highlight| {
        let now = highlight::get(name, false).unwrap_or_default();
        let ours = DEFINED.with_borrow(|d| d.get(name) == Some(&now));
        if (ours || now == Highlight::default()) && highlight::set(name, &hl).is_ok() {
            let now = highlight::get(name, false).unwrap_or_default();
            DEFINED.with_borrow_mut(|d| d.insert(name.to_string(), now));
        }
    };
    for (_, name, from, filled) in KINDS {
        let color = colors(from);
        let fg = color.fg.unwrap_or(text);
        let bg = filled.then(|| mix(fg, behind, 16));
        set(name, Highlight { fg: Some(fg), bg, underline: !filled, ..Default::default() });
    }
    let code = mix(text, behind, 6);
    let chapter = colors("Title").fg.unwrap_or(text);
    let section = colors("Function").fg.unwrap_or(text);
    let comment = colors("Comment").fg.unwrap_or(text);
    set(HL_CODE, Highlight { bg: Some(code), ..Default::default() });
    set(HL_LABEL, Highlight { bg: Some(code), ..Highlight::fg(comment) });
    set(HL_CHAPTER, Highlight { bold: true, ..Highlight::fg(chapter) });
    set(HL_SECTION, Highlight { bold: true, ..Highlight::fg(section) });
    set(HL_RULE, Highlight::fg(mix(chapter, behind, 50)));
    set(HL_URL_ICON, Highlight::fg(comment));
    set(HL_MODELINE, Highlight::fg(mix(comment, behind, 60)));
}

/// `percent` of `over`, the rest `under`.
fn mix(over: u32, under: u32, percent: u32) -> u32 {
    let channel = |shift: u32| {
        let (over, under) = ((over >> shift) & 0xff, (under >> shift) & 0xff);
        ((over * percent + under * (100 - percent)) / 100) << shift
    };
    channel(16) | channel(8) | channel(0)
}

pub fn attach(ns: Namespace) -> Result<()> {
    Ok(DecorationProvider::new()
        .on_start(|_| is_enabled())
        .on_win(|w| {
            let window = window(w).unwrap_or(None);
            let is_help = window.is_some();
            WINDOW.set(window);
            is_help
        })
        .on_range(move |r| {
            // A line that is gone meanwhile: there is nothing to draw.
            let _ = WINDOW.with_borrow(|w| w.as_ref().map_or(Ok(()), |w| draw(ns, w, r)));
        })
        .attach(ns)?)
}

/// `None` in what isn't a help page. One being written isn't either: its
/// markup is what is being worked on.
fn window(w: DrawWin) -> wl_nvim::Result<Option<Window>> {
    if w.buf.buftype()? != Buftype::Help || w.buf.option::<String>("filetype")? != "help" {
        return Ok(None);
    }
    let tick = w.buf.changedtick()?;
    let known = PAGES.with_borrow(|p| p.get(&w.buf).filter(|p| p.tick == tick).map(|p| p.rows.clone()));
    let rows = match known {
        Some(rows) => rows,
        None => {
            let rows = Rc::new(parse::parse(&w.buf.lines(..)?));
            PAGES.with_borrow_mut(|p| p.insert(w.buf, Page { tick, rows: rows.clone() }));
            rows
        },
    };
    Ok(Some(Window { rows, width: w.win.width()? as usize, config: Rc::new(config()) }))
}

fn draw(ns: Namespace, window: &Window, range: DrawRange) -> wl_nvim::Result<()> {
    let rows = range.rows();
    for (n, line) in (rows.start..).zip(range.buf.lines(rows.clone())?) {
        let Some(row) = window.rows.get(n) else { break };
        let pen = Pen { ns, buf: range.buf, row: n, line: &line, config: &window.config };
        pen.row(row, window)?;
    }
    Ok(())
}

/// Marks one line.
struct Pen<'a> {
    ns: Namespace,
    buf: Buffer,
    row: usize,
    line: &'a str,
    config: &'a Config,
}

impl Pen<'_> {
    fn row(&self, row: &Row, window: &Window) -> wl_nvim::Result<()> {
        match row {
            Row::Text(items) => self.items(items),
            Row::Rule { chapter } => {
                let rule = &self.config.rule;
                if rule.is_empty() {
                    return Ok(());
                }
                let hl = if *chapter { HL_CHAPTER } else { HL_RULE };
                self.virt_text(vec![Chunk::new(rule.repeat(window.width), Some(hl))], VirtTextPos::Overlay)
            },
            Row::Heading { chapter, items } => {
                let end = items.iter().find(|i| i.kind == Kind::Tag).map_or(self.line.len(), |i| i.at.start);
                self.highlight(0..end, if *chapter { HL_CHAPTER } else { HL_SECTION }, PRIORITY)?;
                self.items(items)
            },
            Row::Open { mark, language, items } => {
                self.items(items)?;
                self.conceal(mark.clone(), None, None)?;
                match language {
                    Some(language) if self.config.code_label => self.label(language),
                    _ => Ok(()),
                }
            },
            Row::Block => self.mark(
                0,
                Extmark {
                    end_row: Some(self.row + 1),
                    end_col: Some(0),
                    hl_group: Some(HL_CODE.into()),
                    hl_eol: true,
                    // The code keeps its own colours.
                    priority: Some(PRIORITY - 20),
                    ..Default::default()
                },
            ),
            Row::Close(items) => {
                self.conceal(0..1, Some(' '), None)?;
                self.items(items)
            },
            Row::Modeline => self.highlight(0..self.line.len(), HL_MODELINE, PRIORITY),
        }
    }

    fn items(&self, items: &[Item]) -> wl_nvim::Result<()> {
        for Item { kind, at } in items {
            let Some((_, group, ..)) = KINDS.iter().find(|(k, ..)| k == kind) else { continue };
            self.highlight(at.clone(), group, PRIORITY)?;
            if kind.is_wrapped() && *kind != Kind::Argument {
                // Blank, not gone: columns stay where they were lined up.
                self.conceal(at.start..at.start + 1, Some(' '), Some(group))?;
                self.conceal(at.end - 1..at.end, Some(' '), Some(group))?;
            }
            if *kind == Kind::Url && self.config.short_urls {
                self.url(at.clone())?;
            }
        }
        Ok(())
    }

    /// An icon in place of `https://`.
    fn url(&self, at: Range<usize>) -> wl_nvim::Result<()> {
        let Some((scheme, rest)) = self.line[at.clone()].split_once("://") else { return Ok(()) };
        let host = rest.split('/').next().unwrap_or_default();
        let is = |site: &str| host == site || host.strip_suffix(site).is_some_and(|h| h.ends_with('.'));
        let icon = SITES.iter().find(|(site, _)| is(site)).map_or(LINK_ICON, |(_, icon)| *icon);
        let end = at.start + scheme.len() + "://".len();
        self.conceal(at.start..end - 1, Some(icon), Some(HL_URL_ICON))?;
        self.conceal(end - 1..end, Some(' '), None)
    }

    /// The language of the block that starts here, at the window's edge.
    fn label(&self, language: &str) -> wl_nvim::Result<()> {
        let mut chunks = vec![Chunk::new(" ", Some(HL_LABEL))];
        if let Some(icon) = icons::filetype(language) {
            chunks.push(Chunk::new(format!("{} ", icon.glyph), Some(HL_LABEL)));
        }
        chunks.push(Chunk::new(format!("{language} "), Some(HL_LABEL)));
        // Neovim runs these.
        if matches!(language, "lua" | "vim") {
            chunks.push(Chunk::new("· g== runs it ", Some(HL_LABEL)));
        }
        self.virt_text(chunks, VirtTextPos::RightAlign)
    }

    fn highlight(&self, at: Range<usize>, group: &str, priority: u32) -> wl_nvim::Result<()> {
        self.mark(
            at.start,
            Extmark {
                end_row: Some(self.row),
                end_col: Some(at.end),
                hl_group: Some(group.into()),
                priority: Some(priority),
                ..Default::default()
            },
        )
    }

    /// Show `with`, in `group`, in place of what is there.
    fn conceal(&self, at: Range<usize>, with: Option<char>, group: Option<&str>) -> wl_nvim::Result<()> {
        self.mark(
            at.start,
            Extmark {
                end_row: Some(self.row),
                end_col: Some(at.end),
                hl_group: group.map(Into::into),
                conceal: Some(with),
                priority: Some(PRIORITY + 1),
                ..Default::default()
            },
        )
    }

    fn virt_text(&self, virt_text: Vec<Chunk>, virt_text_pos: VirtTextPos) -> wl_nvim::Result<()> {
        self.mark(
            0,
            Extmark {
                virt_text,
                virt_text_pos,
                hl_mode: Some(HlMode::Combine),
                priority: Some(PRIORITY),
                ..Default::default()
            },
        )
    }

    fn mark(&self, col: usize, mark: Extmark) -> wl_nvim::Result<()> {
        // Past the end: a block may be the last line.
        self.buf
            .set_extmark(self.ns, self.row, col, &Extmark { ephemeral: true, lenient: true, ..mark })
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::mix;

    #[test]
    fn colours_mix() {
        assert_eq!(mix(0xffffff, 0, 100), 0xffffff);
        assert_eq!(mix(0xff0000, 0x0000ff, 50), 0x7f007f);
    }
}
