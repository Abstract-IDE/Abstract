//! Finding the pair to change or delete: the innermost one around the
//! cursor, or else the next one on its line, or else the one before. Pure:
//! from the text alone.

use std::ops::Range;

use crate::text::Text;

/// The two parts of a pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    pub open: Range<usize>,
    pub close: Range<usize>,
}

/// What to look for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Balanced; with `space`, a space just inside is part of it.
    Bracket { open: char, close: char, space: bool },
    /// On one line (backquotes: on several too); escaped ones don't count.
    Quote(char),
    /// Any other character, on one line.
    Char(char),
    /// Two texts, on any lines.
    Texts(String, String),
    /// `<a href="..">` and `</a>`.
    Tag,
    /// The names in them.
    TagName,
    /// `f(` and `)`.
    Call,
    /// The name before the parentheses, and nothing.
    CallName,
}

pub fn find(text: &Text, target: &Target) -> Option<Pair> {
    match target {
        &Target::Bracket { open, close, space } => {
            let (o, c) = Code::new(text).bracket(open as u8, close as u8)?;
            let mut pair = Pair { open: o..o + 1, close: c..c + 1 };
            if space {
                take_spaces(text, &mut pair);
            }
            Some(pair)
        },
        &Target::Quote(q) => quote(text, q),
        &Target::Char(c) => {
            let c = c.to_string();
            texts(text, &c, &c, text.line_of(text.cursor))
        },
        Target::Texts(left, right) => texts(text, left, right, 0..text.s.len()),
        Target::Tag => tag(text).map(|t| t.whole),
        Target::TagName => tag(text).map(|t| t.names),
        Target::Call => call(text).map(|(name, o, c)| Pair { open: name.start..o + 1, close: c..c + 1 }),
        Target::CallName => call(text).map(|(name, _, c)| Pair { open: name, close: c..c }),
    }
}

/// The nearest of `targets`: the innermost around the cursor, else the
/// first after it, else the last before.
pub fn nearest(text: &Text, targets: &[Target]) -> Option<Pair> {
    pick(text.cursor, targets.iter().filter_map(|t| find(text, t)))
}

fn pick(cursor: usize, pairs: impl Iterator<Item = Pair>) -> Option<Pair> {
    pairs.min_by_key(|p| {
        if p.open.start > cursor {
            (1, p.open.start - cursor)
        } else if p.close.end.max(p.close.start + 1) > cursor {
            (0, cursor - p.open.start)
        } else {
            (2, cursor - p.close.end)
        }
    })
}

