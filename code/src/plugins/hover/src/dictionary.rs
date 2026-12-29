//! What an English word means, from <https://dictionaryapi.dev> (free, no
//! key). Only the word is sent, and only when this source is shown.

use std::rc::Rc;

use mlua::Table;
use wl_nvim::lua::{self, vim_fn};
use wp_ui::Result;

use crate::popup::Content;

const API: &str = "https://api.dictionaryapi.dev/api/v2/entries/en/";
/// Definitions of each of a word's meanings (as a noun, a verb…).
const DEFINITIONS: usize = 4;

/// Whether `word` could be looked up: letters, and spelled right.
pub fn knows(word: &str) -> bool {
    is_word(word)
        && vim_fn("spell.check")
            .and_then(|check| Ok(check.call::<Table>(word)?))
            .is_ok_and(|mistakes| mistakes.raw_len() == 0)
}

pub fn ask(word: &str, answer: Rc<dyn Fn(Option<Content>)>) -> Result<()> {
    let l = lua::lua();
    let command = ["curl", "--silent", "--fail", "--max-time", "8", &format!("{API}{word}")];
    let word = word.to_string();
    let done = l.create_function(move |_, result: Table| {
        let code: i32 = result.get("code")?;
        let out: Option<String> = result.get("stdout").ok();
        let content = match code {
            0 => out.and_then(|json| entries(&json)).map(Content::Markdown),
            // Not found.
            22 => None,
            _ => Some(Content::Text(vec!["The dictionary can't be reached".into()])),
        };
        let content = content.or_else(|| Some(Content::Text(vec![format!("No definition of “{word}”")])));
        // A fast event: windows can't be made here.
        let answer = answer.clone();
        lua::schedule(move || answer(content)).map_err(mlua::Error::external)
    })?;
    let opts = l.create_table()?;
    opts.set("text", true)?;
    vim_fn("system")?.call::<mlua::Value>((command.to_vec(), opts, done))?;
    Ok(())
}

fn is_word(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphabetic())
        && word.chars().all(|c| c.is_ascii_alphabetic() || matches!(c, '-' | '\''))
}

/// The API's answer as markdown: each meaning with its definitions.
fn entries(json: &str) -> Option<Vec<String>> {
    let json: serde_json::Value = serde_json::from_str(json).ok()?;
    let mut lines = Vec::new();
    for entry in json.as_array()? {
        let text = |v: &serde_json::Value, key: &str| v[key].as_str().map(|s| s.replace(['\n', '\r'], " "));
        if lines.is_empty() {
            let phonetic = text(entry, "phonetic").map(|p| format!(" {p}")).unwrap_or_default();
            lines.push(format!("**{}**{phonetic}", text(entry, "word")?));
        }
        for meaning in entry["meanings"].as_array().into_iter().flatten() {
            lines.push(String::new());
            lines.push(format!("*{}*", text(meaning, "partOfSpeech").unwrap_or_default()));
            let definitions = meaning["definitions"].as_array().into_iter().flatten().take(DEFINITIONS);
            for (n, d) in definitions.enumerate() {
                lines.push(format!("{}. {}", n + 1, text(d, "definition")?));
                if let Some(example) = text(d, "example") {
                    lines.push(format!("   “{example}”"));
                }
            }
        }
    }
    (lines.len() > 1).then_some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_letters() {
        assert!(is_word("don't") && is_word("well-known") && is_word("Word"));
        assert!(!is_word("") && !is_word("-x") && !is_word("snake_case") && !is_word("a/b") && !is_word("é"));
    }

    #[test]
    fn an_answer_becomes_markdown() {
        let json = r#"[{"word":"run","phonetic":"/ɹʌn/","meanings":[
            {"partOfSpeech":"verb","definitions":[{"definition":"To move\nfast.","example":"I run."},{"definition":"To go."}]}]},
            {"word":"run","meanings":[{"partOfSpeech":"noun","definitions":[{"definition":"A trip."}]}]}]"#;
        let expected = "**run** /ɹʌn/||*verb*|1. To move fast.|   “I run.”|2. To go.||*noun*|1. A trip.";
        assert_eq!(entries(json).unwrap().join("|"), expected);
        assert_eq!(entries("[]"), None);
        assert_eq!(entries(r#"{"title":"No Definitions Found"}"#), None);
        assert_eq!(entries("<html>"), None);
    }
}
