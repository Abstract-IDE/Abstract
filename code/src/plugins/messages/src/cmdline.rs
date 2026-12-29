//! The command line's icon: what is being typed.

use mlua::{MultiValue, Table, Value};
use wl_nvim::{Chunk, Extmark, HlMode, Namespace, VirtTextPos};
use wp_ui::Result;

use crate::route::{self, Prompt};
use crate::setup::config;
use crate::ui2;

pub const HL: &str = "AbstractCmdlineIcon";
pub const HL_SEARCH: &str = "AbstractCmdlineIconSearch";

fn look(prompt: Prompt) -> (&'static str, &'static str) {
    match prompt {
        Prompt::Command => ("\u{f054}", HL),
        Prompt::Lua => ("\u{e620}", HL),
        Prompt::Shell => ("$", HL),
        Prompt::Help => ("\u{f02d6}", HL),
        Prompt::SearchDown => ("\u{f002}", HL_SEARCH),
        Prompt::SearchUp => ("\u{f002}", HL_SEARCH),
        Prompt::Expression => ("\u{f01ec}", HL),
    }
}

/// Between the icon and what is typed.
const GAP: &str = " ";

/// Draw over what `cmdline_show` drew. `args` are its: content, pos, first
/// character, prompt, indent, level, hl.
pub fn decorate(args: &MultiValue) -> Result<()> {
    if !config().icons {
        return Ok(());
    }
    let Some(Value::String(first)) = args.get(2) else { return Ok(()) };
    let Some(Value::Table(content)) = args.front() else { return Ok(()) };
    let typed: String = content
        .sequence_values::<Table>()
        .filter_map(|c| c.ok()?.get::<mlua::String>(2).ok())
        .map(|t| t.to_string_lossy())
        .collect();
    let first = first.to_string_lossy();
    let Some((prompt, says)) = route::prompt(&first, &typed) else { return Ok(()) };
    let Some((buf, win, row)) = ui2::cmdline() else { return Ok(()) };
    let ns = Namespace::create("abstract_messages_cmdline");
    buf.clear_namespace(ns, ..)?;
    let (icon, hl) = look(prompt);
    let over = Extmark {
        virt_text: vec![Chunk::new(icon, Some(hl))],
        virt_text_pos: VirtTextPos::Overlay,
        hl_mode: Some(HlMode::Combine),
        ..Default::default()
    };
    buf.set_extmark(ns, row, 0, &over)?;
    // Left gravity: the cursor goes after it, with nothing typed too.
    let space = Extmark {
        virt_text: vec![Chunk::from(GAP)],
        virt_text_pos: VirtTextPos::Inline,
        right_gravity: Some(false),
        ..Default::default()
    };
    buf.set_extmark(ns, row, first.len(), &space)?;
    if says > 0 {
        win.set_local_option("conceallevel", 2)?;
        win.set_local_option("concealcursor", "nvic")?;
        let gone = Extmark { end_col: Some(first.len() + says), conceal: Some(None), ..Default::default() };
        buf.set_extmark(ns, row, first.len(), &gone)?;
    }
    // The gap moves the cursor, and may have wrapped the line. The cursor is
    // placed anew only when it is set elsewhere first.
    let height = win.text_height()? as u32;
    if height > win.height()? {
        win.set_height(height)?;
    }
    let (line, col) = win.cursor()?;
    win.set_cursor(line, 0)?;
    win.set_cursor(line, col)?;
    Ok(())
}
