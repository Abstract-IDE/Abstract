//! Tags: where they are, which ones belong together, and what closes one
//! just typed. No Neovim here.

use std::ops::Range;

use crate::text::Text;

/// Elements that have no end.
const VOID: &[&str] =
    &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

/// What is in these is no markup.
const RAW: &[&str] = &["script", "style"];

/// Filetypes where `<` may as well follow a name: `Array<string>`.
const CODE: &[&str] = &[
    "astro",
    "javascript",
    "javascriptreact",
    "jsx",
    "markdown",
    "php",
    "rescript",
    "templ",
    "tsx",
    "typescriptreact",
];

/// Filetypes with fragments, `<>..</>`.
const FRAGMENTS: &[&str] = &["astro", "javascript", "javascriptreact", "jsx", "tsx", "typescriptreact"];

/// One tag: `<a href="..">`, `</a>`, `<br/>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub whole: Range<usize>,
    pub name: Range<usize>,
    /// `</a>`
    pub closes: bool,
    /// `<a/>`
    pub alone: bool,
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')
}

/// The name in the tag that starts at `start` (empty in a fragment), and
/// whether it closes one.
pub fn name_at(s: &str, start: usize) -> Option<(Range<usize>, bool)> {
    let rest = s.get(start..)?.strip_prefix('<')?;
    let closes = rest.starts_with('/');
    let from = start + 1 + usize::from(closes);
    let len = s[from..].find(|c| !is_name(c)).unwrap_or(s.len() - from);
    Some((from..from + len, closes))
}

/// Where the tag starts whose name `at` is in, or at an end of.
pub fn start_of_name(s: &str, at: usize) -> Option<usize> {
    let before = s[..at].trim_end_matches(is_name);
    before.strip_suffix("</").or_else(|| before.strip_suffix('<')).map(str::len)
}

/// Every tag in `s`, but those in comments and scripts. The one that starts
/// at `half` counts whatever its name is: it is being changed.
pub fn scan(s: &str, half: Option<usize>) -> Vec<Tag> {
    let mut tags = Vec::new();
    let mut at = 0;
    while let Some(i) = s[at..].find('<') {
        let start = at + i;
        at = start + 1;
        if s[start..].starts_with("<!--") {
            at = s[start..].find("-->").map_or(s.len(), |i| start + i + 3);
            continue;
        }
        let Some((name, closes)) = name_at(s, start) else { continue };
        // `a < b`; `<>` is a fragment.
        if half != Some(start) && !s[name.start..].starts_with(|c: char| c.is_alphabetic() || c == '>') {
            continue;
        }
        // `<https://..>`, `<me@home>`.
        let rest = &s[name.end..];
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '>') && !rest.starts_with("/>") {
            continue;
        }
        let Some(end) = tag_end(s, name.end) else { continue };
        let alone = !closes && s[..end].ends_with("/>");
        at = end;
        if !closes && !alone && RAW.contains(&&s[name.clone()]) {
            let close = format!("</{}", &s[name.clone()]);
            // Not closed yet: what follows is taken for markup.
            at = s[end..].find(&close).map_or(end, |i| end + i);
        }
        tags.push(Tag { whole: start..end, name, closes, alone });
    }
    tags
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

/// The tag that belongs to `tags[i]`, whatever `tags[i]` is called: the one
/// that would have no other if it weren't there. So it is found while a name
/// is being changed.
pub fn partner(s: &str, tags: &[Tag], i: usize) -> Option<usize> {
    let name = |t: usize| &s[tags[t].name.clone()];
    if tags[i].alone {
        return None;
    }
    // Opened before it, and closed before it: gone. Then what is left on
    // either side of it.
    let counts = |t: &usize| !tags[*t].alone && !VOID.contains(&name(*t));
    let unmatched = |range: Range<usize>| {
        let (mut open, mut close): (Vec<usize>, Vec<usize>) = Default::default();
        for t in range.filter(counts) {
            if !tags[t].closes {
                open.push(t);
            } else if let Some(o) = open.iter().rposition(|&o| name(o) == name(t)) {
                // Those still open within it have no end (`<li>`).
                open.truncate(o);
            } else {
                close.push(t);
            }
        }
        (open, close)
    };
    let (mut before, _) = unmatched(0..i);
    let (_, mut after) = unmatched(i + 1..tags.len());
    let near = if tags[i].closes { *before.last()? } else { *after.first()? };
    // The others take theirs, the innermost first. When all of that name
    // find one, none was `tags[i]`'s.
    after.retain(|&c| match before.iter().rposition(|&o| name(o) == name(c)) {
        Some(o) => {
            before.remove(o);
            false
        },
        None => true,
    });
    let left = if tags[i].closes { &before } else { &after };
    left.iter().any(|&t| name(t) == name(near)).then_some(near)
}

/// Whether the cursor is in code in a Markdown text, where a tag is text.
fn in_markdown_code(text: &Text) -> bool {
    let start = text.line_start(text.cursor);
    let fences = text.s[..start].lines().filter(|l| l.trim_start().starts_with("```")).count();
    fences % 2 == 1 || text.s[start..text.cursor].matches('`').count() % 2 == 1
}

