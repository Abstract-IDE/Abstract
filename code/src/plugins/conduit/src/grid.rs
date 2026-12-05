//! Drawing a [`Run`] as lines: each statement, then its tables (boxed, a
//! header row and a dimmed type row), statuses, notices, text, messages
//! and errors. Also what each line holds, so a key on a cell can find its
//! value. Pure: no Neovim calls.

use std::ops::Range;

use crate::core::{Column, Message, Output, Table, Value};
use chrono::{Local, TimeZone};
use wp_ui::text::{Line, Span, char_width, display_width};

use crate::hl;
use crate::run::{BlockState, Run, RunState};

/// A table row on screen: which value each of its cells shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowRef {
    pub block: usize,
    pub output: usize,
    /// The row in the table (the message, in a listing).
    pub row: usize,
    /// Each cell's bytes in the line.
    pub cells: Vec<Range<usize>>,
}

/// The lines, and for each one the table row it shows (if any).
pub struct Drawn {
    pub lines: Vec<Line>,
    pub rows: Vec<Option<RowRef>>,
}

impl Drawn {
    fn push(&mut self, line: Line) {
        self.lines.push(line);
        self.rows.push(None);
    }
}

/// Draw `run`, cutting cells at `max_col` cells.
pub fn draw(run: &Run, max_col: usize) -> Drawn {
    let mut d = Drawn { lines: Vec::new(), rows: Vec::new() };
    let state = match run.state {
        RunState::Connecting => Span::hl("connecting…", hl::RUNNING),
        RunState::Running => Span::hl("running…", hl::RUNNING),
        RunState::Done => Span::hl("done", hl::OK),
        RunState::Failed => Span::hl("failed", hl::ERROR),
        RunState::Stopped => Span::hl("stopped", hl::NOTICE),
    };
    let mut head = vec![Span::hl(format!(" {}", run.conn.name), hl::CONNECTION)];
    if let Some(group) = hl::of_type(run.conn.kind) {
        head.push(Span::hl(format!(" [{}]", run.conn.kind.label().to_uppercase()), group));
    }
    head.push(Span::hl(format!("  {}  ", run.conn.display_url()), hl::META));
    head.push(state);
    d.push(Line::from_spans(head));
    if let Some(e) = &run.connect_error {
        d.push(Line::empty());
        error_lines(&mut d, e);
        return d;
    }
    let many = run.blocks.len() > 1;
    for (bi, block) in run.blocks.iter().enumerate() {
        if block.state == BlockState::Stopped && block.outputs.is_empty() && block.error.is_none() && !run.whole {
            if bi == 0 || run.blocks[bi - 1].state != BlockState::Stopped {
                d.push(Line::empty());
                let left = run.blocks.len() - bi;
                d.push(Line::from_spans([Span::hl(format!(" {left} more not run"), hl::META)]));
            }
            continue;
        }
        d.push(Line::empty());
        statement_line(&mut d, &block.statement, many || run.blocks.len() == 1);
        for (oi, output) in block.outputs.iter().enumerate() {
            match output {
                Output::Table(t) => table_lines(&mut d, t, bi, oi, max_col),
                Output::Messages(list) => {
                    let t = messages_table(list);
                    table_lines(&mut d, &t, bi, oi, max_col);
                    d.push(Line::from_spans([Span::hl(format!(" {} messages", list.len()), hl::META)]));
                },
                Output::Status(s) => d.push(Line::from_spans([Span::hl(format!(" ✓ {s}"), hl::OK)])),
                Output::Notice(s) => {
                    for (i, l) in s.lines().enumerate() {
                        let mark = if i == 0 { " ! " } else { "   " };
                        d.push(Line::from_spans([Span::hl(format!("{mark}{l}"), hl::NOTICE)]));
                    }
                },
                Output::Text { text, .. } => {
                    for l in text.lines() {
                        d.push(Line::raw(format!(" {l}")));
                    }
                },
            }
        }
        match block.state {
            BlockState::Running => {
                let secs = block.duration().map(|t| t.as_secs()).unwrap_or(0);
                let msg = if secs > 0 { format!(" … running ({secs}s)") } else { " … running".into() };
                d.push(Line::from_spans([Span::hl(msg, hl::RUNNING)]));
            },
            BlockState::Waiting => d.push(Line::from_spans([Span::hl(" waiting", hl::META)])),
            BlockState::Failed => {
                if let Some(e) = &block.error {
                    error_lines(&mut d, e);
                }
                footer(&mut d, block.elapsed, None);
            },
            BlockState::Done | BlockState::Stopped => {
                let summary = summary(&block.outputs);
                if block.state == BlockState::Stopped {
                    d.push(Line::from_spans([Span::hl(" ■ stopped", hl::NOTICE)]));
                }
                footer(&mut d, block.elapsed, summary);
            },
        }
    }
    d
}

