//! The insert-mode mappings. Each decides under the text lock and answers
//! with the keys to type, so the change is part of the insert: `u` and `.`
//! treat it like any typing.

use wl_nvim::keymap::{self, KeymapOpts, Mode};
use wl_nvim::{Buffer, Buftype, Window, editor, vimscript};

use crate::config::Config;
use crate::pairs::{self, Text, Typed};

/// Expands an abbreviation before the cursor: typing a mapped character
/// no longer does.
const ABBREVIATION: &str = "<C-]>";

/// A move within the line that doesn't start a new insert (`i_CTRL-G_U`).
const LEFT: &str = "<C-g>U<Left>";
const RIGHT: &str = "<C-g>U<Right>";

/// The characters `config` maps.
fn characters(config: &Config) -> Vec<char> {
    let mut chars: Vec<char> = config.brackets.iter().flat_map(|&(open, close)| [open, close]).collect();
    chars.extend(&config.quotes);
    // The last one of `<!--`.
    chars.push('-');
    chars.sort_unstable();
    chars.dedup();
    chars
}

/// Text as keys: `<` starts a key's name.
fn escape(text: &str) -> String {
    text.replace('<', "<lt>")
}

/// Map the keys; the ones mapped are returned, for [`unmap`].
pub fn map(config: &Config) -> wl_nvim::Result<Vec<String>> {
    let mut mapped = Vec::new();
    let mut set = |lhs: String, desc: String, f: Box<dyn Fn() -> String>| -> wl_nvim::Result<()> {
        let opts = KeymapOpts { silent: true, desc: Some(desc), ..Default::default() };
        keymap::set_expr(Mode::Insert, &lhs, &opts, f)?;
        mapped.push(lhs);
        Ok(())
    };
    for c in characters(config) {
        let config = config.clone();
        let key = escape(&c.to_string());
        set(key.clone(), format!("Autopairs {c}"), Box::new(move || character(c, &key, &config)))?;
    }
    if config.cr {
        let config = config.clone();
        set("<CR>".into(), "Autopairs <CR>".into(), Box::new(move || enter(&config)))?;
    }
    if config.bs {
        let config = config.clone();
        set("<BS>".into(), "Autopairs <BS>".into(), Box::new(move || backspace(&config)))?;
    }
    Ok(mapped)
}

pub fn unmap(keys: &[String]) {
    for lhs in keys {
        // Unmapped, or mapped to something else, meanwhile: nothing to do.
        let _ = keymap::del(Mode::Insert, lhs);
    }
}

/// What `f` makes of the text around the cursor; `None` where pairs are off.
fn at_cursor<T>(config: &Config, f: impl FnOnce(Text) -> T) -> Option<T> {
    // Not in Replace mode: a closing one would overwrite the text.
    if !editor::mode().starts_with('i') {
        return None;
    }
    let buf = Buffer::current();
    if buf.var::<bool>("autopairs").is_ok_and(|on| !on) {
        return None;
    }
    let filetype: String = buf.option("filetype").ok()?;
    if config.ignore_filetypes.contains(&filetype) {
        return None;
    }
    // Prompts: what is typed there is a name or a pattern, not code.
    match buf.buftype().ok()? {
        Buftype::Prompt | Buftype::Terminal => return None,
        Buftype::Nofile if filetype.is_empty() => return None,
        _ => {},
    }
    let (row, col) = Window::current().cursor().ok()?;
    let line = buf.line(row.checked_sub(1)?).ok()??;
    let (before, after) = line.split_at_checked(col)?;
    Some(f(Text { before, after, filetype: &filetype }))
}

fn character(c: char, key: &str, config: &Config) -> String {
    match at_cursor(config, |text| pairs::typed(text, c, config)) {
        None | Some(Typed::Plain) => format!("{ABBREVIATION}{key}"),
        Some(Typed::Close(close)) => {
            format!("{ABBREVIATION}{key}{}{}", escape(&close), LEFT.repeat(close.chars().count()))
        },
        Some(Typed::Past) => RIGHT.into(),
    }
}

fn enter(config: &Config) -> String {
    // In Neovim's completion menu, it is the menu's.
    let menu = vimscript::call::<i64>("pumvisible", ()).is_ok_and(|v| v != 0);
    if !menu && at_cursor(config, |text| pairs::opens_up(text, config)) == Some(true) {
        // The closing one on its own line, then a line above it, which `O`
        // indents. `<C-c>`, unlike `<Esc>`, leaves insert mode quietly.
        return "<C-g>u<CR><C-c>O".into();
    }
    if menu { "<CR>".into() } else { format!("{ABBREVIATION}<CR>") }
}

fn backspace(config: &Config) -> String {
    match at_cursor(config, |text| pairs::deletes_both(text, config)) {
        Some(true) => "<BS><Del>".into(),
        _ => "<BS>".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_is_mapped_once() {
        assert_eq!(characters(&Config::default()).iter().collect::<String>(), "\"'()-[]`{}");
        assert_eq!(escape("<!--"), "<lt>!--");
    }
}