/// The space just inside each, unless it is what the line is indented with,
/// or ends with.
fn take_spaces(text: &Text, pair: &mut Pair) {
    let space = |at: usize| text.s.as_bytes().get(at) == Some(&b' ');
    if space(pair.open.end) && !text.ends_line(pair.open.end) {
        pair.open.end += 1;
    }
    if pair.close.start > pair.open.end && space(pair.close.start - 1) && !text.starts_line(pair.close.start) {
        pair.close.start -= 1;
    }
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

fn before(s: &str, at: usize) -> Option<char> {
    s[..at].chars().next_back()
}

fn after(s: &str, at: usize) -> Option<char> {
    s[at..].chars().next()
}

/// Where `q` is in `line`: not after a backslash, nor within a word
/// (`don't`).
fn quotes_in(s: &str, line: Range<usize>, q: char) -> Vec<usize> {
    let mut found = Vec::new();
    let mut escaped = false;
    for (i, c) in s[line.clone()].char_indices() {
        let at = line.start + i;
        if c == q && !escaped && !(q == '\'' && is_word(before(s, at)) && is_word(after(s, at + 1))) {
            found.push(at);
        }
        escaped = c == '\\' && !escaped;
    }
    found
}

fn quote(text: &Text, q: char) -> Option<Pair> {
    let pair = |a: usize, b: usize| Pair { open: a..a + 1, close: b..b + 1 };
    let line = text.line_of(text.cursor);
    let found = quotes_in(&text.s, line, q);
    let here = pick(text.cursor, found.chunks_exact(2).map(|p| pair(p[0], p[1])));
    let around = here.as_ref().is_some_and(|p| p.open.start <= text.cursor && text.cursor < p.close.end);
    if q == '`' && !around {
        // Over several lines: they pair up from the top.
        let all = quotes_in(&text.s, 0..text.s.len(), q);
        let over = all.chunks_exact(2).find(|p| p[0] <= text.cursor && text.cursor <= p[1]);
        if let Some(p) = over {
            return Some(pair(p[0], p[1]));
        }
    }
    here
}

/// `left` and `right` nearest to the cursor, within `range`.
fn texts(text: &Text, left: &str, right: &str, range: Range<usize>) -> Option<Pair> {
    if left.is_empty() || right.is_empty() {
        return None;
    }
    let (s, cursor) = (&text.s, text.cursor);
    let pair = |l: usize| {
        let from = l + left.len();
        let r = from + s.get(from..range.end)?.find(right)?;
        Some(Pair { open: l..from, close: r..r + right.len() })
    };
    let line = text.line_of(cursor);
    let lefts: Vec<usize> = s[range.clone()].match_indices(left).map(|(i, _)| range.start + i).collect();
    let mut inside: Vec<usize> = lefts.iter().copied().take_while(|&l| l <= cursor).collect();
    if left == right {
        // On one of them that closes: the pair is with the one before.
        let on_line = inside.iter().filter(|&&l| l >= line.start).count();
        if on_line > 1 && on_line % 2 == 0 && inside.last().is_some_and(|l| cursor < l + left.len()) {
            inside.pop();
        }
    }
    let around = inside.last().and_then(|&l| pair(l)).filter(|p| cursor < p.close.end);
    let ahead = || lefts.iter().filter(|&&l| l > cursor && l < line.end).find_map(|&l| pair(l));
    let behind = || inside.iter().rev().filter(|&&l| l >= line.start).find_map(|&l| pair(l));
    around.or_else(ahead).or_else(behind)
}

/// Which characters count.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Zone {
    /// Those not in strings.
    Code,
    /// Those in this one.
    String(Range<usize>),
    All,
}

/// The text with its strings found: a bracket in one doesn't pair up with
/// one outside.
struct Code<'a> {
    text: &'a Text,
    /// What is between the quotes, in order. Strings on one line only.
    strings: Vec<Range<usize>>,
}

impl<'a> Code<'a> {
    fn new(text: &'a Text) -> Self {
        let mut strings = Vec::new();
        let mut line = 0;
        while line <= text.s.len() {
            let end = text.line_end(line);
            strings_in(&text.s, line..end, &mut strings);
            line = end + 1;
        }
        Self { text, strings }
    }

    fn string_at(&self, at: usize) -> Option<&Range<usize>> {
        let i = self.strings.partition_point(|r| r.end <= at);
        self.strings.get(i).filter(|r| r.contains(&at))
    }

    fn zone_of(&self, at: usize) -> Zone {
        self.string_at(at).map_or(Zone::Code, |r| Zone::String(r.clone()))
    }

    /// Whether the bracket `b` is at `at`, and counts.
    fn is(&self, b: u8, at: usize, zone: &Zone) -> bool {
        let s = self.text.s.as_bytes();
        if s[at] != b {
            return false;
        }
        if *zone != Zone::All && !is_angle(s, at) {
            return false;
        }
        match zone {
            Zone::Code => self.string_at(at).is_none(),
            Zone::String(r) => r.contains(&at),
            Zone::All => true,
        }
    }

    /// The one that closes the one at `open`.
    fn closing(&self, o: u8, c: u8, open: usize, zone: &Zone) -> Option<usize> {
        let mut depth = 0;
        (open + 1..self.text.s.len()).find(|&i| {
            if self.is(o, i, zone) {
                depth += 1;
            } else if self.is(c, i, zone) {
                depth -= 1;
            }
            depth < 0
        })
    }

