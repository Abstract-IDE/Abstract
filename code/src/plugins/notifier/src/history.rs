//! Every notification, in the order they came, and how the history shows
//! them. Pure: no Neovim here.

use std::collections::VecDeque;

use std::fmt::Write;

use chrono::{DateTime, Local};
use wp_ui::text::{Line, Span, display_width};

use crate::level::Level;

/// A notification's id: the one it was given (to replace it later), or a
/// number of the notifier's.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Num(i64),
    Str(String),
}

/// One notification, as the history keeps it.
#[derive(Clone, Debug)]
pub struct Record {
    pub key: Key,
    pub level: Level,
    pub title: String,
    pub icon: String,
    pub msg: String,
    pub added: DateTime<Local>,
}

/// The notifications so far, oldest first, at most `cap`.
pub struct History {
    records: VecDeque<Record>,
    cap: usize,
}

impl History {
    pub fn new(cap: usize) -> Self {
        Self { records: VecDeque::new(), cap: cap.max(1) }
    }

    /// Add a notification; one with the same key is replaced where it is
    /// (keeping the time it was first shown).
    pub fn record(&mut self, record: Record) {
        if let Some(r) = self.records.iter_mut().find(|r| r.key == record.key) {
            *r = Record { added: r.added, ..record };
            return;
        }
        if self.records.len() >= self.cap {
            self.records.pop_front();
        }
        self.records.push_back(record);
    }

    pub fn set_cap(&mut self, cap: usize) {
        self.cap = cap.max(1);
        while self.records.len() > self.cap {
            self.records.pop_front();
        }
    }

    pub fn records(&self) -> impl Iterator<Item = &Record> {
        self.records.iter()
    }
}

pub const HL_DATE: &str = "AbstractNotifierHistoryDate";
pub const HL_TITLE: &str = "AbstractNotifierHistoryTitle";

/// The history's rows: for each notification, `time icon LEVEL title`, then
/// its message, its later lines lined up under the first.
pub fn rows<'a>(records: impl IntoIterator<Item = &'a Record>, date_format: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for r in records {
        let mut prefix: Vec<Span> = Vec::new();
        // A format chrono can't follow (`%Q`): no time, rather than a panic.
        let mut date = String::new();
        if write!(date, "{}", r.added.format(date_format)).is_err() {
            date.clear();
        }
        let icon = r.icon.trim_end().to_string();
        let parts = [
            (date, HL_DATE),
            (icon, r.level.hl()),
            (r.level.name().to_uppercase(), r.level.hl()),
            (r.title.replace(['\r', '\n'], " "), HL_TITLE),
        ];
        for (text, hl) in parts.into_iter().filter(|(t, _)| !t.is_empty()) {
            prefix.push(Span::hl(text, hl));
            prefix.push(Span::raw(" "));
        }
        let width: usize = prefix.iter().map(|s| display_width(&s.text) as usize).sum();
        let mut lines = r.msg.lines();
        let mut first = Line::from_spans(prefix);
        first.spans.push(Span::raw(lines.next().unwrap_or("")));
        out.push(first);
        for l in lines {
            out.push(Line::raw(format!("{}{l}", " ".repeat(width))));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(key: i64, msg: &str) -> Record {
        Record {
            key: Key::Num(key),
            level: Level::Warn,
            title: "LSP".into(),
            icon: "! ".into(),
            msg: msg.into(),
            added: Local::now(),
        }
    }

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn replaced_in_place_and_capped() {
        let mut h = History::new(2);
        h.record(record(1, "a"));
        h.record(record(2, "b"));
        h.record(record(1, "a2"));
        assert_eq!(h.records().map(|r| r.msg.as_str()).collect::<Vec<_>>(), ["a2", "b"]);
        h.record(record(3, "c"));
        assert_eq!(h.records().map(|r| r.msg.as_str()).collect::<Vec<_>>(), ["b", "c"]);
    }

    #[test]
    fn a_bad_date_format_or_a_title_newline_still_gives_rows() {
        let mut r = record(1, "msg");
        r.title = "two\nlines".into();
        let rows = rows([&r], "%Q");
        assert_eq!(rows.len(), 1);
        assert_eq!(text(&rows[0]), "! WARN two lines msg");
    }

    #[test]
    fn rows_line_up_later_lines() {
        let r = record(1, "first\nsecond");
        let rows = rows([&r], "T");
        assert_eq!(text(&rows[0]), "T ! WARN LSP first");
        assert_eq!(text(&rows[1]), format!("{}second", " ".repeat("T ! WARN LSP ".len())));
    }
}
