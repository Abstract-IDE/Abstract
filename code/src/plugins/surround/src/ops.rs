//! The operators. Each key sets one and types the `g@` that runs it, so
//! Neovim repeats it: what was answered the first time is kept in it.

use std::cell::{Cell, RefCell};
use std::ops::Range;

use wl_nvim::extmark::{Extmark, Namespace};
use wl_nvim::{Buffer, Dict, MotionKind, Window, editor, operator, vimscript};
use wp_ui::{Error, Result};

use crate::ask;
use crate::change::{self, Delims};
use crate::config::{Config, MoveCursor};
use crate::find::{self, Pair, Target};
use crate::setup::{config, report};
use crate::tags;
use crate::text::{Edit, Indent, Text, moved};

pub const HIGHLIGHT: &str = "AbstractSurround";

/// Above syntax and semantic tokens (`vim.hl.priorities.user`).
const PRIORITY: u32 = 200;

/// How far around the cursor a pair is looked for, in lines.
const REACH: usize = 5000;

/// What [`Add`] goes around.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Around {
    Motion,
    /// The line, its indentation left out.
    Line,
    Selection,
}

/// Type keys as if they came next, unmapped.
fn type_next(keys: &str) {
    editor::feed(keys, "in");
}

fn count() -> usize {
    editor::vvar::<i64>("count1").map_or(1, |n| n.clamp(1, 100) as usize)
}

/// Refuse before asking anything.
fn modifiable() -> Result<()> {
    if Buffer::current().option::<bool>("modifiable")? { Ok(()) } else { Err(Error::invalid("not modifiable")) }
}

/// The operator that goes on: over the character under the cursor, or the
/// line where there is none. The motion doesn't matter.
fn here() -> Result<&'static str> {
    let empty = vimscript::call::<i64>("col", ("$",))? <= 1;
    Ok(if empty { "g@_" } else { "g@l" })
}

pub fn add(around: Around, block: bool) -> Result<()> {
    modifiable()?;
    let op = Add {
        around,
        block,
        count: count(),
        // `$` in a blockwise selection.
        to_end: around == Around::Selection && {
            // `{ buf, lnum, col, off, curswant }`
            let at: Vec<i64> = vimscript::call("getcurpos", ())?;
            at.get(4).is_some_and(|&c| c >= i64::from(i32::MAX))
        },
        cursor: Cell::new(Some(Window::current().cursor()?)),
        delims: RefCell::default(),
    };
    operator::set(move |kind| report(op.run(kind)))?;
    type_next(if around == Around::Line { "g@_" } else { "g@" });
    Ok(())
}

pub fn delete() -> Result<()> {
    modifiable()?;
    let (count, targets) = (count(), RefCell::new(None));
    operator::set(move |_| report(run_delete(count, &targets)))?;
    type_next(here()?);
    Ok(())
}

pub fn change(block: bool) -> Result<()> {
    modifiable()?;
    let op = Change { block, count: count(), with: RefCell::default() };
    operator::set(move |_| report(op.run()))?;
    type_next(here()?);
    Ok(())
}

/// At the cursor, which ends up between. Typed, so that it is part of the
/// insert — on lines of their own, edited in.
pub fn insert(block: bool) -> Result<()> {
    modifiable()?;
    let count = count();
    let Some(d) = ask::character().and_then(|c| ask::delims(c, &config())) else { return Ok(()) };
    let d = d.repeat(count);
    if !block {
        let text = format!("{}{}", d.left, d.right).replace('<', "<lt>");
        type_next(&(text + &"<C-g>U<Left>".repeat(d.right.chars().count())));
        return Ok(());
    }
    let window = Loaded::new()?;
    let at = window.text.cursor;
    let edits = change::block(&window.text, at..at, at..at, &d, window.indent);
    // All of it is one edit: the cursor goes to the end of the middle line.
    let into = edits[0].text.rfind('\n').unwrap_or(0);
    window.apply(&edits)?;
    window.set_cursor(at + into, &edits)
}