    /// The one open before `at`.
    fn opening(&self, o: u8, c: u8, at: usize, zone: &Zone) -> Option<usize> {
        let mut depth = 0;
        (0..at).rev().find(|&i| {
            if self.is(c, i, zone) {
                depth += 1;
            } else if self.is(o, i, zone) {
                depth -= 1;
            }
            depth < 0
        })
    }

    /// The pair around the cursor, or that it is on.
    fn around(&self, o: u8, c: u8, zone: &Zone) -> Option<(usize, usize)> {
        let at = self.text.cursor;
        let on = at < self.text.s.len() && self.is(o, at, zone);
        let open = if on { at } else { self.opening(o, c, at, zone)? };
        Some((open, self.closing(o, c, open, zone)?)).filter(|&(_, close)| close >= at)
    }

    fn bracket(&self, o: u8, c: u8) -> Option<(usize, usize)> {
        let at = self.text.cursor;
        let line = self.text.line_of(at);
        let string = match self.zone_of(at) {
            Zone::Code => None,
            zone => self.around(o, c, &zone),
        };
        let ahead = || {
            (at..line.end).find_map(|i| {
                let zone = self.zone_of(i);
                self.is(o, i, &zone).then(|| self.closing(o, c, i, &zone)).flatten().map(|close| (i, close))
            })
        };
        let behind = || {
            (line.start..at).rev().find_map(|i| {
                let zone = self.zone_of(i);
                self.is(c, i, &zone).then(|| self.opening(o, c, i, &zone)).flatten().map(|open| (open, i))
            })
        };
        // Last, whatever they are in: a string over several lines looks
        // like code, and the code after it like a string.
        string
            .or_else(|| self.around(o, c, &Zone::Code))
            .or_else(|| self.around(o, c, &Zone::All))
            .or_else(ahead)
            .or_else(behind)
    }
}

/// `<` and `>` are often something else: arrows and comparisons.
fn is_angle(s: &[u8], at: usize) -> bool {
    let (prev, next) = (at.checked_sub(1).map(|i| s[i]), s.get(at + 1).copied());
    match s[at] {
        b'>' if matches!(prev, Some(b'-' | b'=')) => false,
        b'<' | b'>' => next != Some(b'=') && !(prev == Some(b' ') && next == Some(b' ')),
        _ => true,
    }
}

/// The strings on a line, without their quotes.
fn strings_in(s: &str, line: Range<usize>, out: &mut Vec<Range<usize>>) {
    let mut at = line.start;
    while let Some(i) = s[at..line.end].find(['"', '\'', '`', '\\']) {
        let open = at + i;
        let q = s.as_bytes()[open];
        if q == b'\\' {
            // What is escaped is no quote.
            at = open + 1 + after(&s[..line.end], open + 1).map_or(0, char::len_utf8);
            continue;
        }
        at = open + 1;
        if q == b'\'' && !opens_string(s, open) {
            continue;
        }
        let close = quotes_in(s, at..line.end, q as char)
            .into_iter()
            // `<'a>(x: &'a str)`: no string.
            .find(|&c| q != b'\'' || !is_word(after(s, c + 1)));
        if let Some(close) = close {
            out.push(at..close);
            at = close + 1;
        }
    }
}

/// Not after a word (`don't`), its prefix aside (`b'x'`).
fn opens_string(s: &str, at: usize) -> bool {
    match before(s, at) {
        Some('b' | 'r' | 'f' | 'u') => !is_word(before(s, at - 1)),
        c => !is_word(c),
    }
}

/// Words that parentheses may follow without a space, not called.
const KEYWORDS: &[&str] =
    &["if", "for", "while", "switch", "match", "return", "catch", "function", "fn", "func", "and", "or", "not", "in"];