/// `❯ SELECT …`: the statement's first line (`…` when there is more).
fn statement_line(d: &mut Drawn, statement: &str, show: bool) {
    if !show {
        return;
    }
    let mut lines = statement.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or_default();
    let more = if lines.next().is_some() { " …" } else { "" };
    d.push(Line::from_spans([Span::hl(" ❯ ", hl::META), Span::hl(format!("{first}{more}"), hl::STATEMENT)]));
}

fn error_lines(d: &mut Drawn, e: &str) {
    for (i, l) in e.lines().enumerate() {
        let mark = if i == 0 { " ✗ " } else { "   " };
        d.push(Line::from_spans([Span::hl(format!("{mark}{l}"), hl::ERROR)]));
    }
}

/// `3 rows · 12 ms` under a block.
fn footer(d: &mut Drawn, elapsed: Option<std::time::Duration>, summary: Option<String>) {
    let time = elapsed.map(format_duration);
    let text = match (summary, time) {
        (Some(s), Some(t)) => format!(" {s} · {t}"),
        (Some(s), None) => format!(" {s}"),
        (None, Some(t)) => format!(" {t}"),
        (None, None) => return,
    };
    d.push(Line::from_spans([Span::hl(text, hl::META)]));
}

/// How many rows the block's last table has (more than shown when cut).
fn summary(outputs: &[Output]) -> Option<String> {
    let t = outputs.iter().rev().find_map(|o| match o {
        Output::Table(t) => Some(t),
        _ => None,
    })?;
    let n = t.rows.len();
    let rows = if n == 1 { "1 row".to_owned() } else { format!("{n} rows") };
    Some(if t.truncated { format!("{rows} (more not fetched)") } else { rows })
}

pub fn format_duration(d: std::time::Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 1.0 {
        format!("{:.0} µs", ms * 1000.0)
    } else if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else if ms < 60_000.0 {
        format!("{:.2} s", ms / 1000.0)
    } else {
        format!("{}m {}s", (ms / 60_000.0) as u64, ((ms / 1000.0) as u64) % 60)
    }
}

/// A message listing as a table: only the columns some message fills.
pub fn messages_table(list: &[Message]) -> Table {
    let has = |f: &dyn Fn(&Message) -> bool| list.iter().any(f);
    let sources: std::collections::HashSet<&str> = list.iter().map(|m| m.source.as_str()).collect();
    let time = has(&|m| m.timestamp.is_some());
    let source = sources.len() > 1 || sources.iter().any(|s| !s.is_empty()) && !list.is_empty();
    let partition = has(&|m| m.partition.is_some());
    let offset = has(&|m| m.offset.is_some());
    let key = has(&|m| m.key.is_some());
    let headers = has(&|m| !m.headers.is_empty());
    let mut cols: Vec<Column> = Vec::new();
    for (on, name) in [
        (time, "time"),
        (source, "source"),
        (partition, "partition"),
        (offset, "offset"),
        (key, "key"),
        (headers, "headers"),
        (true, "payload"),
    ] {
        if on {
            cols.push(name.into());
        }
    }
    let mut t = Table::new(cols);
    for m in list {
        let mut row = Vec::new();
        if time {
            row.push(m.timestamp.map_or(Value::Null, |ms| Value::Text(format_time(ms))));
        }
        if source {
            row.push(Value::text(m.source.clone()));
        }
        if partition {
            row.push(m.partition.into());
        }
        if offset {
            row.push(m.offset.into());
        }
        if key {
            row.push(m.key.clone().unwrap_or(Value::Null));
        }
        if headers {
            let h: Vec<String> = m.headers.iter().map(|(k, v)| format!("{k}={}", v.cell())).collect();
            row.push(Value::Text(h.join(", ")));
        }
        row.push(m.payload.clone());
        t.push(row);
    }
    t
}

