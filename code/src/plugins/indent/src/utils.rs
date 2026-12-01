use std::io::Error;

use wl_nvim::{Augroup, Autocmd, AutocmdArgs, Buffer, Dict, Value};

use wl_utils::{neovim::types::events::Events, panic::safe_wrap};

use crate::core::{
    error::IndentError,
    indent::Indent,
    types::{IndentConfig, IndentStyle},
};

/// Lines read from the top of a buffer to detect its indentation.
const SAMPLE_LINES: usize = 2000;

/// Buffer variable holding the last detection: `{ tick = changedtick, style = "tab" | "space:N" }`.
const VAR: &str = "abstract_indent";

/// Detects the indentation style from the first lines of an open buffer.
pub fn detect_buffer_indent(buffer: &Buffer, config: IndentConfig) -> Result<IndentStyle, IndentError> {
    let count = buffer.line_count().map_err(|e| IndentError::Io(Error::other(e.to_string())))?;
    let lines = buffer.lines(0..count.min(SAMPLE_LINES)).map_err(|e| IndentError::Io(Error::other(e.to_string())))?;

    let mut content = Vec::new();
    for line in lines {
        content.extend_from_slice(line.as_bytes());
        content.push(b'\n');
    }

    Indent::new(config).detect_from_bytes(&content)
}

/// Applies the detected indentation style to the given Neovim buffer.
/// Returns whether it set anything (only tabs and spaces do).
pub fn apply_buffer_indent(buffer: &Buffer, style: IndentStyle) -> Result<bool, wl_nvim::Error> {
    match style {
        IndentStyle::Space(n) => {
            buffer.set_option("expandtab", true)?;
            buffer.set_option("shiftwidth", n)?;
            buffer.set_option("tabstop", n)?;
            buffer.set_option("softtabstop", n)?;
            Ok(true)
        },
        IndentStyle::Tab => {
            buffer.set_option("expandtab", false)?;
            buffer.set_option("shiftwidth", 0)?;
            // TODO: make it configureable
            // 'tabstop' is left untouched to respect user's preferred visual width
            Ok(true)
        },
        IndentStyle::Mixed | IndentStyle::None | IndentStyle::Binary => {
            // Do nothing, fall back to Neovim defaults
            Ok(false)
        },
    }
}

/// Detect and apply the current buffer's indentation.
pub fn auto_detect_and_apply() {
    if let Err(e) = detect_and_apply(Buffer::current(), false) {
        tracing::warn!("indent: {e}");
    }
}

/// Detect `buf`'s indentation and set its options. Unchanged since the last
/// detection, the last result is applied again (a `FileType` after the read,
/// or an ftplugin that reset them). With `only_undetected`, a buffer whose
/// style was already found is left alone.
fn detect_and_apply(buf: Buffer, only_undetected: bool) -> Result<(), Box<dyn std::error::Error>> {
    let buftype: String = buf.option("buftype")?;
    let binary: bool = buf.option("binary")?;
    if !buftype.is_empty() || binary {
        return Ok(());
    }

    let last = buf.var::<Dict>(VAR).ok();
    if only_undetected && last.is_some() {
        return Ok(());
    }
    let tick = buf.changedtick()? as i64;
    let cached = last
        .filter(|d| d.get("tick").and_then(Value::as_int) == Some(tick))
        .and_then(|d| d.get("style").and_then(as_style));

    let style = match cached {
        Some(style) => style,
        None => detect_buffer_indent(&buf, IndentConfig::default())?,
    };
    if apply_buffer_indent(&buf, style.clone())? {
        let mut var = Dict::new();
        var.insert("tick", tick);
        var.insert("style", style_name(&style));
        buf.set_var(VAR, var)?;
    }
    Ok(())
}

fn style_name(style: &IndentStyle) -> String {
    match style {
        IndentStyle::Space(n) => format!("space:{n}"),
        _ => "tab".to_string(),
    }
}

fn as_style(value: &Value) -> Option<IndentStyle> {
    match value.as_str()? {
        "tab" => Some(IndentStyle::Tab),
        other => other.strip_prefix("space:")?.parse().ok().map(IndentStyle::Space),
    }
}

/// Detect each buffer's indentation and set its options: on read and on
/// `FileType` (so an ftplugin doesn't undo it), and on the first write of a
/// buffer that had nothing to detect yet (a new file).
pub fn setup() {
    if let Err(e) = autocmds() {
        let _ = wl_nvim::lua::notify(&format!("indent: {e}"), wl_nvim::lua::Level::Error);
    }
}

fn autocmds() -> Result<(), wl_nvim::Error> {
    let group_id = Augroup::create("ABSTRACT_INDENT", true)?;

    Autocmd::new([Events::BufReadPost.as_ref(), Events::FileType.as_ref()])
        .group(group_id)
        .create(safe_wrap(|args: AutocmdArgs| {
            if let Err(e) = detect_and_apply(args.buf, false) {
                tracing::warn!("indent: {e}");
            }
        }))?;

    Autocmd::new([Events::BufWritePost.as_ref()])
        .group(group_id)
        .create(safe_wrap(|args: AutocmdArgs| {
            if let Err(e) = detect_and_apply(args.buf, true) {
                tracing::warn!("indent: {e}");
            }
        }))?;

    Ok(())
}
