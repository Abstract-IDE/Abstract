//! Quoting names and strings into ClickHouse SQL text.

/// `name` as a quoted identifier: `` `name` ``, backslashes and backticks
/// escaped.
pub fn ident(name: &str) -> String {
    format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`"))
}

/// `` `db`.`name` ``.
pub fn qualified(db: &str, name: &str) -> String {
    format!("{}.{}", ident(db), ident(name))
}

/// `s` as a string literal: backslashes and quotes escaped.
pub fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(ident("a`b"), r"`a\`b`");
        assert_eq!(qualified("db", "my table"), "`db`.`my table`");
        assert_eq!(literal(r"it's a\b"), r"'it\'s a\\b'");
    }
}
