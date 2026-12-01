use std::io::Error;

use nvim_oxi::{
    Dictionary, Object,
    api::{
        self, Buffer,
        opts::{CreateAugroupOpts, CreateAutocmdOpts, OptionOpts},
        types::AutocmdCallbackArgs,
    },
};

use wl_utils::{neovim::types::events::Events, safe_wrap};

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
    let lines = buffer
        .get_lines(0..count.min(SAMPLE_LINES), false)
        .map_err(|e| IndentError::Io(Error::other(e.to_string())))?;

    let mut content = Vec::new();
    for line in lines {
        content.extend_from_slice(line.as_bytes());
        content.push(b'\n');
    }

    Indent::new(config).detect_from_bytes(&content)
}

/// Applies the detected indentation style to the given Neovim buffer.
/// Returns whether it set anything (only tabs and spaces do).
pub fn apply_buffer_indent(buffer: &Buffer, style: IndentStyle) -> Result<bool, nvim_oxi::Error> {
    let opts = OptionOpts::builder().buf(buffer.clone()).build();

    match style {
        IndentStyle::Space(n) => {
            api::set_option_value("expandtab", true, &opts)?;
            api::set_option_value("shiftwidth", n, &opts)?;
            api::set_option_value("tabstop", n, &opts)?;
            api::set_option_value("softtabstop", n, &opts)?;
            Ok(true)
        },
        IndentStyle::Tab => {
            api::set_option_value("expandtab", false, &opts)?;
            api::set_option_value("shiftwidth", 0, &opts)?;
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
    if let Err(e) = detect_and_apply(api::get_current_buf(), false) {
        tracing::warn!("indent: {e}");
    }
}

/// Detect `buf`'s indentation and set its options. Unchanged since the last
/// detection, the last result is applied again (a `FileType` after the read,
/// or an ftplugin that reset them). With `only_undetected`, a buffer whose
/// style was already found is left alone.
fn detect_and_apply(mut buf: Buffer, only_undetected: bool) -> Result<(), Box<dyn std::error::Error>> {
    let opts = OptionOpts::builder().buf(buf.clone()).build();
    let buftype: String = api::get_option_value("buftype", &opts)?;
    let binary: bool = api::get_option_value("binary", &opts)?;
    if !buftype.is_empty() || binary {
        return Ok(());
    }

    let last = buf.get_var::<Dictionary>(VAR).ok();
    if only_undetected && last.is_some() {
        return Ok(());
    }
    let tick = buf.get_changedtick()? as i64;
    let cached = last
        .filter(|d| d.get("tick").and_then(as_int) == Some(tick))
        .and_then(|d| d.get("style").and_then(as_style));

    let style = match cached {
        Some(style) => style,
        None => detect_buffer_indent(&buf, IndentConfig::default())?,
    };
    if apply_buffer_indent(&buf, style.clone())? {
        let mut var = Dictionary::new();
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

fn as_style(obj: &Object) -> Option<IndentStyle> {
    let s = nvim_oxi::String::try_from(obj.clone()).ok()?;
    match s.to_string_lossy().as_ref() {
        "tab" => Some(IndentStyle::Tab),
        other => other.strip_prefix("space:")?.parse().ok().map(IndentStyle::Space),
    }
}

fn as_int(obj: &Object) -> Option<i64> {
    i64::try_from(obj.clone()).ok()
}

/// Detect on read and on `FileType` (so an ftplugin doesn't undo it), and on
/// the first write of a buffer that had nothing to detect yet (a new file).
pub fn setup_indent_autocmds() -> Result<(), nvim_oxi::Error> {
    let group_opts = CreateAugroupOpts::builder().clear(true).build();
    let group_id = api::create_augroup("ABSTRACT_INDENT", &group_opts)?;

    let on_change = CreateAutocmdOpts::builder()
        .group(group_id)
        .callback(safe_wrap!(|args: AutocmdCallbackArgs| -> nvim_oxi::Result<bool> {
            if let Err(e) = detect_and_apply(args.buffer, false) {
                tracing::warn!("indent: {e}");
            }
            Ok(false)
        }))
        .build();
    api::create_autocmd([Events::BufReadPost.as_ref(), Events::FileType.as_ref()], &on_change)?;

    let on_write = CreateAutocmdOpts::builder()
        .group(group_id)
        .callback(safe_wrap!(|args: AutocmdCallbackArgs| -> nvim_oxi::Result<bool> {
            if let Err(e) = detect_and_apply(args.buffer, true) {
                tracing::warn!("indent: {e}");
            }
            Ok(false)
        }))
        .build();
    api::create_autocmd([Events::BufWritePost.as_ref()], &on_write)?;

    Ok(())
}
