//! The lists some keys have: registers, marks, spelling.

use mlua::{Function, Table};
use wl_nvim::lua::{lua, vim_fn};
use wl_nvim::vimscript;
use wp_ui::Result;

use crate::tree::{Entry, Kind, List};

const REGISTERS: &[(char, &str)] = &[
    ('*', "Selection clipboard"),
    ('+', "System clipboard"),
    ('"', "Last deleted, changed or yanked"),
    ('-', "Last deleted, less than a line"),
    (':', "Last command"),
    ('.', "Last inserted text"),
    ('%', "Current file"),
    ('/', "Last search"),
    ('#', "Alternate file"),
    ('=', "Result of an expression"),
    ('_', "Black hole"),
];

const MARKS: &[(char, &str)] = &[
    ('^', "Last insert"),
    ('.', "Last change"),
    ('"', "Where the file was left"),
    ('\'', "Before the last jump"),
    ('`', "Before the last jump"),
    ('[', "Start of the last change or yank"),
    (']', "End of the last change or yank"),
    ('<', "Start of the last selection"),
    ('>', "End of the last selection"),
];

/// For as many words as there are.
const CHOICES: &str = "1234567890abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// As much of a text as could ever be shown.
const VALUE_CHARS: usize = 200;

/// The keys of `list` after `keys`.
pub fn entries(list: List, keys: &[String]) -> Result<Vec<Entry>> {
    let items = match list {
        List::Registers => registers()?,
        List::Marks => marks()?,
        List::Spelling => spelling()?,
    };
    let entry = |(key, desc, value): (char, String, String)| {
        let mut all = keys.to_vec();
        all.push(name(key));
        let value = one_line(&value);
        Entry { keys: all, desc, value, kind: Kind::Item }
    };
    Ok(items.into_iter().map(entry).collect())
}

/// A text on one line, control characters as Neovim shows them (`^R`).
fn one_line(text: &str) -> String {
    let mut out = String::new();
    for c in text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(VALUE_CHARS) {
        match u8::try_from(c) {
            Ok(b) if b.is_ascii_control() => out.extend(['^', (b ^ 0x40) as char]),
            _ => out.push(c),
        }
    }
    out
}

/// A character, as `keytrans()` names it.
fn name(key: char) -> String {
    match key {
        '<' => "<lt>".into(),
        '|' => "<Bar>".into(),
        _ => key.into(),
    }
}

fn describe(list: &[(char, &str)], key: char) -> String {
    list.iter().find(|(k, _)| *k == key).map(|(_, desc)| desc.to_string()).unwrap_or_default()
}

fn registers() -> Result<Vec<(char, String, String)>> {
    // Reading the clipboard from a terminal may ask, or hang.
    let osc52 =
        vimscript::eval::<String>("get(get(g:, 'clipboard', {}), 'name', '')").is_ok_and(|n| n.contains("OSC 52"));
    let mut out = Vec::new();
    let getreg: Function = vim_fn("fn.getreg")?;
    for key in REGISTERS.iter().map(|(k, _)| *k).chain('a'..='z').chain('0'..='9') {
        let clipboard = matches!(key, '*' | '+');
        // `1`: the expression itself, not its result.
        let value = match clipboard && osc52 {
            true => "(not read)".into(),
            false => match getreg.call::<mlua::String>((key.to_string(), 1)) {
                Ok(text) => text.to_string_lossy().to_string(),
                Err(_) => continue,
            },
        };
        if !value.trim().is_empty() || key == '=' || key == '_' {
            out.push((key, describe(REGISTERS, key), value));
        }
    }
    Ok(out)
}

/// The buffer's, then those of all files.
fn marks() -> Result<Vec<(char, String, String)>> {
    const LIST: &str = r#"
        local buf, out = vim.api.nvim_get_current_buf(), {}
        for _, list in ipairs({ vim.fn.getmarklist(buf), vim.fn.getmarklist() }) do
            for _, mark in ipairs(list) do
                local in_buf, line = mark.pos[1], nil
                if in_buf ~= 0 and vim.api.nvim_buf_is_loaded(in_buf) then
                    line = vim.api.nvim_buf_get_lines(in_buf, mark.pos[2] - 1, mark.pos[2], false)[1]
                end
                local file = mark.file and vim.fn.fnamemodify(mark.file, ":p:~:.")
                out[#out + 1] = { mark.mark:sub(2), mark.pos[2], file or "", line or "" }
            end
        end
        return out
    "#;
    let list: Vec<Table> = lua().load(LIST).set_name("=keys/marks").eval()?;
    let mut out = Vec::new();
    for mark in list {
        let name: String = mark.get(1)?;
        let Some(key) = name.chars().next() else { continue };
        let (line, file, text): (i64, String, mlua::String) = (mark.get(2)?, mark.get(3)?, mark.get(4)?);
        let known = describe(MARKS, key);
        let desc = if known.is_empty() { file } else { known };
        out.push((key, desc, format!("{line}: {}", text.to_string_lossy().trim())));
    }
    Ok(out)
}

/// Words like the one at the cursor; none when Neovim would rather say why.
fn spelling() -> Result<Vec<(char, String, String)>> {
    const SUGGEST: &str = r#"
        local max = ...
        if vim.v.count > 0 or not vim.wo.spell then
            return {}
        end
        local word = vim.fn.expand("<cword>")
        local bad = vim.fn.spellbadword(word)
        return vim.fn.spellsuggest(bad[1] ~= "" and bad[1] or word, max, bad[2] == "caps")
    "#;
    let max = crate::config().spelling_suggestions;
    let words: Vec<String> = lua().load(SUGGEST).set_name("=keys/spelling").call(max)?;
    Ok(CHOICES.chars().zip(words).map(|(key, word)| (key, word, String::new())).collect())
}

/// The keys that take the word a key of [`List::Spelling`] stands for.
pub fn spelling_keys(key: &str) -> Option<String> {
    let at = CHOICES.find(key).filter(|_| key.len() == 1)?;
    Some(format!("{}z=", at + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_fits_on_a_line() {
        assert_eq!(one_line("  a\n\tb\u{12}c\u{7f} "), "a b^Rc^?");
    }

    #[test]
    fn the_word_of_a_key() {
        assert_eq!(spelling_keys("1").as_deref(), Some("1z="));
        assert_eq!(spelling_keys("0").as_deref(), Some("10z="));
        assert_eq!(spelling_keys("b").as_deref(), Some("12z="));
        assert_eq!(spelling_keys("<CR>"), None);
        assert_eq!(spelling_keys("?"), None);
    }
}
