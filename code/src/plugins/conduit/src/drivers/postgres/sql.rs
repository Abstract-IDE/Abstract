//! Small SQL text helpers: quoting names and literals, reading a statement's
//! leading keywords (for its status line and its effect on the session).

/// Keywords a table or column name can't be bare (Postgres's reserved and
/// type/function-name keywords).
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

/// `name` as an identifier, like `quote_ident`: bare when it is lowercase
/// and not reserved, double-quoted otherwise.
pub fn ident(name: &str) -> String {
    let plain = name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '$')
        && !RESERVED.contains(&name);
    if plain { name.to_owned() } else { format!("\"{}\"", name.replace('"', "\"\"")) }
}

/// `schema.name`, each part quoted as needed.
pub fn qualified(schema: &str, name: &str) -> String {
    format!("{}.{}", ident(schema), ident(name))
}

/// `s` as a string literal (`standard_conforming_strings` is on by default
/// since 9.1).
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

/// The status line of a statement that returned no rows, like the server's
/// command tag (which `tokio-postgres` reduces to a row count): `INSERT 0 3`,
/// `UPDATE 2`, `CREATE TABLE`, `BEGIN`.
pub fn command_tag(sql: &str, rows: u64) -> String {
    let words = leading_words(sql, 6);
    let Some(first) = words.first().map(String::as_str) else { return "OK".to_owned() };
    match first {
        "INSERT" => format!("INSERT 0 {rows}"),
        "UPDATE" | "DELETE" | "MERGE" | "SELECT" | "COPY" | "FETCH" | "MOVE" => format!("{first} {rows}"),
        "WITH" => format!("{rows} row{} affected", if rows == 1 { "" } else { "s" }),
        "START" => "START TRANSACTION".to_owned(),
        "CREATE" | "DROP" | "ALTER" => {
            const MODIFIERS: &[&str] = &[
                "OR",
                "REPLACE",
                "TEMP",
                "TEMPORARY",
                "UNLOGGED",
                "GLOBAL",
                "LOCAL",
                "UNIQUE",
                "RECURSIVE",
                "TRUSTED",
                "PROCEDURAL",
                "DEFAULT",
                "CONSTRAINT",
            ];
            let mut kind = words[1..].iter().skip_while(|w| MODIFIERS.contains(&w.as_str()));
            match kind.next().map(String::as_str) {
                // Two-word kinds: MATERIALIZED VIEW, FOREIGN TABLE, EVENT TRIGGER…
                Some(k @ ("MATERIALIZED" | "FOREIGN" | "EVENT" | "TEXT" | "ACCESS" | "OPERATOR" | "USER")) => {
                    match kind.next() {
                        Some(next) if !matches!(next.as_str(), "IF") => format!("{first} {k} {next}"),
                        _ => format!("{first} {k}"),
                    }
                },
                Some(k) => format!("{first} {k}"),
                None => first.to_owned(),
            }
        },
        _ => first.to_owned(),
    }
}

/// How a statement changes whether the session is inside a transaction
/// block: `Some(true)` opens one, `Some(false)` ends it.
pub fn transaction_effect(sql: &str) -> Option<bool> {
    let words = leading_words(sql, 2);
    match words.first().map(String::as_str)? {
        "BEGIN" | "START" => Some(true),
        "COMMIT" | "END" | "ABORT" => Some(false),
        // ROLLBACK TO SAVEPOINT stays in the transaction.
        "ROLLBACK" => (words.get(1).map(String::as_str) != Some("TO")).then_some(false),
        "PREPARE" if words.get(1).map(String::as_str) == Some("TRANSACTION") => Some(false),
        _ => None,
    }
}

/// What a `COPY` statement exchanges with the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copy {
    /// `COPY … TO STDOUT`: data comes back.
    Out,
    /// `COPY … FROM STDIN`: the server would wait for data.
    In,
}

/// Whether `sql` is a `COPY` to or from the client.
pub fn copy_kind(sql: &str) -> Option<Copy> {
    if leading_words(sql, 1).first().map(String::as_str) != Some("COPY") {
        return None;
    }
    let upper = sql.to_ascii_uppercase();
    let word = |w: &str| {
        upper.match_indices(w).any(|(i, _)| {
            let before = upper[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric() && c != '_');
            let after = upper[i + w.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric() && c != '_');
            before && after
        })
    };
    if word("STDIN") {
        Some(Copy::In)
    } else if word("STDOUT") {
        Some(Copy::Out)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(ident("users"), "users");
        assert_eq!(ident("Users"), "\"Users\"");
        assert_eq!(ident("user"), "\"user\"");
        assert_eq!(ident("a b"), "\"a b\"");
        assert_eq!(ident("x\"y"), "\"x\"\"y\"");
        assert_eq!(ident("t$1"), "t$1");
        assert_eq!(qualified("public", "Order"), "public.\"Order\"");
        assert_eq!(literal("o'k"), "'o''k'");
    }

    #[test]
    fn tags() {
        assert_eq!(command_tag("insert into t values (1)", 3), "INSERT 0 3");
        assert_eq!(command_tag("-- x\nupdate t set a = 1", 2), "UPDATE 2");
        assert_eq!(command_tag("CREATE TEMP TABLE t (a int)", 0), "CREATE TABLE");
        assert_eq!(command_tag("create or replace function f()", 0), "CREATE FUNCTION");
        assert_eq!(command_tag("create materialized view v as select 1", 0), "CREATE MATERIALIZED VIEW");
        assert_eq!(command_tag("drop table if exists t", 0), "DROP TABLE");
        assert_eq!(command_tag("start transaction", 0), "START TRANSACTION");
        assert_eq!(command_tag("set search_path = x", 0), "SET");
        assert_eq!(command_tag("with d as (delete from t returning 1) select 1", 1), "1 row affected");
    }

    #[test]
    fn transactions() {
        assert_eq!(transaction_effect("begin"), Some(true));
        assert_eq!(transaction_effect("START TRANSACTION ISOLATION LEVEL SERIALIZABLE"), Some(true));
        assert_eq!(transaction_effect("commit"), Some(false));
        assert_eq!(transaction_effect("rollback"), Some(false));
        assert_eq!(transaction_effect("rollback to savepoint a"), None);
        assert_eq!(transaction_effect("select 1"), None);
    }

    #[test]
    fn copies() {
        assert_eq!(copy_kind("copy t to stdout with csv"), Some(Copy::Out));
        assert_eq!(copy_kind("COPY t FROM STDIN"), Some(Copy::In));
        assert_eq!(copy_kind("copy t to '/tmp/x'"), None);
        assert_eq!(copy_kind("select 'stdin'"), None);
    }
}
