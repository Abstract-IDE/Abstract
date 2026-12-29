//! What the lists are of, and where it comes from.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{Table, Value};
use wl_nvim::lua::{self, vim_fn};
use wl_nvim::{Buffer, Window, vimscript};
use wp_ui::text::{Line, Span};
use wp_ui::theme::groups;
use wp_ui::{Result, icons};
use wp_winbar::{Kind, Symbol};

use crate::calls::{self, Call};
use crate::place::Place;
use crate::setup::config;
use crate::stack::Stack;
use crate::tree::Node;

/// A list there can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum List {
    /// The diagnostics of all buffers.
    Diagnostics,
    /// Those of the current one.
    BufferDiagnostics,
    /// What the current buffer defines.
    Symbols,
    /// The definitions, references, … of what the cursor is on.
    Lsp,
    Quickfix,
    /// The location list of the current window.
    Location,
}

impl List {
    pub const ALL: [List; 6] =
        [List::Diagnostics, List::BufferDiagnostics, List::Symbols, List::Lsp, List::Quickfix, List::Location];

    /// Its name in the command and in Lua.
    pub fn name(self) -> &'static str {
        match self {
            List::Diagnostics => "diagnostics",
            List::BufferDiagnostics => "buffer_diagnostics",
            List::Symbols => "symbols",
            List::Lsp => "lsp",
            List::Quickfix => "quickfix",
            List::Location => "location",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            List::Diagnostics => "Diagnostics",
            List::BufferDiagnostics => "Buffer diagnostics",
            List::Symbols => "Symbols",
            List::Lsp => "LSP",
            List::Quickfix => "Quickfix",
            List::Location => "Location list",
        }
    }

    /// What to say when there is nothing in it.
    pub fn nothing(self) -> &'static str {
        match self {
            List::Diagnostics => "No diagnostics",
            List::BufferDiagnostics => "No diagnostics in this buffer",
            List::Symbols => "No symbols in this buffer",
            List::Lsp => "The language server knows of no places for this",
            List::Quickfix => "The quickfix list is empty",
            List::Location => "The location list is empty",
        }
    }

    /// Whether it is beside the code, to go along with it; the others are
    /// below, to work through.
    pub fn beside(self) -> bool {
        matches!(self, List::Symbols | List::Lsp)
    }
}

/// What can be gone to.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub place: Place,
    /// From 1, an error, to 4, a hint.
    pub severity: Option<u8>,
    /// All of it, when `place` is only its name: the rows and columns, both
    /// from 0.
    pub span: Option<((usize, usize), (usize, usize))>,
    /// Its number in the quickfix list.
    pub nr: Option<usize>,
}

impl Item {
    fn new(place: Place) -> Self {
        Self { place, severity: None, span: None, nr: None }
    }
}

type Nodes = Vec<Node<Item>>;

/// Find what is in `list`, as seen from the window `main`, then `done`: at
/// once, except for the language server's, which may also come in parts.
pub fn find(list: List, main: Window, done: Rc<dyn Fn(Nodes)>) -> Result<()> {
    let nodes = match list {
        List::Diagnostics => diagnostics(None)?,
        List::BufferDiagnostics => diagnostics(Some(main.buffer()?))?,
        List::Symbols => symbols(main.buffer()?)?,
        List::Quickfix => entries(Stack::Quickfix)?,
        List::Location => entries(Stack::Location(main))?,
        List::Lsp => return lsp(main, done),
    };
    done(nodes);
    Ok(())
}

fn position(row: usize, col: usize) -> Span {
    Span::hl(format!("  {row}:{}", col + 1), groups::MUTED)
}

/// A file, with `children` in it.
fn file_node(file: &str, children: Nodes) -> Node<Item> {
    let shown: String = vimscript::call("fnamemodify", (file, ":~:.")).unwrap_or_else(|_| file.into());
    let (dir, name) = shown.rsplit_once('/').unwrap_or(("", &shown));
    let name = if name.is_empty() { "[No Name]" } else { name };
    let (icon, hl) = icons::file(name).unwrap_or_default();
    let mut line = Line::from_spans([Span::hl(format!("{icon} "), hl), Span::hl(name, groups::HEADER)]);
    if !dir.is_empty() {
        line = line.push(Span::hl(format!(" {dir}"), groups::MUTED));
    }
    Node::group(file, line, children)
}