/// The name that ends at `end`: `f`, `a.b`, `A::b`, `p->f`, `f::<T>`,
/// `vec!`.
fn name_before(s: &str, end: usize) -> Option<Range<usize>> {
    let bytes = s.as_bytes();
    let mut at = end;
    while let Some(c) = before(s, at) {
        if c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '!' | '?' | '$' | '@' | '#') {
            at -= c.len_utf8();
        } else if s[..at].ends_with("->") {
            at -= 2;
        } else if c == '>' && !s[..at].ends_with("=>") {
            // Type arguments.
            let mut depth = 0;
            let from = s[..at].rfind('\n').map_or(0, |i| i + 1);
            let open = (from..at).rev().find(|&i| {
                depth += match bytes[i] {
                    b'>' => 1,
                    b'<' => -1,
                    _ => 0,
                };
                depth == 0
            });
            match open {
                Some(open) if before(s, open).is_some_and(|c| is_word(Some(c)) || c == ':') => at = open,
                _ => break,
            }
        } else {
            break;
        }
    }
    // Called on something: that isn't in the name.
    let name = s[at..end].trim_start_matches(['.', '?', ':', '!', '-', '>']);
    let known = name.chars().next().is_some_and(|c| !c.is_numeric()) && !KEYWORDS.contains(&name);
    known.then_some(end - name.len()..end)
}

/// The function call around the cursor, or whose name it is on: the name,
/// and where its parentheses are.
fn call(text: &Text) -> Option<(Range<usize>, usize, usize)> {
    let code = Code::new(text);
    let (s, at) = (&text.s, text.cursor);
    let line = text.line_of(at);
    let ahead = (at..line.end).filter(|&i| s.as_bytes()[i] == b'(').find_map(|open| {
        let name = name_before(s, open)?;
        Some((name, open, code.closing(b'(', b')', open, &code.zone_of(open))?))
    });
    if ahead.as_ref().is_some_and(|(name, open, _)| name.start <= at && at <= *open) {
        return ahead;
    }
    let mut from = at;
    while let Some(open) = code.opening(b'(', b')', from, &Zone::Code) {
        if let Some(name) = name_before(s, open)
            && let Some(close) = code.closing(b'(', b')', open, &Zone::Code)
            && close >= at
        {
            return Some((name, open, close));
        }
        from = open;
    }
    ahead
}

struct Tag {
    whole: Pair,
    names: Pair,
}

/// The innermost tag around the cursor, or the next on its line, or the one
/// before.
fn tag(text: &Text) -> Option<Tag> {
    let mut tags = Vec::new();
    let mut open: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let s = &text.s;
    let mut at = 0;
    while let Some(i) = s[at..].find('<') {
        let start = at + i;
        at = start + 1;
        if s[start..].starts_with("<!--") {
            at = s[start..].find("-->").map_or(at, |i| start + i + 3);
            continue;
        }
        let closes = s[at..].starts_with('/');
        let from = at + usize::from(closes);
        let is_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':');
        let len = s[from..].find(|c| !is_name(c)).unwrap_or(s.len() - from);
        let name = from..from + len;
        // `a < b`; `<>` is a fragment.
        if !s[from..].starts_with(|c: char| c.is_alphabetic() || c == '>') {
            continue;
        }
        let Some(end) = tag_end(s, name.end) else { continue };
        if closes {
            // Those still open within it have no end (`<br>`).
            if let Some(i) = open.iter().rposition(|(_, n)| s[n.clone()] == s[name.clone()]) {
                let (whole, first) = open.swap_remove(i);
                open.truncate(i);
                tags.push(Tag {
                    whole: Pair { open: whole, close: start..end },
                    names: Pair { open: first, close: name },
                });
            }
        } else if !s[..end].ends_with("/>") {
            open.push((start..end, name));
        }
        at = end;
    }
    let line = text.line_of(text.cursor);
    let around = |p: &Pair| p.open.start <= text.cursor && text.cursor < p.close.end;
    let near = |p: &Pair| around(p) || line.contains(&p.open.start) || line.contains(&p.close.start);
    let best = pick(text.cursor, tags.iter().map(|t| t.whole.clone()).filter(near))?;
    tags.into_iter().find(|t| t.whole == best)
}

