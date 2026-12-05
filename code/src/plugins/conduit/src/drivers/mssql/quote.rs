//! Quoting names and strings into T-SQL text.

/// `name` as a quoted identifier: `[name]`, inner `]` doubled.
pub fn ident(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// `[a].[b].[c]` from each part.
pub fn qualified(parts: &[&str]) -> String {
    parts.iter().map(|p| ident(p)).collect::<Vec<_>>().join(".")
}

/// `s` as a Unicode string literal: `N'it''s'`.
pub fn literal(s: &str) -> String {
    format!("N'{}'", s.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(ident("a]b"), "[a]]b]");
        assert_eq!(qualified(&["app", "dbo", "order items"]), "[app].[dbo].[order items]");
        assert_eq!(literal("it's"), "N'it''s'");
    }
}