/// The files the items are in, each with its own, in the order given.
fn by_file(items: Vec<(Item, Vec<Line>)>) -> Nodes {
    let mut files: Vec<(String, Nodes)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (item, lines) in items {
        let file = item.place.file.clone();
        // Not its row: that changes while you type above.
        let key = lines.first().map(|l| l.spans.iter().take(2).map(|s| s.text.as_str()).collect::<String>());
        let node = Node::new(key.unwrap_or_default(), lines, Some(item));
        let i = *at.entry(file.clone()).or_insert_with(|| {
            files.push((file, Vec::new()));
            files.len() - 1
        });
        files[i].1.push(node);
    }
    files.into_iter().map(|(file, children)| file_node(&file, children)).collect()
}

// ---- Diagnostics ------------------------------------------------------------

/// The groups of the severities.
pub const SEVERITIES: [&str; 4] =
    ["DiagnosticSignError", "DiagnosticSignWarn", "DiagnosticSignInfo", "DiagnosticSignHint"];

/// Their icons, when the signs have none.
const ICONS: [&str; 4] = ["\u{f057}", "\u{f071}", "\u{f449}", "\u{f0eb}"];

/// Their icons: the signs' (`vim.diagnostic.config()`).
pub fn severity_icons() -> [String; 4] {
    let configured = || -> Result<Vec<Option<String>>> {
        let config: Table = vim_fn("diagnostic.config")?.call(())?;
        let text: Table = config.get::<Table>("signs")?.get("text")?;
        Ok((1..=4).map(|i| text.get::<Option<String>>(i).ok().flatten()).collect())
    };
    let icons = configured().unwrap_or_default();
    let icon = |i: usize| {
        let given = icons.get(i).cloned().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        given.unwrap_or_else(|| ICONS[i].into())
    };
    std::array::from_fn(icon)
}

/// Its icon and its text.
fn message(severity: Option<u8>, text: &str, icons: &[String; 4]) -> Vec<Line> {
    let i = severity.map(|s| usize::from(s.clamp(1, 4)) - 1);
    let mut lines = text.trim_end().lines().map(|l| l.replace('\t', "    "));
    let mut first = Line::empty();
    if let Some(i) = i {
        first = first.push(Span::hl(format!("{} ", icons[i]), SEVERITIES[i]));
    }
    let mut out = vec![first.push(Span::raw(lines.next().unwrap_or_default().trim_start()))];
    let before = if i.is_some() { "  " } else { "" };
    out.extend(lines.filter(|l| !l.trim().is_empty()).map(|l| Line::raw(format!("{before}{l}"))));
    out
}

fn diagnostics(buf: Option<Buffer>) -> Result<Nodes> {
    let list: Table = vim_fn("diagnostic.get")?.call(buf.map(|b| b.id()))?;
    let icons = severity_icons();
    let mut names: HashMap<i64, String> = HashMap::new();
    let mut found = Vec::with_capacity(list.raw_len());
    for d in list.sequence_values::<Table>() {
        let d = d?;
        let number = |key: &str| d.get::<Option<i64>>(key).ok().flatten().map(|n| n.max(0) as usize);
        let id: i64 = d.get("bufnr")?;
        let buf = Buffer::from_id(id);
        if !buf.is_valid() {
            continue;
        }
        let file = names.entry(id).or_insert_with(|| buf.name().unwrap_or_default()).clone();
        let severity = number("severity").unwrap_or(1).clamp(1, 4) as u8;
        let (row, col) = (number("lnum").unwrap_or(0) + 1, number("col").unwrap_or(0));
        let end = number("end_lnum").map(|end| (end + 1, number("end_col").unwrap_or(col)));
        let text = d.get::<Option<String>>("message")?.unwrap_or_default();
        let mut lines = message(Some(severity), &text, &icons);
        let code = match d.get::<Value>("code")? {
            Value::String(s) => Some(s.to_string_lossy()),
            Value::Integer(n) => Some(n.to_string()),
            _ => None,
        };
        let source = d.get::<Option<String>>("source")?.map(|s| s.trim_end_matches('.').to_string());
        let from = match (source, code) {
            (Some(source), Some(code)) => format!("  {source}({code})"),
            (source, code) => source.or(code).map(|s| format!("  {s}")).unwrap_or_default(),
        };
        lines[0].spans.extend([Span::hl(from, groups::MUTED), position(row, col)]);
        let place = Place { file, buf: Some(buf), row, col, end, encoding: None };
        found.push((Item { severity: Some(severity), ..Item::new(place) }, lines));
    }
    // The worst first, and the files that have it.
    found.sort_by(|(a, _), (b, _)| {
        let by = |i: &Item| (i.severity, i.place.row, i.place.col);
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.place.file.cmp(&b.place.file))
            .then_with(|| by(a).cmp(&by(b)))
    });
    Ok(by_file(found))
}

