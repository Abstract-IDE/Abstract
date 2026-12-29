//! Reading a help page (`:h help-writing`): what its markup is, line by line.

use std::ops::Range;

/// What a piece of a line is. Ranges (see [`Item`]) take the markup in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// `*tag*`: a place links go to.
    Tag,
    /// `|tag|`
    Link,
    /// `'option'`
    Option,
    /// `` `code` ``
    Code,
    /// `{argument}`
    Argument,
    /// `<CR>`, `CTRL-X`
    Key,
    Note,
    Warning,
    Deprecated,
    Url,
}

impl Kind {
    /// Whether its first and last characters are only markup.
    pub fn is_wrapped(self) -> bool {
        matches!(self, Kind::Tag | Kind::Link | Kind::Code | Kind::Argument)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub at: Range<usize>,
}

/// What a line is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Text(Vec<Item>),
    /// `=====`, above a chapter, or `-----`, above a section.
    Rule {
        chapter: bool,
    },
    /// The title under a rule.
    Heading {
        chapter: bool,
        items: Vec<Item>,
    },
    /// Opens a code block: `>`, or `>lua`, at `mark`. What is before it is
    /// text.
    Open {
        mark: Range<usize>,
        language: Option<String>,
        items: Vec<Item>,
    },
    Block,
    /// `<` in the first column, closing a block. More text may follow it.
    Close(Vec<Item>),
    /// `vim:tw=78:…`
    Modeline,
}

pub fn parse<S: AsRef<str>>(lines: &[S]) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::with_capacity(lines.len());
    let mut in_block = false;
    for (n, line) in lines.iter().enumerate() {
        let line = line.as_ref();
        if in_block {
            // Text in the first column ends it, `<` or not.
            match line.chars().next() {
                None | Some(' ' | '\t') => {
                    rows.push(Row::Block);
                    continue;
                },
                Some('<') => {
                    in_block = false;
                    let mut items = items(line.get(1..).unwrap_or_default());
                    items.iter_mut().for_each(|i| i.at = i.at.start + 1..i.at.end + 1);
                    // Which may open the next.
                    if let Some((mark, language)) = opens(line) {
                        in_block = true;
                        items.retain(|i| i.at.end <= mark.start);
                        rows.push(Row::Open { mark, language, items });
                    } else {
                        rows.push(Row::Close(items));
                    }
                    continue;
                },
                Some(_) => in_block = false,
            }
        }
        if let Some(chapter) = rule(line) {
            rows.push(Row::Rule { chapter });
        } else if let Some((mark, language)) = opens(line) {
            in_block = true;
            let items = items(&line[..mark.start]);
            rows.push(Row::Open { mark, language, items });
        } else if let Some(&Row::Rule { chapter }) = rows.last().filter(|_| !line.trim().is_empty()) {
            rows.push(Row::Heading { chapter, items: items(line) });
        } else if n + 5 >= lines.len() && is_modeline(line) {
            rows.push(Row::Modeline);
        } else {
            rows.push(Row::Text(items(line)));
        }
    }
    rows
}

fn rule(line: &str) -> Option<bool> {
    let line = line.trim_end();
    let first = line.chars().next().filter(|c| matches!(c, '=' | '-'))?;
    (line.len() >= 10 && line.chars().all(|c| c == first)).then_some(first == '=')
}

fn is_modeline(line: &str) -> bool {
    let line = line.trim_start();
    ["vim:", "vi:", "ex:"].iter().any(|m| line.starts_with(m))
}

/// The `>` (and language) at the end of a line that opens a code block.
fn opens(line: &str) -> Option<(Range<usize>, Option<String>)> {
    let line = line.trim_end();
    let start = line.rfind('>')?;
    let language = &line[start + 1..];
    if !language.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        return None;
    }
    if !(start == 0 || line[..start].ends_with([' ', '\t'])) {
        return None;
    }
    Some((start..line.len(), (!language.is_empty()).then(|| language.to_string())))
}

/// The markup in a line of text, in order; no two overlap.
fn items(line: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let mut at = 0;
    let mut before = ' ';
    while let Some(c) = line[at..].chars().next() {
        let rest = &line[at..];
        if let Some((kind, len)) = item(rest, before) {
            items.push(Item { kind, at: at..at + len });
            at += len;
            before = line[..at].chars().next_back().unwrap_or(' ');
        } else {
            at += c.len_utf8();
            before = c;
        }
    }
    items
}

