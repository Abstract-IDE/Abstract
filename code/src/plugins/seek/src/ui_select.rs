//! `vim.ui.select` as a [`Picker`]: the items under a prompt that narrows
//! them as you type, with a preview below them when the caller gives one
//! (`preview_item`, `:h vim.ui.select()`).

use std::rc::Rc;

use mlua::{Function, Table, Value};
use wp_ui::geometry::{Dim, Position, Size};
use wp_ui::nvim::{Buffer, single_line};
use wp_ui::view::{Level, NotifyOptions, notify};
use wp_ui::widget::MenuItem;
use wp_ui::{Result, lua};

use crate::picker::{Picker, PickerOptions, Preview};

/// The rows and columns a preview takes, when there is room.
const PREVIEW: (u32, u32) = (16, 100);

/// Install the picker as `vim.ui.select`.
pub fn register_ui_select() -> Result<()> {
    let l = lua::lua()?;
    // `opts` may be nil (`vim.ui.select(items, nil, cb)`).
    let func: Function = l.create_function(|_, (items, opts, on_choice): (Table, Option<Table>, Function)| {
        // Even when the picker can't open, the callback gets its answer:
        // callers may be waiting on it.
        if let Err(err) = select(&items, opts.as_ref(), on_choice.clone()) {
            report(&format!("vim.ui.select: {err}"));
            answer(&on_choice, (Value::Nil, Value::Nil));
        }
        Ok(())
    })?;
    lua::vim()?.get::<Table>("ui")?.set("select", func)?;
    Ok(())
}

fn select(items: &Table, opts: Option<&Table>, on_choice: Function) -> Result<()> {
    // Each item's label: opts.format_item, else tostring.
    let format_item: Option<Function> = opts.and_then(|o| o.get("format_item").ok());
    let tostring: Function = lua::lua()?.globals().get("tostring")?;
    let mut entries = Vec::new();
    let mut originals = Vec::new();
    let mut widest: u16 = 0;
    for (i, item) in items.clone().sequence_values::<Value>().enumerate() {
        let item = item?;
        let label: String = match &format_item {
            Some(f) => f.call(item.clone())?,
            None => tostring.call(item.clone())?,
        };
        let label = single_line(&label).into_owned();
        widest = widest.max(wp_ui::text::display_width(&label));
        entries.push(MenuItem::new(label, i));
        originals.push(item);
    }

    // The prompt as the border title: trimmed, without its trailing `:`.
    let title = opts
        .and_then(|o| o.get::<String>("prompt").ok())
        .map(|p| format!(" {} ", single_line(p.trim().trim_end_matches(':').trim())))
        .filter(|t| !t.trim().is_empty());
    let preview_item: Option<Function> = opts.and_then(|o| o.get("preview_item").ok());
    let mut rows = (entries.len() as u32).clamp(1, 15);
    // The list's two-cell selection gutter, then the widest label.
    let mut width = (widest as u32 + 2).clamp(20, 80);
    let mut height = rows + 2;
    if preview_item.is_some() {
        rows = rows.min(8);
        // And the rule between the two.
        height = rows + 3 + PREVIEW.0;
        width = width.max(PREVIEW.1);
    }
    let picker = Picker::new(
        entries,
        PickerOptions {
            title,
            // The prompt and the rule under it take two rows.
            size: Size { width: Dim::Cells(width), height: Dim::Cells(height) },
            position: Position::Center,
            ..Default::default()
        },
    );
    let originals = Rc::new(originals);
    let picker = match preview_item {
        Some(f) => {
            let originals = originals.clone();
            picker.preview(rows as u16, move |&i| preview(&f, originals.get(i)?))
        },
        None => picker,
    };
    picker.open(move |choice: Option<usize>| match choice {
        Some(i) => answer(&on_choice, (originals.get(i).cloned().unwrap_or(Value::Nil), (i + 1) as i64)),
        None => answer(&on_choice, (Value::Nil, Value::Nil)),
    })
}

/// What the caller shows about `item`: `{ buf, pos, pos_end }`.
fn preview(preview_item: &Function, item: &Value) -> Option<Preview> {
    let shown: Table = match preview_item.call(item.clone()) {
        Ok(Value::Table(t)) => t,
        Ok(_) => return None,
        Err(e) => {
            report(&format!("vim.ui.select: preview_item: {e}"));
            return None;
        },
    };
    let pos = |key: &str| {
        let t: Table = shown.get(key).ok()?;
        Some((t.get(1).ok()?, t.get(2).ok()?))
    };
    let buf = Buffer::from_id(shown.get("buf").ok()?);
    buf.is_valid().then(|| Preview { buf, at: pos("pos"), to: pos("pos_end") })
}

/// Call the caller's callback; an error in it is shown, not raised.
fn answer(callback: &Function, args: impl mlua::IntoLuaMulti) {
    if let Err(e) = callback.call::<()>(args) {
        report(&format!("vim.ui.select: on_choice: {e}"));
    }
}

fn report(msg: &str) {
    let opts = NotifyOptions { title: Some("Seek".into()), level: Level::Error, ..Default::default() };
    if notify(msg.to_string(), opts).is_err() {
        eprintln!("{msg}");
    }
}
