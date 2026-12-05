//! Small SQL text helpers: quoting names and literals, reading a statement's
//! leading keywords.

/// Keywords a table or column name can't be bare (DuckDB's parser is
/// Postgres's: its reserved and type/function-name keywords).
const RESERVED: &[&str] = &[
    "all",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "authorization",
    "binary",
    "both",
    "case",
    "cast",
    "check",
    "collate",
    "collation",
    "column",
    "concurrently",
    "constraint",
    "create",
    "cross",
    "current_catalog",
    "current_date",
    "current_role",
    "current_schema",
    "current_time",
    "current_timestamp",
    "current_user",
    "default",
    "deferrable",
    "desc",
    "distinct",
    "do",
    "else",
    "end",
    "except",
    "false",
    "fetch",
    "for",
    "foreign",
    "freeze",
    "from",
    "full",
    "grant",
    "group",
    "having",
    "ilike",
    "in",
    "initially",
    "inner",
    "intersect",
    "into",
    "is",
    "isnull",
    "join",
    "lateral",
    "leading",
    "left",
    "like",
    "limit",
    "localtime",
    "localtimestamp",
    "natural",
    "not",
    "notnull",
    "null",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "outer",
    "overlaps",
    "placing",
    "primary",
    "references",
    "returning",
    "right",
    "select",
    "session_user",
    "similar",
    "some",
    "symmetric",
    "system_user",
    "table",
    "tablesample",
    "then",
    "to",
    "trailing",
    "true",
    "union",
    "unique",
    "user",
    "using",
    "variadic",
    "verbose",
    "when",
    "where",
    "window",
    "with",
];

/// `name` as an identifier: bare when it is a plain word (DuckDB's names are
/// case-insensitive) and not reserved, double-quoted otherwise.
pub fn ident(name: &str) -> String {
    let plain = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !RESERVED.contains(&name.to_ascii_lowercase().as_str());
    if plain { name.to_owned() } else { format!("\"{}\"", name.replace('"', "\"\"")) }
}

/// `name` in `db`.`schema`, qualified only as far as needed from the
/// current database (`current`) and its `main` schema.
pub fn qualified(current: &str, db: &str, schema: &str, name: &str) -> String {
    match (db == current, schema == "main") {
        (true, true) => ident(name),
        (true, false) => format!("{}.{}", ident(schema), ident(name)),
        _ => format!("{}.{}.{}", ident(db), ident(schema), ident(name)),
    }
}

/// `s` as a string literal.
pub fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The first `n` words of `sql`, uppercase, skipping comments and opening
/// parentheses.
pub fn leading_words(sql: &str, n: usize) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = sql;
    while words.len() < n {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '(');
        if let Some(r) = rest.strip_prefix("--") {
            rest = r.split_once('\n').map_or("", |(_, r)| r);
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |(_, r)| r);
        } else {
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            if end == 0 {
                break;
            }
            words.push(rest[..end].to_ascii_uppercase());
            rest = &rest[end..];
        }
    }
    words
}

/// What a statement that returned no rows did: `"CREATE TABLE"`, `"BEGIN"`
/// (its command, like psql's status line).
pub fn command_tag(sql: &str) -> String {
    let words = leading_words(sql, 6);
    let Some(first) = words.first().map(String::as_str) else { return "OK".to_owned() };
    if !matches!(first, "CREATE" | "DROP" | "ALTER") {
        return first.to_owned();
    }
    const MODIFIERS: &[&str] = &["OR", "REPLACE", "TEMP", "TEMPORARY", "PERSISTENT", "UNIQUE", "IF", "NOT", "EXISTS"];
    match words[1..].iter().find(|w| !MODIFIERS.contains(&w.as_str())) {
        Some(kind) => format!("{first} {kind}"),
        None => first.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(ident("Users"), "Users");
        assert_eq!(ident("select"), "\"select\"");
        assert_eq!(ident("a b"), "\"a b\"");
        assert_eq!(qualified("memory", "memory", "main", "t"), "t");
        assert_eq!(qualified("memory", "memory", "s", "t"), "s.t");
        assert_eq!(qualified("memory", "other", "main", "order"), "other.main.\"order\"");
        assert_eq!(literal("it's"), "'it''s'");
    }

    #[test]
    fn tags() {
        assert_eq!(leading_words("/* c */ (from t", 1), vec!["FROM"]);
        assert_eq!(command_tag("create or replace table t (a int)"), "CREATE TABLE");
        assert_eq!(command_tag("INSTALL httpfs"), "INSTALL");
    }
}