/// The markup `rest` starts with, and its length. `before` is the character
/// before it.
fn item(rest: &str, before: char) -> Option<(Kind, usize)> {
    let word_start = !before.is_alphanumeric() && before != '_';
    match rest.chars().next()? {
        '*' if before.is_whitespace() => {
            let len = wrapped(rest, '*')?;
            let after = rest[len..].chars().next();
            after.is_none_or(char::is_whitespace).then_some((Kind::Tag, len))
        },
        '|' if before != '|' && word_start => Some((Kind::Link, wrapped(rest, '|')?)),
        '`' if before != '`' && word_start => {
            let len = rest[1..].find('`').filter(|n| *n > 0)? + 2;
            Some((Kind::Code, len))
        },
        '{' => {
            let len = rest.find('}')? + 1;
            let name = &rest[1..len - 1];
            let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '.' || c == '#')
                && !name.contains(|c: char| c.is_whitespace() || matches!(c, '{' | '"' | '\''));
            named.then_some((Kind::Argument, len))
        },
        '\'' if word_start => {
            let len = rest[1..].find('\'')? + 2;
            let name = &rest[1..len - 1];
            let named = match name.strip_prefix("t_") {
                Some(code) => code.len() == 2,
                None => name.len() >= 2 && name.chars().all(|c| c.is_ascii_lowercase()),
            };
            let after = rest[len..].chars().next();
            (named && !after.is_some_and(char::is_alphanumeric)).then_some((Kind::Option, len))
        },
        '<' => key(rest).map(|len| (Kind::Key, len)),
        'C' if word_start => control(rest).map(|len| (Kind::Key, len)),
        'h' if word_start && ["http://", "https://"].iter().any(|s| rest.starts_with(s)) => {
            let len = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '|'));
            // What ends the sentence, or the brackets it is in, isn't its.
            let mut url = &rest[..len.unwrap_or(rest.len())];
            while let Some(last) = url.chars().next_back() {
                let unopened = |open, close| last == close && url.matches(open).count() < url.matches(close).count();
                if !matches!(last, '.' | ',' | ';' | ':' | '\'') && !unopened('(', ')') && !unopened('[', ']') {
                    break;
                }
                url = &url[..url.len() - last.len_utf8()];
            }
            Some((Kind::Url, url.len()))
        },
        'N' | 'W' | 'D' if word_start => {
            const NOTES: [(&str, Kind); 7] = [
                ("Note:", Kind::Note),
                ("NOTE:", Kind::Note),
                ("Notes:", Kind::Note),
                ("Warning:", Kind::Warning),
                ("WARNING:", Kind::Warning),
                ("Deprecated:", Kind::Deprecated),
                ("DEPRECATED:", Kind::Deprecated),
            ];
            NOTES.iter().find(|(text, _)| rest.starts_with(text)).map(|(text, kind)| (*kind, text.len()))
        },
        _ => None,
    }
}

/// The length of `*text*`: no spaces in it, and something.
fn wrapped(rest: &str, mark: char) -> Option<usize> {
    let end = rest[1..].find(|c: char| c == mark || c.is_whitespace())?;
    (end > 0 && rest[1 + end..].starts_with(mark)).then_some(end + 2)
}

/// `<CR>`, `<C-x>`, `<S-Up>`, `<F1>`, `<lt>`, `<LeftMouse>`.
fn key(rest: &str) -> Option<usize> {
    let len = rest[1..].find('>')? + 2;
    // `<C->>`: the key is `>`.
    let len = if rest[..len].ends_with("->") && rest[len..].starts_with('>') { len + 1 } else { len };
    let name = &rest[1..len - 1];
    let modified = name.split_once('-').is_some_and(|(m, key)| m.len() == 1 && !key.is_empty());
    let named = name.starts_with(|c: char| c.is_ascii_uppercase()) && name.chars().all(|c| c.is_ascii_alphanumeric());
    let known = matches!(name, "lt" | "leader" | "localleader" | "k0");
    let plain = !name.contains(char::is_whitespace);
    (plain && (modified || (named && name.len() > 1) || known)).then_some(len)
}