/// Milliseconds since the epoch as local `HH:MM:SS.mmm` (with the date when
/// it isn't today).
fn format_time(ms: i64) -> String {
    match Local.timestamp_millis_opt(ms).single() {
        Some(t) if t.date_naive() == Local::now().date_naive() => t.format("%H:%M:%S%.3f").to_string(),
        Some(t) => t.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        None => ms.to_string(),
    }
}

/// A cell's text, cut to `max` cells with `…`.
fn fit(s: &str, max: usize) -> String {
    if display_width(s) as usize <= max {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = char_width(c) as usize;
        if w + cw + 1 > max {
            break;
        }
        w += cw;
        out.push(c);
    }
    out.push('…');
    out
}

fn value_hl(v: &Value) -> Option<&'static str> {
    match v {
        Value::Null => Some(hl::NULL),
        Value::Bool(_) => Some(hl::BOOLEAN),
        v if v.is_numeric() => Some(hl::NUMBER),
        _ => None,
    }
}

fn table_lines(d: &mut Drawn, t: &Table, block: usize, output: usize, max_col: usize) {
    if let Some(title) = &t.title {
        d.push(Line::from_spans([Span::hl(format!(" {title}"), hl::HEADER)]));
    }
    if t.columns.is_empty() {
        d.push(Line::from_spans([Span::hl(" (no columns)", hl::META)]));
        return;
    }
    let cells: Vec<Vec<String>> = t.rows.iter().map(|r| r.iter().map(|v| fit(&v.cell(), max_col)).collect()).collect();
    let names: Vec<String> = t.columns.iter().map(|c| fit(&c.name, max_col)).collect();
    let types: Option<Vec<String>> = t
        .columns
        .iter()
        .any(|c| c.type_name.is_some())
        .then(|| t.columns.iter().map(|c| fit(c.type_name.as_deref().unwrap_or(""), max_col)).collect());
    let widths: Vec<usize> = (0..t.columns.len())
        .map(|i| {
            let mut w = display_width(&names[i]) as usize;
            if let Some(ty) = &types {
                w = w.max(display_width(&ty[i]) as usize);
            }
            for row in &cells {
                w = w.max(row.get(i).map_or(0, |c| display_width(c) as usize));
            }
            w.max(1)
        })
        .collect();
    let rule = |l: char, m: char, r: char| {
        let mut s = format!(" {l}");
        for (i, w) in widths.iter().enumerate() {
            s.push_str(&"─".repeat(w + 2));
            s.push(if i + 1 == widths.len() { r } else { m });
        }
        Line::from_spans([Span::hl(s, hl::BORDER)])
    };
    // A row of cells; `style` picks each cell's group, `align_right` its side.
    let row_line = |texts: &[String], style: &dyn Fn(usize) -> Option<&'static str>, right: &dyn Fn(usize) -> bool| {
        let mut spans = vec![Span::hl(" │", hl::BORDER)];
        let mut ranges = Vec::new();
        let mut at = " │".len();
        for (i, w) in widths.iter().enumerate() {
            let text = texts.get(i).map(String::as_str).unwrap_or("");
            let pad = w.saturating_sub(display_width(text) as usize);
            let cell =
                if right(i) { format!(" {}{text} ", " ".repeat(pad)) } else { format!(" {text}{} ", " ".repeat(pad)) };
            ranges.push(at..at + cell.len());
            at += cell.len() + "│".len();
            spans.push(match style(i) {
                Some(g) => Span::hl(cell, g),
                None => Span::raw(cell),
            });
            spans.push(Span::hl("│", hl::BORDER));
        }
        (Line::from_spans(spans), ranges)
    };
    d.push(rule('┌', '┬', '┐'));
    d.push(row_line(&names, &|_| Some(hl::HEADER), &|_| false).0);
    if let Some(ty) = &types {
        d.push(row_line(ty, &|_| Some(hl::TYPE), &|_| false).0);
    }
    d.push(rule('├', '┼', '┤'));
    for (ri, (row, texts)) in t.rows.iter().zip(&cells).enumerate() {
        let (line, ranges) =
            row_line(texts, &|i| row.get(i).and_then(value_hl), &|i| row.get(i).is_some_and(Value::is_numeric));
        d.lines.push(line);
        d.rows.push(Some(RowRef { block, output, row: ri, cells: ranges }));
    }
    d.push(rule('└', '┴', '┘'));
}