/// What closes the tag that a `>` typed at the cursor ends: nothing when it
/// is closed already, or has no end.
pub fn closing(text: &Text, filetype: &str) -> Option<String> {
    let at = text.cursor;
    if text.s[at..].starts_with('>') || (filetype == "markdown" && in_markdown_code(text)) {
        return None;
    }
    let s = format!("{}>{}", &text.s[..at], &text.s[at..]);
    let tags = scan(&s, None);
    let i = tags.iter().position(|t| t.whole.end == at + 1 && !t.closes && !t.alone)?;
    let tag = &tags[i];
    let name = &s[tag.name.clone()];
    let follows_name = s[..tag.whole.start].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$'));
    if VOID.contains(&name)
        || (name.is_empty() && !FRAGMENTS.contains(&filetype))
        || (follows_name && CODE.contains(&filetype))
        || partner(&s, &tags, i).is_some_and(|p| s[tags[p].name.clone()] == *name)
    {
        return None;
    }
    Some(format!("</{name}>"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::tests::text;

    /// The partner of the tag whose name the cursor is in, between `«»`.
    fn partner_of(s: &str) -> String {
        let t = text(s);
        let Some(start) = start_of_name(&t.s, t.cursor) else { return "no name".into() };
        let tags = scan(&t.s, Some(start));
        let Some(i) = tags.iter().position(|t| t.whole.start == start) else { return "no tag".into() };
        match partner(&t.s, &tags, i) {
            Some(p) => {
                let r = tags[p].whole.clone();
                format!("{}«{}»{}", &t.s[..r.start], &t.s[r.clone()], &t.s[r.end..])
            },
            None => "none".into(),
        }
    }

    #[test]
    fn partners() {
        assert_eq!(partner_of("<d|iv>a</div>"), "<div>a«</div>»");
        assert_eq!(partner_of("<div>a</div|>"), "«<div>»a</div>");
        assert_eq!(partner_of("<a><b|><i>x</i></b></a>"), "<a><b><i>x</i>«</b>»</a>");
        assert_eq!(partner_of("<p>a|b</p>"), "no name");
        assert_eq!(partner_of("<b|r/>a</br>"), "none");
    }

    #[test]
    fn partners_while_the_name_changes() {
        // `ciw`: it is gone.
        assert_eq!(partner_of("<|>a</div>"), "<>a«</div>»");
        assert_eq!(partner_of("<| class=\"x\">a</div>"), "< class=\"x\">a«</div>»");
        assert_eq!(partner_of("<div>a</|>"), "«<div>»a</>");
        assert_eq!(partner_of("<|-x>a</my-x>"), "<-x>a«</my-x>»");
        // Within others of the same name.
        assert_eq!(partner_of("<div><|>x</div></div>"), "<div><>x«</div>»</div>");
        assert_eq!(partner_of("<|><div>x</div></div>"), "<><div>x</div>«</div>»");
        assert_eq!(partner_of("<div><div>x</|></div>"), "<div>«<div>»x</></div>");
        assert_eq!(partner_of("<div><p><div>x</|></p></div>"), "<div><p>«<div>»x</></p></div>");
        assert_eq!(partner_of("<div><p><|>x</div></p></div>"), "<div><p><>x«</div>»</p></div>");
        // In a fragment.
        assert_eq!(partner_of("<><|>a</div></>"), "<><>a«</div>»</>");
    }

    #[test]
    fn tags_without_an_end_have_none() {
        assert_eq!(partner_of("<div><b|r></div>"), "none");
        assert_eq!(partner_of("<ul><li|>a<li>b</ul>"), "none");
        assert_eq!(partner_of("<div><|></div>"), "none");
        assert_eq!(partner_of("<p|>a<br>b</p>"), "<p>a<br>b«</p>»");
        assert_eq!(partner_of("<p>a<br>b</p|>"), "«<p>»a<br>b</p>");
    }

    #[test]
    fn what_is_no_tag() {
        let names = |s: &str| scan(s, None).iter().map(|t| s[t.whole.clone()].to_string()).collect::<Vec<_>>();
        assert_eq!(names("a < b <!-- <i> --> <https://x.y> <me@x.y> <b>"), ["<b>"]);
        assert_eq!(names("<script>if (a<b>c) {}</script><b>"), ["<script>", "</script>", "<b>"]);
        assert_eq!(names("<a b={x => <i>} c='>'>"), ["<a b={x => <i>} c='>'>"]);
        assert_eq!(names("<script><b>"), ["<script>", "<b>"]);
    }

    /// After a `>` typed at the cursor.
    fn typed(filetype: &str, s: &str) -> String {
        let t = text(s);
        closing(&t, filetype).unwrap_or_default()
    }

    #[test]
    fn a_tag_gets_closed() {
        assert_eq!(typed("html", "<div|"), "</div>");
        assert_eq!(typed("html", "a<b|c"), "</b>");
        assert_eq!(typed("html", "<a\n  href='x'|"), "</a>");
        assert_eq!(typed("html", "<div><div|</div>"), "</div>");
        assert_eq!(typed("vue", "<my-thing :a=\"b > c\"|"), "</my-thing>");
        assert_eq!(typed("typescriptreact", "return <Foo.Bar a={1}|"), "</Foo.Bar>");
        assert_eq!(typed("typescriptreact", "return <|"), "</>");
        assert_eq!(typed("html", "<script|\n<p>a</p>"), "</script>");
    }

    #[test]
    fn or_not() {
        for s in ["<br|", "<div /|", "</div|", "<div|</div>", "<div|>", "a |", "<|", "<div a=\"|", "<!-- <b|"] {
            assert_eq!(typed("html", s), "", "{s}");
        }
        assert_eq!(typed("html", "<script>if (a <b|</script>"), "");
        for s in ["useState<string|", "a.b<c|", "<b onClick={() =|", "if (a < b |", "<div|</div>"] {
            assert_eq!(typed("typescriptreact", s), "", "{s}");
        }
        assert_eq!(typed("markdown", "Vec<u8|"), "");
        assert_eq!(typed("markdown", "`<div|"), "");
        assert_eq!(typed("markdown", "```rust\n<T|\n```"), "");
        assert_eq!(typed("markdown", "`a` <details|"), "</details>");
        assert_eq!(typed("markdown", "<https://a.b|"), "");
    }
}
