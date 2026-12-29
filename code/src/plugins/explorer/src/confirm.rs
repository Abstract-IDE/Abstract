//! What is about to be done, to be confirmed. It waits for the answer: a
//! `:wq` goes on after it.

use std::path::Path;

use wl_nvim::editor;
use wp_ui::Result;
use wp_ui::geometry::{Dim, Position, Size, editor_size};
use wp_ui::text::{Line, Span};
use wp_ui::theme::groups;
use wp_ui::widget::{Popup, PopupOptions};

use crate::fs::{display, relative};
use crate::hl;
use crate::plan::Op;

/// `op` as a line; paths below `base` are said from there.
fn line(op: &Op, base: &Path) -> Line {
    let say = |p: &Path| {
        let shown = relative(p, base);
        if shown == p { display(p) } else { shown.to_string_lossy().into_owned() }.replace('\n', "␤")
    };
    let (what, group, path, to) = match op {
        Op::Create { path, dir } => {
            ("create", hl::GIT_ADDED, format!("{}{}", say(path), if *dir { "/" } else { "" }), None)
        },
        Op::Copy { from, to } => ("copy", hl::GIT_ADDED, say(from), Some(say(to))),
        Op::Move { from, to } if from.parent() == to.parent() => ("rename", hl::GIT_MODIFIED, say(from), Some(say(to))),
        Op::Move { from, to } => ("move", hl::GIT_MODIFIED, say(from), Some(say(to))),
        Op::Delete { path } => ("delete", hl::GIT_DELETED, say(path), None),
    };
    let mut spans = vec![Span::hl(format!(" {what:<6}  "), group), Span::raw(path)];
    if let Some(to) = to {
        spans.push(Span::hl(" → ", groups::MUTED));
        spans.push(Span::raw(to));
    }
    spans.push(Span::raw(" "));
    Line::from_spans(spans)
}

/// Whether `ops` are to be done.
pub fn ask(ops: &[Op], base: &Path) -> Result<bool> {
    let lines: Vec<Line> = ops.iter().map(|op| line(op, base)).collect();
    let (cols, rows) = editor_size()?;
    let shown = lines.len().min((rows as usize).saturating_sub(8).max(3));
    let last = lines.len() - shown;
    let width = lines.iter().map(|l| l.width() as u32).max().unwrap_or(0).clamp(30, cols.saturating_sub(6).max(30));
    let title = if ops.len() == 1 { " 1 change ".to_string() } else { format!(" {} changes ", ops.len()) };
    let popup = Popup::new(PopupOptions {
        title: Some(title.into()),
        size: Size { width: Dim::Cells(width), height: Dim::Cells(shown as u32 + 2) },
        position: Position::Center,
        enter: false,
        focusable: false,
        locked: true,
        on_top: true,
        ..Default::default()
    })?;
    // `<CR>` right away never deletes anything.
    let mut yes = !ops.iter().any(|op| matches!(op, Op::Delete { .. }));
    let mut top = 0usize;
    let answer = loop {
        let mut view: Vec<Line> = lines[top..top + shown].to_vec();
        let more = lines.len() - top - shown;
        view.push(Line::from_spans([Span::hl(
            if more > 0 { format!(" … {more} more (j/k)") } else { String::new() },
            groups::MUTED,
        )]));
        let button =
            |text: &str, on: bool| Span::hl(format!("  {text}  "), if on { groups::SELECTION } else { groups::MUTED });
        let pad = " ".repeat((width as usize).saturating_sub(16) / 2);
        view.push(Line::from_spans([Span::raw(pad), button("Yes", yes), Span::raw("  "), button("No", !yes)]));
        popup.set_content(&view)?;
        if !popup.is_open() {
            popup.open()?;
        }
        editor::flush()?;
        match editor::getkey().as_deref() {
            Some("y" | "Y") => break true,
            Some("<CR>") => break yes,
            None | Some("n" | "N" | "q" | "<Esc>" | "<C-C>") => break false,
            Some("<Tab>" | "<S-Tab>" | "h" | "l" | "<Left>" | "<Right>") => yes = !yes,
            Some("j" | "<Down>" | "<ScrollWheelDown>") => top = (top + 1).min(last),
            Some("k" | "<Up>" | "<ScrollWheelUp>") => top = top.saturating_sub(1),
            Some("<C-D>" | "<C-F>" | "<PageDown>") => top = (top + shown).min(last),
            Some("<C-U>" | "<C-B>" | "<PageUp>") => top = top.saturating_sub(shown),
            Some(_) => {},
        }
    };
    popup.close();
    editor::flush()?;
    Ok(answer)
}
