//! Quoting names and strings into SQL text.

/// `name` as a quoted identifier: `` `name` ``, inner backticks doubled.
pub fn ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// `` `db`.`name` ``.
pub fn qualified(db: &str, name: &str) -> String {
    format!("{}.{}", ident(db), ident(name))
}

/// `s` as a string literal: quotes doubled, backslashes escaped (the
/// server's default `sql_mode`).
pub fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers() {
        assert_eq!(ident("users"), "`users`");
        assert_eq!(ident("we`ird"), "`we``ird`");
        assert_eq!(qualified("app", "order items"), "`app`.`order items`");
    }

    #[test]
    fn literals() {
        assert_eq!(literal("it's"), "'it''s'");
        assert_eq!(literal(r"a\b"), r"'a\\b'");
    }
}
