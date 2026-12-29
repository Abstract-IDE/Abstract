//! What a key does, from the text around the cursor. No Neovim here.

use crate::config::Config;

/// The cursor's line, split at the cursor.
#[derive(Clone, Copy, Debug)]
pub struct Text<'a> {
    pub before: &'a str,
    pub after: &'a str,
    pub filetype: &'a str,
}

/// What typing a character does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typed {
    /// Just types it.
    Plain,
    /// Types it, and this after the cursor.
    Close(String),
    /// Goes past the same character, already there.
    Past,
}

/// Filetypes where `"""` opens a string of its own.
const TRIPLE_DOUBLE: &[&str] = &[
    "python", "toml", "elixir", "julia", "kotlin", "scala", "sbt", "java", "swift", "cs", "groovy", "dart", "graphql",
];
const TRIPLE_SINGLE: &[&str] = &["python", "toml", "groovy", "dart"];

/// Filetypes where `'` rarely comes in pairs: quoting a form, a prime, the
/// two of a multi-line string.
const LONE_SINGLE: &[&str] =
    &["nix", "lisp", "scheme", "clojure", "fennel", "racket", "ocaml", "coq", "lean", "haskell", "tex", "plaintex"];
const LONE_BACKTICK: &[&str] = &["lisp", "scheme", "clojure", "fennel", "racket", "tex", "plaintex"];

/// Filetypes where a word before a `'` can be part of the string (`f'..'`).
const SINGLE_PREFIXED: &[&str] = &["python", "c", "cpp", "rust", "dart"];
const PREFIXES: &[&str] = &["r", "b", "f", "u", "c", "br", "rb", "fr", "rf", "cr", "L", "U", "u8", "R", "F", "B"];

/// Filetypes with `<!-- -->` comments.
const MARKUP: &[&str] = &["html", "xml", "markdown", "vue", "svelte", "astro"];

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Text<'_> {
    fn prev(&self) -> Option<char> {
        self.before.chars().next_back()
    }

    fn next(&self) -> Option<char> {
        self.after.chars().next()
    }

    /// Whether a backslash escapes what comes at the cursor.
    fn escaped(&self) -> bool {
        self.before.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1
    }

    fn is(&self, filetypes: &[&str]) -> bool {
        filetypes.contains(&self.filetype)
    }

    /// Whether `quote` is open at the cursor: an odd number of them before
    /// it on the line. Escaped ones and apostrophes (`don't`) don't count.
    fn open(&self, quote: char) -> bool {
        let mut open = false;
        let (mut last, mut escaped) = (None, false);
        let mut chars = self.before.chars().peekable();
        while let Some(c) = chars.next() {
            let apostrophe = quote == '\''
                && !open
                && last.is_some_and(is_word)
                && chars.peek().copied().or(self.next()).is_some_and(is_word)
                && !self.prefixed(last);
            if c == quote && !escaped && !apostrophe {
                open = !open;
            }
            escaped = c == '\\' && !escaped;
            last = Some(c);
        }
        open
    }

    /// Whether a `'` after `last` can start a string (`b'..'`).
    fn prefixed(&self, last: Option<char>) -> bool {
        self.is(SINGLE_PREFIXED) && last.is_some_and(|c| PREFIXES.iter().any(|p| p.ends_with(c)))
    }

    /// Whether the cursor is in a string of another quote, closed after it.
    fn in_other(&self, quote: char, config: &Config) -> bool {
        config.quotes.iter().any(|&q| q != quote && self.open(q) && self.after.contains(q))
    }

    /// Whether what follows the cursor leaves room for a closing character:
    /// not the start of a word, a string or a bracket, which is then what
    /// is being wrapped or called.
    fn room(&self, config: &Config) -> bool {
        match self.next() {
            None => true,
            // The end of the string the cursor is in, or the start of one.
            Some(c) if config.quotes.contains(&c) => self.open(c),
            Some(c) => !is_word(c) && !"$%.".contains(c) && !config.brackets.iter().any(|(open, _)| *open == c),
        }
    }

    /// `open`s before the cursor with no `close`, and `close`s after it with
    /// no `open`; in the same string as the cursor, or out of any.
    fn unmatched(&self, open: char, close: char) -> (usize, usize) {
        // The string each character is in: 0 out of any, else its number.
        let mut string = 0;
        let mut strings = 0;
        let mut escaped = false;
        let mut place = |c: char| {
            let at = string;
            if c == '"' && !escaped {
                if string == 0 {
                    strings += 1;
                    string = strings;
                } else {
                    string = 0;
                }
            }
            escaped = c == '\\' && !escaped;
            // The quotes themselves are in it.
            (c, if at == 0 { string } else { at })
        };
        let before: Vec<(char, usize)> = self.before.chars().map(&mut place).collect();
        // Where a character at the cursor would be.
        let here = place('\0').1;
        let mut opened = 0usize;
        for &(c, _) in before.iter().filter(|(_, at)| *at == here) {
            if c == open {
                opened += 1;
            } else if c == close {
                opened = opened.saturating_sub(1);
            }
        }
        let (mut inner, mut closed) = (0usize, 0usize);
        for (c, _) in self.after.chars().map(&mut place).filter(|(_, at)| *at == here) {
            if c == open {
                inner += 1;
            } else if c == close {
                if inner > 0 { inner -= 1 } else { closed += 1 }
            }
        }
        (opened, closed)
    }
}