/// `CTRL-X`, `CTRL-SHIFT-X`, `CTRL-<PageUp>`, `CTRL-{char}`.
fn control(rest: &str) -> Option<usize> {
    let start = "CTRL-".len();
    let mut after = rest.strip_prefix("CTRL-")?;
    let mut len = start;
    if let Some(more) = after.strip_prefix("SHIFT-") {
        after = more;
        len += "SHIFT-".len();
    }
    if after.starts_with('<') {
        return Some(len + key(after)?);
    }
    if after.starts_with('{') {
        return Some(len + after.find('}')? + 1);
    }
    if after.starts_with("Break") {
        return Some(len + "Break".len());
    }
    let c = after.chars().next().filter(|c| !c.is_whitespace())?;
    Some(len + c.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(line: &str) -> Vec<(Kind, &str)> {
        items(line).into_iter().map(|i| (i.kind, &line[i.at])).collect()
    }

    #[test]
    fn tags_and_links() {
        assert_eq!(found("Title\t*a.b* *c()*"), [(Kind::Tag, "*a.b*"), (Kind::Tag, "*c()*")]);
        assert_eq!(found("see |a-b|, (|c|)."), [(Kind::Link, "|a-b|"), (Kind::Link, "|c|")]);
        assert_eq!(found("2*3*4 * a * ** a || b |a b|"), []);
        assert_eq!(found("*a*b"), []);
    }

    #[test]
    fn options_code_and_arguments() {
        assert_eq!(found("set 'tw' or 't_Co' don't 'a' 'Not'"), [(Kind::Option, "'tw'"), (Kind::Option, "'t_Co'")]);
        assert_eq!(found("run `a b|c|` now ``"), [(Kind::Code, "`a b|c|`")]);
        assert_eq!(found(":e {file} {} { a = 1 }"), [(Kind::Argument, "{file}")]);
    }

    #[test]
    fn keys() {
        let line = "<CR> <C-x> <C->> <S-F1> <lt> <a> <b> CTRL-V CTRL-SHIFT-V CTRL-<Up> xCTRL-V a < b > <Not a key>";
        let keys = ["<CR>", "<C-x>", "<C->>", "<S-F1>", "<lt>", "CTRL-V", "CTRL-SHIFT-V", "CTRL-<Up>"];
        assert_eq!(found(line).into_iter().map(|(_, k)| k).collect::<Vec<_>>(), keys);
    }

    #[test]
    fn notes_and_urls() {
        assert_eq!(found("Note: x Warning: Footnote:"), [(Kind::Note, "Note:"), (Kind::Warning, "Warning:")]);
        assert_eq!(found("(see https://a.b/c_(d).)"), [(Kind::Url, "https://a.b/c_(d)")]);
        assert_eq!(found("https://a.b/c."), [(Kind::Url, "https://a.b/c")]);
    }

    #[test]
    fn headings_and_rules() {
        let rows = parse(&["==========", "1. A\t*a*", "", "----------", "", "text", "---"]);
        let tag = Item { kind: Kind::Tag, at: 5..8 };
        assert_eq!(rows[0], Row::Rule { chapter: true });
        assert_eq!(rows[1], Row::Heading { chapter: true, items: vec![tag] });
        assert_eq!(rows[3], Row::Rule { chapter: false });
        assert!(rows[4..].iter().all(|r| *r == Row::Text(vec![])));
    }

    #[test]
    fn code_blocks() {
        let lines = [
            "Like |this|: >lua",
            "    |not a link|",
            "",
            "\tx",
            "< and |on|",
            ">",
            " a",
            "done `x`",
            "a > b",
            "<CR> >vim",
            "  y",
            "< again: >",
            "  z",
        ];
        let rows = parse(&lines);
        assert!(matches!(&rows[0], Row::Open { mark, language: Some(l), items }
            if *mark == (13..17) && l == "lua" && items.len() == 1));
        assert_eq!(rows[1..4], [Row::Block, Row::Block, Row::Block]);
        assert_eq!(rows[4], Row::Close(vec![Item { kind: Kind::Link, at: 6..10 }]));
        assert!(matches!(&rows[5], Row::Open { language: None, .. }));
        assert_eq!(rows[6], Row::Block);
        assert_eq!(rows[7], Row::Text(vec![Item { kind: Kind::Code, at: 5..8 }]));
        assert_eq!(rows[8], Row::Text(vec![]));
        assert!(matches!(&rows[9], Row::Open { language: Some(l), items, .. } if l == "vim" && items.len() == 1));
        assert_eq!(rows[10], Row::Block);
        assert!(matches!(&rows[11], Row::Open { language: None, .. }));
        assert_eq!(rows[12], Row::Block);
    }

    #[test]
    fn the_modeline_is_at_the_end() {
        assert_eq!(parse(&["x", " vim:tw=78:ts=8:"])[1], Row::Modeline);
        assert_eq!(parse(&["vim:x", "", "", "", "", ""])[0], Row::Text(vec![]));
    }
}