/// What a `>` typed in insert mode types: also what closes the tag it ends.
/// Typed, so that it is part of the insert.
pub fn close_tag() -> String {
    // `<C-]>`: a mapped character doesn't expand an abbreviation by itself.
    const KEY: &str = "<C-]>>";
    let close = || {
        let filetype: String = Buffer::current().option("filetype").ok()?;
        // Not in Replace mode: it would overwrite the text.
        if !editor::mode().starts_with('i') || !config().close_tags.contains(&filetype) {
            return None;
        }
        tags::closing(&Loaded::new().ok()?.text, &filetype)
    };
    match close() {
        Some(tag) => format!("{KEY}{}{}", tag.replace('<', "<lt>"), "<C-g>U<Left>".repeat(tag.chars().count())),
        None => KEY.into(),
    }
}

/// The lines around the cursor.
pub struct Loaded {
    pub buf: Buffer,
    /// The row the text starts at.
    row: usize,
    pub text: Text,
    indent: Indent,
}

impl Loaded {
    pub fn new() -> Result<Self> {
        let cursor = Window::current().cursor()?;
        Self::reaching(cursor, cursor.0 - 1, cursor.0 - 1)
    }

    /// With the rows `first` to `last` in it.
    fn reaching((row, col): (usize, usize), first: usize, last: usize) -> Result<Self> {
        let buf = Buffer::current();
        let from = first.min(row - 1).saturating_sub(REACH);
        let lines = buf.lines(from..last.max(row - 1) + REACH + 1)?;
        let shift = vimscript::call::<i64>("shiftwidth", ())?.max(1) as usize;
        let indent =
            Indent { shift, tabstop: buf.option::<i64>("tabstop")?.max(1) as usize, spaces: buf.option("expandtab")? };
        let mut this = Self { buf, row: from, text: Text { s: lines.join("\n"), cursor: 0 }, indent };
        this.text.cursor = this.offset(row - 1, col);
        Ok(this)
    }

    /// `(row, col)`, 0-based, as an offset; past the line's end, its end.
    pub fn offset(&self, row: usize, col: usize) -> usize {
        let s = &self.text.s;
        let start = match row - self.row {
            0 => 0,
            n => s.match_indices('\n').nth(n - 1).map_or(s.len(), |(i, _)| i + 1),
        };
        let mut at = (start + col).min(self.text.line_end(start));
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        at
    }

    /// An offset as `(row, col)`, 0-based.
    pub fn position(&self, at: usize) -> (usize, usize) {
        let row = self.text.s[..at].bytes().filter(|&b| b == b'\n').count();
        (self.row + row, at - self.text.line_start(at))
    }

    pub fn apply(&self, edits: &[Edit]) -> Result<()> {
        // From the last one, for the positions of the others to hold.
        for e in edits.iter().rev().filter(|e| !(e.range.is_empty() && e.text.is_empty())) {
            self.buf.set_text(self.position(e.range.start), self.position(e.range.end), e.text.split('\n'))?;
        }
        Ok(())
    }

    /// Put the cursor at `at` of the text once `edits` are made.
    fn set_cursor(&self, at: usize, edits: &[Edit]) -> Result<()> {
        let mut s = self.text.s.clone();
        for e in edits.iter().rev() {
            s.replace_range(e.range.clone(), &e.text);
        }
        let mut at = at.min(s.len());
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        let row = self.row + s[..at].matches('\n').count();
        let mut col = at - s[..at].rfind('\n').map_or(0, |i| i + 1);
        let line = self.buf.line(row)?.unwrap_or_default();
        // A line of what was between: its text, not its indentation.
        if editor::mode().starts_with('n') {
            col = col.max(line.len() - line.trim_start().len());
        }
        Ok(Window::current().set_cursor(row + 1, col.min(line.len()))?)
    }

    /// Make the edits, and move the cursor as configured: to what is at
    /// `begin` now, or with the text it is on.
    fn finish(&self, edits: &[Edit], begin: usize, config: &Config) -> Result<()> {
        self.apply(edits)?;
        self.set_cursor(
            match config.move_cursor {
                MoveCursor::Begin => begin,
                MoveCursor::Stay => moved(edits, self.text.cursor),
            },
            edits,
        )
    }