/// What typing `key` does.
pub fn typed(text: Text, key: char, config: &Config) -> Typed {
    if key == '-' {
        let comment = text.is(MARKUP) && text.before.ends_with("<!-") && text.after.trim().is_empty();
        return if comment { Typed::Close("-->".into()) } else { Typed::Plain };
    }
    if text.escaped() {
        return Typed::Plain;
    }
    if let Some(&(open, close)) = config.brackets.iter().find(|(open, _)| *open == key) {
        // A closing one further on that nothing opens: this opens it.
        let (opened, closed) = text.unmatched(open, close);
        return if text.room(config) && closed <= opened { Typed::Close(close.into()) } else { Typed::Plain };
    }
    if let Some(&(open, close)) = config.brackets.iter().find(|(_, close)| *close == key) {
        // Past it, unless one more is what's missing.
        let (opened, closed) = text.unmatched(open, close);
        return if text.next() == Some(close) && opened <= closed { Typed::Past } else { Typed::Plain };
    }
    if config.quotes.contains(&key) { quote(text, key, config) } else { Typed::Plain }
}

fn quote(text: Text, key: char, config: &Config) -> Typed {
    // Rust's lifetimes leave a `'` alone, so counting them says nothing.
    let lifetimes = key == '\'' && text.filetype == "rust";
    let open = !lifetimes && text.open(key);
    if text.next() == Some(key) && (open || lifetimes || text.prev() == Some(key)) {
        return Typed::Past;
    }
    let lone = match key {
        '\'' => text.is(LONE_SINGLE),
        '`' => text.is(LONE_BACKTICK),
        // A comment.
        '"' => text.filetype == "vim" && text.before.trim().is_empty(),
        _ => false,
    };
    if lone || !text.room(config) {
        return Typed::Plain;
    }
    // The third of three.
    let run = text.before.chars().rev().take_while(|c| *c == key).count();
    if run == 2 {
        let triple = match key {
            '"' => text.is(TRIPLE_DOUBLE),
            '\'' => text.is(TRIPLE_SINGLE),
            '`' => true,
            _ => false,
        };
        return if triple { Typed::Close(key.to_string().repeat(3)) } else { Typed::Plain };
    }
    if open || run > 0 || text.in_other(key, config) {
        return Typed::Plain;
    }
    // After a word: an apostrophe, or the end of something.
    let word_at = text.before.trim_end_matches(is_word).len();
    let word = &text.before[word_at..];
    if !word.is_empty() && !(PREFIXES.contains(&word) && (key == '"' || text.is(SINGLE_PREFIXED))) {
        return Typed::Plain;
    }
    if lifetimes {
        // `&'a`, `<'a>`, `T: 'a`, `+ 'a`.
        let after = text.before.trim_end().chars().next_back();
        if after.is_some_and(|c| "&<:+".contains(c)) || text.next() == Some('>') {
            return Typed::Plain;
        }
    }
    Typed::Close(key.into())
}

