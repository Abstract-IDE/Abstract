//! The preview: what a result shows — a file, a buffer, a line — loaded into
//! an ab-nui `CodeView` (a real buffer, so it gets syntax highlighting).
//!
//! Text is loaded a window at a time, never whole: the lines up to the last
//! one in view plus [`MARGIN`], then a page more whenever scrolling (the
//! wheel, `<C-d>`, a grep match further down) nears the end of what is
//! loaded. A file of any size previews at once, and moving through results
//! reads a screenful of each. Lines longer than [`MAX_LINE_BYTES`] are cut,
//! and one load reads at most [`READ_BUDGET`] bytes, so a minified file
//! that is one endless line can't stall it either.
//!
//! Media (images, videos, PDFs) decode on a background thread once the
//! selection rests on them: [`MEDIA_DELAY`], or [`Ctx::media_delay`] for big
//! files. Images too big to decode here show a thumbnail instead (a file
//! manager's, ImageMagick's, the one in the EXIF data).

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use wp_ui::Result;
use wp_ui::nvim::Buffer;
use wp_ui::view::{CodeView, Embed};

use crate::engine::is_binary;
use crate::entry::{Entry, Target};
use crate::nvim;
use crate::sources::{self, Show};

/// Lines loaded past the last one in view.
pub const MARGIN: usize = 5;
/// Bytes kept of a line; the rest of it is skipped.
pub const MAX_LINE_BYTES: usize = 1000;
/// Bytes one load may read: past it, the file is not read further.
pub const READ_BUDGET: usize = 4 << 20;
/// Lines assumed in view while the window has no size yet.
const DEFAULT_HEIGHT: usize = 40;
/// Media at least this big waits [`Ctx::media_delay`] before decoding.
const LARGE_MEDIA: u64 = 8 << 20;
/// How long media waits on the selection before decoding (moving quickly
/// decodes nothing).
const MEDIA_DELAY: Duration = Duration::from_millis(50);

/// What the view currently holds.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    File(PathBuf),
    /// An image/video/PDF shown as media.
    Media(PathBuf),
    Buffer(i64),
    /// Lines made for a list-mode result (see [`sources::Show`]), by key.
    Text(String),
    Empty,
}

/// Where more lines come from.
enum Feed {
    /// Nothing more to load.
    Done,
    /// The rest of a file.
    File(BufReader<File>),
    /// A buffer.
    Buffer(i64),
}

pub struct Preview {
    view: CodeView,
    source: RefCell<Source>,
    feed: RefCell<Feed>,
    /// Lines in the view.
    loaded: Cell<usize>,
    /// Never load more than this many lines.
    max_lines: Cell<usize>,
}

/// Everything needed to show an entry.
pub struct Ctx<'a> {
    pub root: &'a Path,
    /// The buffer lines mode searches (none: no file buffer around).
    pub lines_buf: Option<Buffer>,
    pub max_lines: usize,
    /// Highlights matches on the target line (grep).
    pub grep_re: Option<&'a regex::Regex>,
    /// Show images/videos/PDFs as media (when the terminal can).
    pub media: bool,
    /// How long media of [`LARGE_MEDIA`] or more waits before decoding.
    pub media_delay: Duration,
    /// Images bigger than this show a thumbnail instead of being decoded.
    pub media_thumbnail_above: u64,
}

impl Preview {
    pub fn new(line_numbers: bool) -> Result<Rc<Self>> {
        let this = Rc::new(Self {
            view: CodeView::new()?.line_numbers(line_numbers),
            source: RefCell::new(Source::Empty),
            feed: RefCell::new(Feed::Done),
            loaded: Cell::new(0),
            max_lines: Cell::new(usize::MAX),
        });
        let weak: Weak<Self> = Rc::downgrade(&this);
        this.view.on_scroll(move || {
            if let Some(p) = weak.upgrade() {
                let _ = p.fill_view();
            }
        })?;
        Ok(this)
    }

    /// The widget that reserves the preview's place in the tree.
    pub fn widget(&self) -> Embed {
        self.view.widget()
    }

