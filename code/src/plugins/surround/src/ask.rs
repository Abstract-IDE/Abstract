//! Asking which surround. Waits for the answer (`getcharstr()`, `input()`):
//! an operator stays one command, for `.`, for `u` and in macros.

use wl_nvim::{Dict, vimscript};

use crate::change::Delims;
use crate::config::Config;
use crate::find::Target;

/// A character typed; `None` when it is a control or a special key
/// (`<Esc>`), or interrupted.
pub fn character() -> Option<char> {
    // Show what is highlighted; the cursor stays where it is.
    let _ = vimscript::command("redraw");
    let mut opts = Dict::new();
    opts.insert("cursor", "keep");
    let typed: String = vimscript::call("getcharstr", (-1, opts)).ok()?;
    let mut chars = typed.chars();
    let c = chars.next().filter(|c| !c.is_control() && *c != char::REPLACEMENT_CHARACTER)?;
    chars.next().is_none().then_some(c)
}

/// A line typed; `None` when cancelled, or empty.
fn line(prompt: &str) -> Option<String> {
    let mut opts = Dict::new();
    opts.insert("prompt", prompt);
    let typed: String = vimscript::call("input", (opts,)).ok()?;
    Some(typed).filter(|t| !t.trim().is_empty())
}

/// The name and the attributes of a tag, however it is typed (`<a href>`).
pub fn tag() -> Option<String> {
    let typed = line("Tag: ")?;
    let typed = typed.trim().trim_start_matches('<').trim_end_matches('>').trim();
    (!typed.is_empty()).then(|| typed.to_string())
}

pub fn function() -> Option<String> {
    Some(line("Function: ")?.trim().trim_end_matches('(').to_string())
}

/// `<a href="..">` and `</a>`.
pub fn tag_delims(tag: &str) -> Delims {
    let name = tag.split_whitespace().next().unwrap_or_default();
    Delims::new(format!("<{tag}>"), format!("</{name}>"))
}

fn both() -> Option<Delims> {
    Some(Delims::new(line("Left: ")?, line("Right: ")?))
}

fn is_bracket(c: char) -> Option<(char, char, bool)> {
    Some(match c {
        '(' => ('(', ')', true),
        ')' => ('(', ')', false),
        '[' => ('[', ']', true),
        ']' => ('[', ']', false),
        '{' => ('{', '}', true),
        '}' => ('{', '}', false),
        '<' => ('<', '>', true),
        '>' => ('<', '>', false),
        _ => return None,
    })
}

/// What `c` puts around a text; `None` when the rest has to be asked.
fn plain_delims(c: char, config: &Config) -> Option<Delims> {
    if let Some(own) = config.surrounds.get(&c) {
        return Some(own.clone());
    }
    if let Some((open, close, space)) = is_bracket(c) {
        let space = if space { " " } else { "" };
        return Some(Delims::new(format!("{open}{space}"), format!("{space}{close}")));
    }
    (!matches!(c, 't' | 'T' | 'f' | 'i')).then(|| Delims::new(c, c))
}

/// What `c` puts around a text, asking for the rest of it.
pub fn delims(c: char, config: &Config) -> Option<Delims> {
    let c = config.aliases.get(&c).and_then(|of| of.first().copied()).unwrap_or(c);
    plain_delims(c, config).or_else(|| match c {
        'f' => Some(Delims::new(format!("{}(", function()?), ")")),
        'i' => both(),
        _ => Some(tag_delims(&tag()?)),
    })
}

/// What `c` finds; `None` when the rest has to be asked.
fn plain_target(c: char, config: &Config) -> Option<Target> {
    if let Some(own) = config.surrounds.get(&c) {
        return Some(Target::Texts(own.left.clone(), own.right.clone()));
    }
    if let Some((open, close, space)) = is_bracket(c) {
        return Some(Target::Bracket { open, close, space });
    }
    Some(match c {
        't' | 'T' => Target::Tag,
        'f' => Target::Call,
        '"' | '\'' | '`' => Target::Quote(c),
        'i' => return None,
        c => Target::Char(c),
    })
}

/// What `c` finds, asking for the rest of it.
pub fn targets(c: char, config: &Config) -> Option<Vec<Target>> {
    let of = config.aliases.get(&c).map_or_else(|| vec![c], Vec::clone);
    of.into_iter()
        .map(|c| plain_target(c, config).or_else(|| both().map(|d| Target::Texts(d.left, d.right))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_character_means() {
        let mut config = Config::default();
        config.surrounds.insert('*', Delims::new("**", "**"));
        let d = |c| plain_delims(c, &config);
        assert_eq!(d('('), Some(Delims::new("( ", " )")));
        assert_eq!(d(')'), Some(Delims::new("(", ")")));
        assert_eq!(d('*'), Some(Delims::new("**", "**")));
        assert_eq!(d('_'), Some(Delims::new("_", "_")));
        assert_eq!(d('t'), None);
        let t = |c| plain_target(c, &config);
        assert_eq!(t('`'), Some(Target::Quote('`')));
        assert_eq!(t('*'), Some(Target::Texts("**".into(), "**".into())));
        assert_eq!(t('i'), None);
        assert_eq!(tag_delims("a href=\"x\""), Delims::new("<a href=\"x\">", "</a>"));
    }
}