/// Whether `<BS>` deletes the character after the cursor too: the cursor is
/// in an empty pair.
pub fn deletes_both(text: Text, config: &Config) -> bool {
    let (Some(prev), Some(next)) = (text.prev(), text.next()) else { return false };
    // Escaped: the text up to it says.
    let start = Text { before: &text.before[..text.before.len() - prev.len_utf8()], ..text };
    if start.escaped() {
        return false;
    }
    if config.brackets.contains(&(prev, next)) {
        let (opened, closed) = text.unmatched(prev, next);
        return opened <= closed;
    }
    if prev != next || !config.quotes.contains(&prev) {
        return false;
    }
    // As many on both sides: what is left of three.
    let before = text.before.chars().rev().take_while(|c| *c == prev).count();
    let after = text.after.chars().take_while(|c| *c == prev).count();
    text.open(prev) || (prev == '\'' && text.filetype == "rust") || (before > 1 && before == after)
}

/// Whether `<CR>` opens the pair the cursor is in over three lines.
pub fn opens_up(text: Text, config: &Config) -> bool {
    let (Some(prev), Some(next)) = (text.prev(), text.next()) else { return false };
    if config.brackets.contains(&(prev, next)) {
        return true;
    }
    // A tag: `<div>|</div>`.
    if prev == '>' && text.after.starts_with("</") {
        return true;
    }
    if !config.quotes.contains(&next) {
        return false;
    }
    let three = next.to_string().repeat(3);
    if !text.after.starts_with(&three) {
        return false;
    }
    // Also after a fence's language: "```rust|```".
    text.before.ends_with(&three)
        || (next == '`' && text.before.trim_start().strip_prefix(&three).is_some_and(|lang| !lang.contains('`')))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line after typing `keys` at the `|`, and where the cursor is.
    fn after(filetype: &str, line: &str, keys: &str) -> String {
        let config = Config::default();
        let (before, rest) = line.split_once('|').unwrap();
        let (mut before, mut rest) = (before.to_string(), rest.to_string());
        for key in keys.chars() {
            let text = Text { before: &before, after: &rest, filetype };
            if key == '\u{8}' {
                if deletes_both(text, &config) {
                    rest.remove(0);
                }
                before.pop();
                continue;
            }
            match typed(text, key, &config) {
                Typed::Plain => before.push(key),
                Typed::Close(close) => {
                    before.push(key);
                    rest.insert_str(0, &close);
                },
                Typed::Past => before.push(rest.remove(0)),
            }
        }
        format!("{before}|{rest}")
    }

    fn check(filetype: &str, cases: &[(&str, &str, &str)]) {
        for (line, keys, want) in cases {
            assert_eq!(after(filetype, line, keys), *want, "typing {keys:?} at {line:?} ({filetype})");
        }
    }

    #[test]
    fn brackets_close_and_are_typed_past() {
        check(
            "lua",
            &[
                ("|", "(", "(|)"),
                ("|", "f(a[1])", "f(a[1])|"),
                ("|", "{[(", "{[(|)]}"),
                ("f(|)", ")", "f()|"),
                ("x = | -- end", "(", "x = (|) -- end"),
                ("(|, b)", "[", "([|], b)"),
            ],
        );
    }

    #[test]
    fn brackets_before_something_wrap_it() {
        check(
            "lua",
            &[
                ("|foo", "(", "(|foo"),
                ("|_x", "(", "(|_x"),
                ("|é", "(", "(|é"),
                ("|\"s\"", "(", "(|\"s\""),
                ("|{ 1 }", "(", "(|{ 1 }"),
                ("|.x", "(", "(|.x"),
            ],
        );
    }

    #[test]
    fn brackets_stay_balanced() {
        check(
            "lua",
            &[
                // Opens the one left over.
                ("f| )", "(", "f(| )"),
                ("f(| ))", "(", "f((| ))"),
                // One more is missing.
                ("((a|)", ")", "((a)|)"),
                ("((a)|)", ")", "((a))|"),
                // Those in strings are only strings' matter.
                ("f(\")\", |)", "(", "f(\")\", (|))"),
                ("f(\"(\"|)", ")", "f(\"(\")|"),
                ("x(\"|\")", "(", "x(\"(|)\")"),
            ],
        );
    }

    #[test]
    fn quotes_close_and_are_typed_past() {
        check(
            "lua",
            &[
                ("|", "\"a\"", "\"a\"|"),
                ("f(|)", "'", "f('|')"),
                ("|", "\"\"", "\"\"|"),
                ("|", "`x`", "`x`|"),
                // Closes the one open.
                ("\"abc|", "\"", "\"abc\"|"),
                ("|foo", "\"", "\"|foo"),
                // Escaped.
                ("\"a\\|\"", "\"", "\"a\\\"|\""),
                ("'\\\\|'", "'", "'\\\\'|"),
                // In a string of the other.
                ("\"|\"", "'", "\"'|\""),
            ],
        );
    }

    #[test]
    fn apostrophes_do_not_close() {
        check(
            "text",
            &[("don|", "'", "don'|"), ("don't say |", "'x'", "don't say 'x'|"), ("the dogs|", "' x", "the dogs' x|")],
        );
        check("python", &[("|", "f'x'", "f'x'|"), ("|", "rb\"", "rb\"|\""), ("x = f'a' + |", "'", "x = f'a' + '|'")]);
        check("lua", &[("f|", "'", "f'|"), ("|", "f\"", "f\"|\"")]);
        check("nix", &[("|", "''", "''|")]);
        check("vim", &[("  |", "\"", "  \"|"), ("echo |", "\"", "echo \"|\"")]);
    }

    #[test]
    fn rust_lifetimes() {
        check(
            "rust",
            &[
                ("fn f<|>", "'a", "fn f<'a|>"),
                ("x: &|", "'a str", "x: &'a str|"),
                ("T: |", "'static + ", "T: 'static + |"),
                ("dyn T + |", "'a", "dyn T + 'a|"),
                ("|", "'x'", "'x'|"),
                ("fn f<'a>() { g(|) }", "'x'", "fn f<'a>() { g('x'|) }"),
                ("|", "b'x'", "b'x'|"),
            ],
        );
    }

    #[test]
    fn three_quotes() {
        check(
            "python",
            &[("|", "\"\"\"", "\"\"\"|\"\"\""), ("|", "\"\"\"doc\"\"\"", "\"\"\"doc\"\"\"|"), ("|", "'''", "'''|'''")],
        );
        check("lua", &[("|", "\"\"\"", "\"\"\"|")]);
        check("markdown", &[("|", "```rust", "```rust|```"), ("|", "`a`", "`a`|")]);
    }

    #[test]
    fn markup_comments() {
        check("html", &[("|", "<!--", "<!--|-->"), ("a|", "--", "a--|")]);
        check("lua", &[("|", "<!--", "<!--|")]);
    }

    #[test]
    fn backspace_deletes_an_empty_pair() {
        check(
            "lua",
            &[
                ("|", "(\u{8}", "|"),
                ("|", "{[\u{8}\u{8}", "|"),
                ("|", "\"\u{8}", "|"),
                ("(a|)", "\u{8}", "(|)"),
                // The outer one keeps its closing one.
                ("((|)", "\u{8}", "(|)"),
                // Between two strings, or escaped.
                ("\"a\"|\"b\"", "\u{8}", "\"a|\"b\""),
                ("\"\\\"|\"", "\u{8}", "\"\\|\""),
            ],
        );
        check("python", &[("|", "\"\"\"\u{8}\u{8}\u{8}", "|")]);
        check("rust", &[("&'a |", "'\u{8}", "&'a |")]);
    }

    #[test]
    fn return_opens_a_pair_up() {
        let opens = |line: &str| {
            let (before, after) = line.split_once('|').unwrap();
            opens_up(Text { before, after, filetype: "x" }, &Config::default())
        };
        for line in ["f({|})", "(|)", "[|]", "```|```", "  ```rust|```", "\"\"\"|\"\"\"", "<p a=\"b\">|</p>"] {
            assert!(opens(line), "{line}");
        }
        for line in ["{a|}", "{|", "\"|\"", "(|]", "`a` ```|", "```a``` |```", "<p>|a</p>", "->|"] {
            assert!(!opens(line), "{line}");
        }
    }

    #[test]
    fn a_vertical_bar_or_any_bracket_can_be_asked_for() {
        let config = Config { brackets: vec![('<', '>')], quotes: vec!['|'], ..Config::default() };
        let text = Text { before: "", after: "", filetype: "" };
        assert_eq!(typed(text, '<', &config), Typed::Close(">".into()));
        assert_eq!(typed(text, '|', &config), Typed::Close("|".into()));
        assert_eq!(typed(text, '(', &config), Typed::Plain);
    }
}