    /// Show `entry` (or nothing).
    pub fn show(&self, entry: Option<&Entry>, ctx: &Ctx) -> Result<()> {
        self.max_lines.set(ctx.max_lines.max(1));
        let Some(entry) = entry else {
            if *self.source.borrow() != Source::Empty {
                self.view.set_content::<&str>(&[], "")?;
                self.reset(Source::Empty);
            }
            return self.view.highlight(None, &[]);
        };

        // Commands, keymaps, help and projects show what sources makes.
        if let Some(show) = sources::preview(&entry.target) {
            return self.show_made(show);
        }

        let source = match &entry.target {
            Target::File { path } if ctx.media && CodeView::supports_media(&ctx.root.join(path).to_string_lossy()) => {
                Source::Media(ctx.root.join(path))
            },
            Target::File { path } | Target::Match { path, .. } => Source::File(ctx.root.join(path)),
            Target::Buffer { bufnr, .. } => Source::Buffer(*bufnr),
            Target::Line { .. } => match ctx.lines_buf {
                Some(b) => Source::Buffer(b.id()),
                None => Source::Empty,
            },
            _ => Source::Empty,
        };
        if let Source::Media(path) = &source {
            if *self.source.borrow() != source {
                self.show_media(path, ctx)?;
                self.reset(source);
            }
            return Ok(());
        }
        let line = match &entry.target {
            Target::Match { lnum, .. } | Target::Line { lnum, .. } => Some(*lnum),
            Target::Buffer { bufnr, .. } => Some(nvim::call::<usize>("last_line", *bufnr)?),
            _ => None,
        };
        // Enough to show the target line centred, plus the margin.
        let need = line.unwrap_or(0) + self.height() + MARGIN;
        if *self.source.borrow() != source {
            self.open(&source, need)?;
        } else {
            self.extend_to(need)?;
        }

        let ranges = match &entry.target {
            Target::Match { lnum, .. } => match_ranges(self.view.buffer(), *lnum, ctx.grep_re),
            // Lines entries leave out the indentation: shift past it.
            Target::Line { indent, .. } => {
                char_ranges(&entry.text, &entry.hl).into_iter().map(|(s, e)| (s + indent, e + indent)).collect()
            },
            _ => Vec::new(),
        };
        self.view.highlight(line, &ranges)
    }

    /// Show a list-mode result's preview: made lines, or a file at a line.
    fn show_made(&self, show: Show) -> Result<()> {
        match show {
            Show::Text { key, lines, ft, line } => {
                let source = Source::Text(key);
                if *self.source.borrow() != source {
                    let lines: Vec<String> = lines.into_iter().take(self.max_lines.get()).collect();
                    self.view.set_content(&lines, &ft)?;
                    self.reset(source);
                    self.loaded.set(lines.len());
                }
                self.view.highlight(line, &[])
            },
            Show::File { path, line } => {
                let source = Source::File(path);
                let need = line + self.height() + MARGIN;
                if *self.source.borrow() != source {
                    self.open(&source, need)?;
                } else {
                    self.extend_to(need)?;
                }
                self.view.highlight(Some(line), &[])
            },
        }
    }

    /// Scroll by half a page (negative: up).
    pub fn scroll_half_page(&self, down: bool) -> Result<()> {
        let half = (self.view.height() as usize / 2).max(1);
        // Load what scrolling will show first, so it can scroll that far.
        if down {
            self.extend_to(self.view.bottom_line() + half + MARGIN)?;
        }
        self.view.scroll_by(if down { half as i64 } else { -(half as i64) })
    }

    pub fn close(&self) {
        self.view.close();
    }

    fn height(&self) -> usize {
        match self.view.height() as usize {
            0 => DEFAULT_HEIGHT,
            h => h,
        }
    }

    fn reset(&self, source: Source) {
        *self.source.borrow_mut() = source;
        *self.feed.borrow_mut() = Feed::Done;
        self.loaded.set(0);
    }

    fn show_media(&self, path: &Path, ctx: &Ctx) -> Result<()> {
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let delay = if size >= LARGE_MEDIA { ctx.media_delay.max(MEDIA_DELAY) } else { MEDIA_DELAY };
        self.view.show_media_with(&path.to_string_lossy(), delay, ctx.media_thumbnail_above).map(|_| ())
    }

    /// Start showing `source` with its first `need` lines.
    fn open(&self, source: &Source, need: usize) -> Result<()> {
        self.reset(source.clone());
        let need = need.min(self.max_lines.get());
        let (feed, lines, ft) = match source {
            Source::Empty | Source::Media(_) | Source::Text(_) => (Feed::Done, Vec::new(), String::new()),
            Source::Buffer(b) => buffer_feed(*b, need)?,
            Source::File(path) => {
                // An open buffer shows its current (possibly unsaved) content.
                let display = path.to_string_lossy().to_string();
                let loaded: i64 = nvim::call("loaded_buffer", display.as_str())?;
                if loaded > 0 {
                    buffer_feed(loaded, need)?
                } else {
                    match open_file(path, need) {
                        Ok((feed, lines)) => (feed, lines, nvim::call("filetype", display.as_str())?),
                        Err(note) => (Feed::Done, vec![note], String::new()),
                    }
                }
            },
        };
        self.view.set_content(&lines, &ft)?;
        self.loaded.set(lines.len());
        *self.feed.borrow_mut() = feed;
        Ok(())
    }