/// The value at `row`'s cell holding byte `col` of its line, with its
/// column's name.
pub fn value_at(run: &Run, row: &RowRef, col: usize) -> Option<(String, Value)> {
    let i = row.cells.iter().position(|r| r.contains(&col)).or_else(|| {
        // On a border: the cell to its left (or the first).
        row.cells.iter().rposition(|r| r.end <= col).or(Some(0))
    })?;
    let output = run.blocks.get(row.block)?.outputs.get(row.output)?;
    match output {
        Output::Table(t) => Some((t.columns.get(i)?.name.clone(), t.rows.get(row.row)?.get(i)?.clone())),
        Output::Messages(list) => {
            let t = messages_table(list);
            Some((t.columns.get(i)?.name.clone(), t.rows.get(row.row)?.get(i)?.clone()))
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::{Connection, Origin};
    use crate::run::Event;

    fn sample() -> Run {
        let conn = Connection::new("t", "sqlite::memory:", Origin::Url);
        let mut run = Run::new(conn, vec!["SELECT id, name FROM users".into()], false);
        let mut t = Table::new([Column::typed("id", "int"), Column::typed("name", "text")]);
        t.push_row([Value::Int(7), Value::text("alice in wonderland")]);
        t.push(vec![Value::Int(10), Value::Null]);
        run.apply(Event::Connected, 10);
        run.apply(Event::Started(0), 10);
        run.apply(Event::Output(0, t.into()), 10);
        run.apply(Event::Finished(0, std::time::Duration::from_millis(12), None), 10);
        run.end(false);
        run
    }

    #[test]
    fn tables_are_boxed_and_cells_mapped() {
        let run = sample();
        let d = draw(&run, 10);
        let text: Vec<String> = d.lines.iter().map(Line::text).collect();
        assert!(text.iter().any(|l| l == " ┌─────┬────────────┐"), "{text:#?}");
        assert!(text.iter().any(|l| l == " │ id  │ name       │"));
        assert!(text.iter().any(|l| l == " │ int │ text       │"));
        assert!(text.iter().any(|l| l == " │   7 │ alice in … │"));
        assert!(text.iter().any(|l| l == " │  10 │ NULL       │"));
        assert!(text.iter().any(|l| l == " 2 rows · 12 ms"));
        let (i, row) = d.rows.iter().enumerate().find_map(|(i, r)| r.as_ref().map(|r| (i, r))).unwrap();
        let line = &text[i];
        let col = line.find("alice").unwrap();
        let (name, v) = value_at(&run, row, col).unwrap();
        assert_eq!(name, "name");
        assert_eq!(v, Value::text("alice in wonderland"));
    }

    #[test]
    fn messages_keep_filled_columns() {
        let m = Message { source: "orders".into(), offset: Some(4), payload: Value::text("x"), ..Message::default() };
        let t = messages_table(&[m]);
        let names: Vec<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["source", "offset", "payload"]);
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(std::time::Duration::from_millis(12)), "12 ms");
        assert_eq!(format_duration(std::time::Duration::from_millis(1500)), "1.50 s");
    }
}