/// Past the `>` that ends a tag: not one in an attribute (`".."`, `{..}`).
fn tag_end(s: &str, from: usize) -> Option<usize> {
    let mut quote = None;
    let mut braces = 0;
    for (i, c) in s[from..].char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {},
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '{') => braces += 1,
            (None, '}') => braces -= 1,
            (None, '>') if braces <= 0 => return Some(from + i + 1),
            (None, '<') if braces <= 0 => return None,
            _ => {},
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::tests::text;

    /// What is found, in `«»`.
    fn show(s: &str, targets: &[Target]) -> String {
        let t = text(s);
        let Some(p) = nearest(&t, targets) else { return "none".into() };
        let s = &t.s;
        format!(
            "{}«{}»{}«{}»{}",
            &s[..p.open.start],
            &s[p.open.clone()],
            &s[p.open.end..p.close.start],
            &s[p.close.clone()],
            &s[p.close.end..]
        )
    }

    fn bracket(open: char, close: char, space: bool) -> Target {
        Target::Bracket { open, close, space }
    }

    #[test]
    fn brackets() {
        let round = |s: &str| show(s, &[bracket('(', ')', false)]);
        assert_eq!(round("f(a, (b), c|)"), "f«(»a, (b), c«)»");
        assert_eq!(round("f(a, |(b), c)"), "f(a, «(»b«)», c)");
        assert_eq!(round("f(a, (b|), c)"), "f(a, «(»b«)», c)");
        assert_eq!(round("(\n  (a)\n  |\n)"), "«(»\n  (a)\n  \n«)»");
        // After, then before, on the line.
        assert_eq!(round("|x = f(a) + (b)"), "x = f«(»a«)» + (b)");
        assert_eq!(round("f((a)) + x|"), "f«(»(a)«)» + x");
        assert_eq!(round("|x\n(a)"), "none");
        assert_eq!(round("(a|"), "none");
        // Strings.
        assert_eq!(round(r#"f(")", |a)"#), r#"f«(»")", a«)»"#);
        assert_eq!(round(r#"f("a(b|)c")"#), r#"f("a«(»b«)»c")"#);
        assert_eq!(round(r#"f("a|b")"#), r#"f«(»"ab"«)»"#);
        assert_eq!(round("f('(', |a)"), "f«(»'(', a«)»");
        assert_eq!(round("fn f<'a>(x|: &'a str)"), "fn f<'a>«(»x: &'a str«)»");
        assert_eq!(round("(don't| or won't)"), "«(»don't or won't«)»");
    }

    #[test]
    fn angles() {
        let angle = |s: &str| show(s, &[bracket('<', '>', false)]);
        assert_eq!(angle("Vec<fn(a) -> |b>"), "Vec«<»fn(a) -> b«>»");
        assert_eq!(angle("|a < b, c<d>"), "a < b, c«<»d«>»");
        assert_eq!(angle("a < |b > c"), "a «<» b «>» c");
    }

    #[test]
    fn inner_spaces() {
        let spaced = |s: &str| show(s, &[bracket('{', '}', true)]);
        assert_eq!(spaced("{ |a }"), "«{ »a« }»");
        assert_eq!(spaced("{  |a}"), "«{ » a«}»");
        assert_eq!(spaced("|{ }"), "«{ »«}»");
        assert_eq!(spaced("f {\n  |a\n  }"), "f «{»\n  a\n  «}»");
    }

    #[test]
    fn quotes() {
        let double = |s: &str| show(s, &[Target::Quote('"')]);
        assert_eq!(double(r#"f("a|b", "c")"#), r#"f(«"»ab«"», "c")"#);
        assert_eq!(double(r#"f("ab|", "c")"#), r#"f(«"»ab«"», "c")"#);
        assert_eq!(double(r#"f("ab"|, "c")"#), r#"f("ab", «"»c«"»)"#);
        assert_eq!(double(r#""a" |b"#), r#"«"»a«"» b"#);
        assert_eq!(double(r#""a \"|b\"""#), r#"«"»a \"b\"«"»"#);
        assert_eq!(double("\"a\n|b\""), "none");
        assert_eq!(show("it's |'x'", &[Target::Quote('\'')]), "it's «'»x«'»");
        assert_eq!(show("`a\n|b` `c`", &[Target::Quote('`')]), "«`»a\nb«`» `c`");
    }

    #[test]
    fn the_nearest_of_several() {
        let any = [Target::Quote('"'), Target::Quote('\''), bracket('(', ')', false)];
        assert_eq!(show(r#"(a "b 'c|' d")"#, &any), r#"(a "b «'»c«'» d")"#);
        assert_eq!(show(r#"(a "b| 'c' d")"#, &any), r#"(a «"»b 'c' d«"»)"#);
        assert_eq!(show(r#"|x (a) "b""#, &any), r#"x «(»a«)» "b""#);
        assert_eq!(show("|x", &any), "none");
    }

    #[test]
    fn characters_and_texts() {
        let star = [Target::Char('*')];
        assert_eq!(show("a *b|c* d", &star), "a «*»bc«*» d");
        assert_eq!(show("a *bc|* d", &star), "a «*»bc«*» d");
        assert_eq!(show("|a *bc* d", &star), "a «*»bc«*» d");
        assert_eq!(show("*a|\nb*", &star), "none");
        let bold = [Target::Texts("**".into(), "**".into())];
        assert_eq!(show("a **b|c** d", &bold), "a «**»bc«**» d");
        let erb = [Target::Texts("<%= ".into(), " %>".into())];
        assert_eq!(show("<%= a\n|b %>", &erb), "«<%= »a\nb« %>»");
    }

    #[test]
    fn calls() {
        let whole = |s: &str| show(s, &[Target::Call]);
        assert_eq!(whole("a = f(x, |y)"), "a = «f(»x, y«)»");
        assert_eq!(whole("|a.b(g(x))"), "«a.b(»g(x)«)»");
        assert_eq!(whole("a.b(g(|x))"), "a.b(«g(»x«)»)");
        assert_eq!(whole("a.b(|g(x))"), "a.b(«g(»x«)»)");
        assert_eq!(whole("a.b((|x))"), "«a.b(»(x)«)»");
        assert_eq!(whole("a().b(|x)"), "a().«b(»x«)»");
        assert_eq!(whole("p->f(|x)"), "«p->f(»x«)»");
        assert_eq!(whole("a::b::<Vec<T>>(|x)"), "«a::b::<Vec<T>>(»x«)»");
        assert_eq!(whole("println!(\"(\", |x)"), "«println!(»\"(\", x«)»");
        assert_eq!(whole("|a = f(x)"), "a = «f(»x«)»");
        assert_eq!(whole("if(|x)"), "none");
        assert_eq!(show("a.b(|x)", &[Target::CallName]), "«a.b»(x«»)");
    }

    #[test]
    fn tags() {
        let whole = |s: &str| show(s, &[Target::Tag]);
        assert_eq!(whole("<p><b>|x</b></p>"), "<p>«<b>»x«</b>»</p>");
        assert_eq!(whole("<p><b>x</b>|y</p>"), "«<p>»<b>x</b>y«</p>»");
        assert_eq!(
            whole("<a href=\"x>y\" on={() => 1}>|x<br>y<i/></a>"),
            "«<a href=\"x>y\" on={() => 1}>»x<br>y<i/>«</a>»"
        );
        assert_eq!(whole("<p>\n<!-- </p> -->\n|x\n</p>"), "«<p>»\n<!-- </p> -->\nx\n«</p>»");
        assert_eq!(whole("|x <b>y</b>"), "x «<b>»y«</b>»");
        assert_eq!(whole("<><b/>|</>"), "«<>»<b/>«</>»");
        assert_eq!(whole("let a: Vec<T>; <b>|x</b>"), "let a: Vec<T>; «<b>»x«</b>»");
        assert_eq!(whole("|x\n<b>y</b>"), "none");
        assert_eq!(show("<a b=\"c\">|x</a>", &[Target::TagName]), "<«a» b=\"c\">x</«a»>");
    }
}