    /// Highlight `ranges` until the answer is dropped.
    fn highlight(&self, ranges: &[Range<usize>], config: &Config) -> Marks {
        let marks = Marks { buf: self.buf, ns: Namespace::create("abstract_surround") };
        for r in ranges.iter().filter(|r| config.highlight && !r.is_empty()) {
            let ((row, col), (end_row, end_col)) = (self.position(r.start), self.position(r.end));
            let mark = Extmark {
                end_row: Some(end_row),
                end_col: Some(end_col),
                hl_group: Some(HIGHLIGHT.into()),
                priority: Some(PRIORITY),
                ..Default::default()
            };
            // Decoration: without it, the question is still asked.
            let _ = self.buf.set_extmark(marks.ns, row, col, &mark);
        }
        marks
    }
}

struct Marks {
    buf: Buffer,
    ns: Namespace,
}

impl Drop for Marks {
    fn drop(&mut self) {
        let _ = self.buf.clear_namespace(self.ns, ..);
    }
}

struct Add {
    around: Around,
    block: bool,
    count: usize,
    to_end: bool,
    /// Where it was before the motion, the first time.
    cursor: Cell<Option<(usize, usize)>>,
    /// Once answered.
    delims: RefCell<Option<Delims>>,
}

impl Add {
    fn run(&self, kind: MotionKind) -> Result<()> {
        let config = config();
        let cursor = match self.cursor.take() {
            Some(cursor) => cursor,
            None => Window::current().cursor()?,
        };
        let buf = Buffer::current();
        let (first, last) = (buf.mark('[')?, buf.mark(']')?);
        if first.0 == 0 || last.0 == 0 {
            return Ok(());
        }
        let window = Loaded::reaching(cursor, first.0 - 1, last.0 - 1)?;
        let ranges = match kind {
            MotionKind::Block => self.columns(&window)?,
            _ => vec![self.range(&window, kind, first, last)],
        };

        let known = self.delims.borrow().clone();
        let delims = match known {
            Some(d) => d,
            None => {
                let _marks = window.highlight(&ranges, &config);
                let Some(d) = ask::character().and_then(|c| ask::delims(c, &config)) else {
                    Window::current().set_cursor(cursor.0, cursor.1)?;
                    return Ok(());
                };
                self.delims.replace(Some(d.clone()));
                d
            },
        }
        .repeat(self.count);

        // A selection of lines is a block already.
        let block = self.block || (self.around == Around::Selection && kind == MotionKind::Line);
        let edits: Vec<Edit> = match &ranges[..] {
            [r] if block && kind != MotionKind::Block => {
                change::block(&window.text, r.clone(), r.clone(), &delims, window.indent)
            },
            _ => ranges.iter().flat_map(|r| change::wrap(r.clone(), &delims)).collect(),
        };
        window.finish(&edits, ranges.first().map_or(window.text.cursor, |r| r.start), &config)
    }

    fn range(&self, w: &Loaded, kind: MotionKind, first: (usize, usize), last: (usize, usize)) -> Range<usize> {
        let (mut start, mut end) = (w.offset(first.0 - 1, first.1), w.offset(last.0 - 1, last.1));
        if kind == MotionKind::Line {
            (start, end) = (w.text.line_start(start), w.text.line_end(end));
        } else {
            // `']` is on the last character, not after it.
            end += w.text.s[end..].chars().next().filter(|&c| c != '\n').map_or(0, char::len_utf8);
        }
        let range = start..end.max(start);
        // `ysaw`: the blanks stay out. A selection is taken as it is.
        let exact = self.around == Around::Selection && kind == MotionKind::Char;
        if exact { range } else { w.text.trim(range) }
    }

    /// The part of each line in a blockwise motion.
    fn columns(&self, w: &Loaded) -> Result<Vec<Range<usize>>> {
        let position = |mark: &str| vimscript::call::<Vec<i64>>("getpos", (mark,));
        let mut opts = Dict::new();
        opts.insert("type", "\u{16}");
        opts.insert("exclusive", false);
        // Each: {{buf, lnum, col, off}, {buf, lnum, col, off}}, 1-based; the
        // columns are 0 on a line that is too short.
        let regions: Vec<Vec<Vec<i64>>> = vimscript::call("getregionpos", (position("'[")?, position("']")?, opts))?;
        let mut ranges = Vec::new();
        for region in &regions {
            let [from, to] = &region[..] else { continue };
            let (Some(&row), Some(&c1), Some(&c2)) = (from.get(1), from.get(2), to.get(2)) else { continue };
            if c1 < 1 || c2 < 1 {
                continue;
            }
            let row = row as usize - 1;
            let start = w.offset(row, c1 as usize - 1);
            let end = if self.to_end { w.text.line_end(start) } else { w.offset(row, c2 as usize) };
            ranges.push(start..end.max(start));
        }
        Ok(ranges)
    }
}