// ---- The quickfix and location lists ----------------------------------------

fn entries(stack: Stack) -> Result<Nodes> {
    let icons = severity_icons();
    let mut found = Vec::new();
    // Texts between the places: what a compiler said that isn't one.
    let mut other: Nodes = Vec::new();
    for (i, entry) in stack.entries()?.into_iter().enumerate() {
        let mut lines = message(entry.severity, &entry.text, &icons);
        match entry.place {
            Some(place) => {
                lines[0].spans.push(position(place.row, place.col));
                let item = Item { severity: entry.severity, nr: Some(i + 1), ..Item::new(place) };
                found.push((item, lines));
            },
            None if entry.text.trim().is_empty() => {},
            None => other.push(Node::new(entry.text, lines, None)),
        }
    }
    let mut nodes = by_file(found);
    // Alone they are no list of places.
    if !nodes.is_empty() {
        nodes.extend(other);
    }
    Ok(nodes)
}

// ---- Symbols ----------------------------------------------------------------

/// LSP's symbol kinds, in its order.
const KINDS: [&str; 26] = [
    "File",
    "Module",
    "Namespace",
    "Package",
    "Class",
    "Method",
    "Property",
    "Field",
    "Constructor",
    "Enum",
    "Interface",
    "Function",
    "Variable",
    "Constant",
    "String",
    "Number",
    "Boolean",
    "Array",
    "Object",
    "Key",
    "Null",
    "EnumMember",
    "Struct",
    "Event",
    "Operator",
    "TypeParameter",
];

fn symbols(buf: Buffer) -> Result<Nodes> {
    let tree = wp_winbar::symbols(buf)?;
    let file = buf.name()?;
    let mut wanted = config().symbol_kinds;
    if buf.filetype()? == "lua" {
        // lua-language-server's: every `if`, and every table.
        wanted.retain(|k| k != "Package" && k != "Object");
    }
    let is_wanted = |kind: Kind| match kind {
        Kind::Heading => true,
        Kind::Lsp(n) => KINDS.get(usize::from(n).wrapping_sub(1)).is_some_and(|name| wanted.iter().any(|w| w == name)),
    };
    Ok(symbol_nodes(&tree.symbols, &is_wanted, &|s| Place {
        file: file.clone(),
        buf: Some(buf),
        row: s.at.0 + 1,
        col: s.at.1,
        end: None,
        encoding: Some(tree.encoding.clone()),
    }))
}

/// The wanted ones; those in another one take its place.
fn symbol_nodes(symbols: &[Symbol], wanted: &dyn Fn(Kind) -> bool, place: &dyn Fn(&Symbol) -> Place) -> Nodes {
    let mut out = Vec::new();
    for symbol in symbols {
        let children = symbol_nodes(&symbol.children, wanted, place);
        if !wanted(symbol.kind) {
            out.extend(children);
            continue;
        }
        let (icon, hl) = symbol.kind.look();
        let name = symbol.name.replace(['\n', '\r'], " ");
        let line = Line::from_spans([Span::hl(format!("{icon} "), hl), Span::raw(name.clone())]);
        let item = Item { span: Some((symbol.start, symbol.end)), ..Item::new(place(symbol)) };
        out.push(Node { children, ..Node::new(name, vec![line], Some(item)) });
    }
    out
}

// ---- The language server's places -------------------------------------------

/// How long all answers are waited for; then what there is, is shown.
const WAIT_MS: u64 = 700;