    /// Load until line `last` (1-based) is in the view, if there is one.
    fn extend_to(&self, last: usize) -> Result<()> {
        let loaded = self.loaded.get();
        if last > loaded { self.extend(last - loaded) } else { Ok(()) }
    }

    /// Load `n` more lines (fewer at the end, or at `max_lines`).
    fn extend(&self, n: usize) -> Result<()> {
        let n = n.min(self.max_lines.get().saturating_sub(self.loaded.get()));
        if n == 0 {
            return Ok(());
        }
        let lines = {
            let mut feed = self.feed.borrow_mut();
            let (lines, done) = match &mut *feed {
                Feed::Done => return Ok(()),
                Feed::File(reader) => read_lines(reader, n),
                Feed::Buffer(buf) => {
                    let from = self.loaded.get();
                    let (lines, _, count): (Vec<String>, String, usize) =
                        nvim::call("buffer_lines", (*buf, from, from + n))?;
                    let done = from + lines.len() >= count;
                    (lines.into_iter().map(cut_line).collect(), done)
                },
            };
            if done {
                *feed = Feed::Done;
            }
            lines
        };
        self.view.append(&lines)?;
        self.loaded.set(self.loaded.get() + lines.len());
        Ok(())
    }

    /// The view scrolled: keep a margin of loaded lines below it.
    fn fill_view(&self) -> Result<()> {
        let bottom = self.view.bottom_line();
        if bottom > 0 && bottom + MARGIN > self.loaded.get() {
            self.extend_to(bottom + self.height() + MARGIN)?;
        }
        Ok(())
    }
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

/// The first `need` lines of buffer `b`, its filetype, and the rest to come.
fn buffer_feed(b: i64, need: usize) -> Result<(Feed, Vec<String>, String)> {
    let (lines, ft, count): (Vec<String>, String, usize) = nvim::call("buffer_lines", (b, 0, need))?;
    let feed = if lines.len() < count { Feed::Buffer(b) } else { Feed::Done };
    Ok((feed, lines.into_iter().map(cut_line).collect(), ft))
}

/// Open `path` and read its first `need` lines; a note (as `Err`) for a file
/// that can't be shown as text.
fn open_file(path: &Path, need: usize) -> std::result::Result<(Feed, Vec<String>), String> {
    let file = File::open(path).map_err(|e| format!("  Can't read file: {e}"))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    // The first chunk tells binary from text (NUL in the first 8 KiB).
    let head = reader.fill_buf().map_err(|e| format!("  Can't read file: {e}"))?;
    if is_binary(head) {
        return Err("  Binary file".to_string());
    }
    let (lines, done) = read_lines(&mut reader, need);
    Ok((if done { Feed::Done } else { Feed::File(reader) }, lines))
}

/// Up to `n` lines from `reader` (cut to [`MAX_LINE_BYTES`]), and whether
/// there is nothing more to read: the end, an error, or [`READ_BUDGET`]
/// spent (a note says so).
fn read_lines(reader: &mut impl BufRead, n: usize) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    let mut budget = READ_BUDGET;
    let mut line: Vec<u8> = Vec::new();
    let mut cut = false;
    while lines.len() < n {
        let buf = match reader.fill_buf() {
            Ok(b) => b,
            Err(_) => return (lines, true),
        };
        if buf.is_empty() {
            // The end: a last line without a newline still counts.
            if !line.is_empty() {
                lines.push(finish_line(&line, cut));
            }
            return (lines, true);
        }
        let (take, ends) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i, true),
            None => (buf.len(), false),
        };
        let room = MAX_LINE_BYTES.saturating_sub(line.len());
        line.extend_from_slice(&buf[..take.min(room)]);
        cut |= take > room;
        let used = if ends { take + 1 } else { take };
        reader.consume(used);
        budget = budget.saturating_sub(used);
        if ends {
            lines.push(finish_line(&line, cut));
            line.clear();
            cut = false;
        }
        if budget == 0 {
            if !line.is_empty() {
                lines.push(finish_line(&line, true));
            }
            lines.push(format!("  … not read further ({} read for this page)", mib(READ_BUDGET as u64)));
            return (lines, true);
        }
    }
    (lines, false)
}