/// Nothing to change: said without stopping anything.
fn not_found() -> Result<()> {
    Ok(editor::echo([("No such surround here", Some("WarningMsg"))], false)?)
}

fn run_delete(count: usize, known: &RefCell<Option<Vec<Target>>>) -> Result<()> {
    let config = config();
    if known.borrow().is_none() {
        let Some(targets) = ask::character().and_then(|c| ask::targets(c, &config)) else { return Ok(()) };
        known.replace(Some(targets));
    }
    let targets = known.borrow().clone().unwrap_or_default();
    for n in 0..count {
        let w = Loaded::new()?;
        let Some(Pair { open, close }) = find::nearest(&w.text, &targets) else {
            return if n == 0 { not_found() } else { Ok(()) };
        };
        let begin = open.start;
        let edits = change::delete(&w.text, open, close, w.indent);
        // The blanks before it may have gone too.
        w.finish(&edits, begin.min(edits[0].range.start), &config)?;
    }
    Ok(())
}

/// What [`Change`] puts in place of what.
#[derive(Clone)]
struct With {
    targets: Vec<Target>,
    delims: Delims,
}

struct Change {
    block: bool,
    count: usize,
    /// Once answered.
    with: RefCell<Option<With>>,
}

impl Change {
    fn run(&self) -> Result<()> {
        let config = config();
        if self.with.borrow().is_none() {
            let Some(with) = self.ask(&config)? else { return Ok(()) };
            self.with.replace(Some(with));
        }
        let Some(With { targets, delims }) = self.with.borrow().clone() else { return Ok(()) };
        for n in 0..self.count {
            let w = Loaded::new()?;
            let Some(Pair { open, close }) = find::nearest(&w.text, &targets) else {
                return if n == 0 { not_found() } else { Ok(()) };
            };
            let begin = open.start;
            let edits = if self.block && !change::is_block(&w.text, &open, &close) {
                let inner = w.text.trim(open.end..close.start);
                change::block(&w.text, open.start..close.end, inner, &delims, w.indent)
            } else {
                change::replace(&w.text, open, close, &delims)
            };
            w.finish(&edits, begin, &config)?;
        }
        Ok(())
    }

    /// Which one, and what to put there, with the one it is highlighted. A
    /// tag and a call are asked their new name at once.
    fn ask(&self, config: &Config) -> Result<Option<With>> {
        let w = Loaded::new()?;
        let Some(c) = ask::character() else { return Ok(None) };
        let own = config.surrounds.contains_key(&c) || config.aliases.contains_key(&c);
        let Some(targets) = (match c {
            'f' if !own => Some(vec![Target::CallName]),
            't' if !own => Some(vec![Target::TagName]),
            c => ask::targets(c, config),
        }) else {
            return Ok(None);
        };
        let pair = find::nearest(&w.text, &targets);
        let _marks = pair.as_ref().map(|p| w.highlight(&[p.open.clone(), p.close.clone()], config));
        let with = |targets, delims| Ok(Some(With { targets, delims }));
        match (c, pair) {
            // Its name is asked on a line: nothing to ask it for.
            ('f' | 't' | 'T', None) if !own => not_found().map(|()| None),
            ('f', _) if !own => match ask::function() {
                Some(name) => with(targets, Delims::new(name, "")),
                None => Ok(None),
            },
            ('t' | 'T', _) if !own => match ask::tag() {
                // Only a name: the attributes stay.
                Some(name) if c == 't' && !name.contains(char::is_whitespace) => {
                    with(targets, Delims::new(&*name, &*name))
                },
                Some(tag) => with(vec![Target::Tag], ask::tag_delims(&tag)),
                None => Ok(None),
            },
            // Asked even when there is no pair: the answer, typed ahead,
            // isn't a command.
            _ => match ask::character().and_then(|c| ask::delims(c, config)) {
                Some(d) => with(targets, d),
                None => Ok(None),
            },
        }
    }
}
