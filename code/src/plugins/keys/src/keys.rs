//! Keys as text: Neovim's `<>` notation (`keytrans()`), taken apart and
//! shown.

/// The keys of `keys`, one by one: `<Space>ff` is `<Space>`, `f`, `f`.
pub fn split(keys: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = keys;
    while let Some(first) = rest.chars().next() {
        let len = match rest.find('>') {
            // A bare `<` is written `<lt>`.
            Some(end) if first == '<' && end > 1 => end + 1,
            _ => first.len_utf8(),
        };
        let (key, after) = rest.split_at(len);
        out.push(key.into());
        rest = after;
    }
    out
}

/// A key with a modifier, and that modifier.
pub fn modified(key: &str) -> Option<(char, &str)> {
    let inner = key.strip_prefix('<')?.strip_suffix('>')?;
    let (modifier, rest) = inner.split_once('-')?;
    let mut chars = modifier.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !rest.is_empty() => Some((c, rest)),
        _ => None,
    }
}

const ICONS: &[(&str, &str)] = &[
    ("Up", "\u{f062}"),
    ("Down", "\u{f063}"),
    ("Left", "\u{f060}"),
    ("Right", "\u{f061}"),
    ("C", "\u{f0634}"),
    ("M", "\u{f0635}"),
    ("D", "\u{f0633}"),
    ("S", "\u{f0636}"),
    ("CR", "\u{f0311}"),
    ("Esc", "\u{f12b7}"),
    ("ScrollWheelDown", "\u{f1550}"),
    ("ScrollWheelUp", "\u{f1551}"),
    ("NL", "\u{f0311}"),
    ("BS", "\u{f006e}"),
    ("Space", "\u{f1050}"),
    ("Tab", "\u{f0312}"),
    ("F1", "\u{f12ab}"),
    ("F2", "\u{f12ac}"),
    ("F3", "\u{f12ad}"),
    ("F4", "\u{f12ae}"),
    ("F5", "\u{f12af}"),
    ("F6", "\u{f12b0}"),
    ("F7", "\u{f12b1}"),
    ("F8", "\u{f12b2}"),
    ("F9", "\u{f12b3}"),
    ("F10", "\u{f12b4}"),
    ("F11", "\u{f12b5}"),
    ("F12", "\u{f12b6}"),
];

fn icon(name: &str) -> Option<&'static str> {
    ICONS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, icon)| *icon)
}

/// A key as it is shown: with an icon for what has no character.
pub fn look(key: &str) -> String {
    if let Some((modifier, rest)) = modified(key) {
        let modifier = modifier.to_string();
        let rest = match rest {
            // `<C-W>` is Ctrl and w: Neovim has no other.
            _ if modifier == "C" && rest.len() == 1 => rest.to_lowercase(),
            _ if rest.chars().count() == 1 => rest.into(),
            _ => look(&format!("<{rest}>")),
        };
        return format!("{} {rest}", icon(&modifier).unwrap_or(&modifier));
    }
    match key {
        "<lt>" => "<".into(),
        "<Bar>" => "|".into(),
        "<Bslash>" => "\\".into(),
        _ => match key.strip_prefix('<').and_then(|k| k.strip_suffix('>')) {
            Some(name) if !name.is_empty() => icon(name).unwrap_or(name).into(),
            _ => key.into(),
        },
    }
}

/// Several, one after another.
pub fn look_all<'a>(keys: impl IntoIterator<Item = &'a String>) -> String {
    let mut out = String::new();
    for key in keys {
        let look = look(key);
        // Icons need room.
        let wide = |s: &str| !s.is_ascii();
        if !out.is_empty() && (wide(&look) || out.chars().last().is_some_and(|c| !c.is_ascii())) {
            out.push(' ');
        }
        out.push_str(&look);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_taken_apart() {
        assert_eq!(split("<Space>ff"), ["<Space>", "f", "f"]);
        assert_eq!(split("<M-q><M-S-t>é<lt>"), ["<M-q>", "<M-S-t>", "é", "<lt>"]);
        assert_eq!(split("g>"), ["g", ">"]);
        assert_eq!(split("<M->>x"), ["<M->", ">", "x"]);
        assert!(split("").is_empty());
    }

    #[test]
    fn keys_are_shown() {
        assert_eq!(look("a"), "a");
        assert_eq!(look("<lt>"), "<");
        assert_eq!(look("<C-W>"), "\u{f0634} w");
        assert_eq!(look("<M-W>"), "\u{f0635} W");
        assert_eq!(look("<C-Space>"), "\u{f0634} \u{f1050}");
        assert_eq!(look("<Home>"), "Home");
        assert_eq!(look_all(&split("<Space>lw")), "\u{f1050} lw");
        assert_eq!(look_all(&split("gc")), "gc");
    }
}