struct Answers {
    parts: RefCell<Vec<Option<Nodes>>>,
    waited: Cell<bool>,
    done: Rc<dyn Fn(Nodes)>,
}

impl Answers {
    fn add(&self, i: usize, title: &str, files: Nodes) {
        let line = Line::from_spans([Span::hl(title, groups::TITLE)]);
        let section = if files.is_empty() { Vec::new() } else { vec![Node::group(title, line, files)] };
        self.parts.borrow_mut()[i] = Some(section);
        self.tell();
    }

    fn tell(&self) {
        let parts = self.parts.borrow().clone();
        if parts.iter().all(Option::is_some) || self.waited.get() {
            (self.done)(parts.into_iter().flatten().flatten().collect());
        }
    }
}

fn lsp(main: Window, done: Rc<dyn Fn(Nodes)>) -> Result<()> {
    use wp_peek::Kind as Ask;
    let asked = [
        (Ask::Definition, "Definitions"),
        (Ask::References, "References"),
        (Ask::Implementation, "Implementations"),
        (Ask::TypeDefinition, "Type definitions"),
        (Ask::Declaration, "Declarations"),
    ];
    let calls = [(true, "Called by"), (false, "Calls")];
    let answers =
        Rc::new(Answers { parts: RefCell::new(vec![None; asked.len() + calls.len()]), waited: Cell::new(false), done });
    for (i, (kind, title)) in asked.into_iter().enumerate() {
        let to = answers.clone();
        if !wp_peek::places(main, kind, move |places| to.add(i, title, by_file(found_places(places))))? {
            answers.add(i, title, Vec::new());
        }
    }
    for (i, (incoming, title)) in calls.into_iter().enumerate() {
        let to = answers.clone();
        let i = asked.len() + i;
        calls::ask(main, incoming, move |calls| to.add(i, title, by_file(found_calls(calls))))?;
    }
    let late = answers.clone();
    lua::defer(WAIT_MS, move || {
        if late.parts.borrow().iter().any(Option::is_none) {
            late.waited.set(true);
            late.tell();
        }
    })?;
    Ok(())
}

fn found_places(places: Vec<wp_peek::Place>) -> Vec<(Item, Vec<Line>)> {
    let one = |p: wp_peek::Place| {
        let line = Line::from_spans([Span::raw(p.text), position(p.row, p.col)]);
        let place = Place { file: p.file, buf: None, row: p.row, col: p.col, end: Some(p.end), encoding: None };
        (Item::new(place), vec![line])
    };
    places.into_iter().map(one).collect()
}

fn found_calls(calls: Vec<Call>) -> Vec<(Item, Vec<Line>)> {
    let one = |c: Call| {
        let (icon, hl) = c.kind.look();
        let at = position(c.place.row, c.place.col);
        (Item::new(c.place), vec![Line::from_spans([Span::hl(format!("{icon} "), hl), Span::raw(c.name), at])])
    };
    calls.into_iter().map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(name: &str, kind: u8, children: Vec<Symbol>) -> Symbol {
        Symbol { name: name.into(), kind: Kind::Lsp(kind), start: (0, 0), end: (9, 0), at: (0, 0), children }
    }

    #[test]
    fn what_is_in_an_unwanted_symbol_takes_its_place() {
        let tree = [symbol("M", 2, vec![symbol("x", 13, vec![symbol("f", 12, vec![])]), symbol("g", 12, vec![])])];
        let place = |_: &Symbol| Place { file: "f".into(), buf: None, row: 1, col: 0, end: None, encoding: None };
        let nodes = symbol_nodes(&tree, &|k| k != Kind::Lsp(13), &place);
        let keys: Vec<&str> = nodes[0].children.iter().map(|n| n.key.as_str()).collect();
        assert_eq!((nodes[0].key.as_str(), keys), ("M", vec!["f", "g"]));
    }

    #[test]
    fn messages_of_more_lines() {
        let icons = ["E", "W", "I", "H"].map(String::from);
        let text = |lines: Vec<Line>| lines.iter().map(Line::text).collect::<Vec<_>>();
        assert_eq!(text(message(Some(1), "  a\n\n\tb\n", &icons)), ["E a", "      b"]);
        assert_eq!(text(message(None, "", &icons)), [""]);
    }
}