/// A line's text: invalid UTF-8 replaced, `\r` dropped, `…` when cut.
fn finish_line(bytes: &[u8], cut: bool) -> String {
    let mut s = String::from_utf8_lossy(bytes).into_owned();
    if s.ends_with('\r') {
        s.pop();
    }
    if cut {
        s.push('…');
    }
    s
}

/// A buffer line cut to [`MAX_LINE_BYTES`] (at a character boundary).
fn cut_line(mut s: String) -> String {
    if s.len() > MAX_LINE_BYTES {
        let mut end = MAX_LINE_BYTES;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push('…');
    }
    s
}

/// Byte ranges of `re`'s matches on line `lnum` of the preview buffer.
fn match_ranges(buf: Buffer, lnum: usize, re: Option<&regex::Regex>) -> Vec<(usize, usize)> {
    let Some(re) = re else { return Vec::new() };
    let Ok(lines) = buf.get_lines(lnum as i64 - 1, lnum as i64) else { return Vec::new() };
    let Some(line) = lines.first() else { return Vec::new() };
    re.find_iter(line).map(|m| (m.start(), m.end())).collect()
}

/// Merge highlighted char indices of `text` into byte ranges.
fn char_ranges(text: &str, hl: &[usize]) -> Vec<(usize, usize)> {
    let starts: Vec<(usize, usize)> = text.char_indices().map(|(b, c)| (b, b + c.len_utf8())).collect();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &i in hl {
        let Some(&(s, e)) = starts.get(i) else { continue };
        match out.last_mut() {
            Some(last) if last.1 == s => last.1 = e,
            _ => out.push((s, e)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn char_indices_become_merged_byte_ranges() {
        assert_eq!(char_ranges("abcdef", &[1, 2, 4]), vec![(1, 3), (4, 5)]);
        assert_eq!(char_ranges("aéb", &[1, 2]), vec![(1, 4)]);
    }

    #[test]
    fn reads_only_the_lines_asked_for_and_resumes() {
        let mut r = BufReader::with_capacity(16, Cursor::new(b"one\r\ntwo\nthree\nfour".to_vec()));
        assert_eq!(read_lines(&mut r, 2), (vec!["one".to_string(), "two".to_string()], false));
        // The last line has no newline, and the end is reported.
        assert_eq!(read_lines(&mut r, 5), (vec!["three".to_string(), "four".to_string()], true));
    }

    #[test]
    fn long_lines_are_cut_and_endless_ones_stop_the_read() {
        let mut data = vec![b'x'; MAX_LINE_BYTES + 10];
        data.extend_from_slice(b"\nnext\n");
        let (lines, done) = read_lines(&mut BufReader::new(Cursor::new(data)), 2);
        assert!(!done);
        assert_eq!(lines[0].len(), MAX_LINE_BYTES + '…'.len_utf8());
        assert_eq!(lines[1], "next");

        // One line longer than the budget: the read stops there, with a note.
        let endless = vec![b'y'; READ_BUDGET + 100];
        let mut r = BufReader::new(Cursor::new(endless));
        let (lines, done) = read_lines(&mut r, 10);
        assert!(done);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("not read further"));
        // It read the budget, not the whole line.
        assert_eq!(r.into_inner().position() as usize, READ_BUDGET);
    }

    #[test]
    fn buffer_lines_are_cut_at_char_boundaries() {
        let cut = cut_line("é".repeat(MAX_LINE_BYTES)); // 2 bytes each
        assert!(cut.ends_with('…'));
        assert!(cut.len() <= MAX_LINE_BYTES + '…'.len_utf8());
        assert_eq!(cut_line("short".into()), "short");
    }

    #[test]
    fn a_huge_file_previews_without_reading_it() {
        // 64 MiB of short lines: only the first screenful is read.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.log");
        {
            use std::io::Write;
            let mut f = std::io::BufWriter::new(File::create(&path).unwrap());
            for _ in 0..(1 << 20) {
                f.write_all(&[b'a'; 63]).unwrap();
                f.write_all(b"\n").unwrap();
            }
        }
        let start = std::time::Instant::now();
        let (feed, lines) = open_file(&path, 45).unwrap();
        assert_eq!(lines.len(), 45);
        assert!(start.elapsed() < Duration::from_millis(50), "{:?}", start.elapsed());
        let Feed::File(mut reader) = feed else { panic!("expected more to read") };
        assert_eq!(read_lines(&mut reader, 10).0.len(), 10);

        std::fs::write(dir.path().join("bin"), b"abc\0def").unwrap();
        assert_eq!(open_file(&dir.path().join("bin"), 10).err().as_deref(), Some("  Binary file"));
    }
}
