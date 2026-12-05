//! `DESCRIBE`, run here as cqlsh does (the server doesn't know it before
//! Cassandra 4): the CQL that recreates a keyspace, table or type,
//! rebuilt from `system_schema`.

use crate::core::{Error, Output, Result, Table};
use scylla::value::CqlValue;

use crate::drivers::cassandra::{
    client::{Cassandra, literal, text},
    schema::{self, Column, Index, UserType, View, text_map},
};

/// Words that must be quoted as identifiers.
const RESERVED: &[&str] = &[
    "add",
    "allow",
    "alter",
    "and",
    "apply",
    "asc",
    "authorize",
    "batch",
    "begin",
    "by",
    "columnfamily",
    "create",
    "delete",
    "desc",
    "describe",
    "drop",
    "entries",
    "execute",
    "from",
    "full",
    "grant",
    "if",
    "in",
    "index",
    "infinity",
    "insert",
    "into",
    "is",
    "keyspace",
    "limit",
    "materialized",
    "mbean",
    "mbeans",
    "modify",
    "nan",
    "norecursive",
    "not",
    "null",
    "of",
    "on",
    "or",
    "order",
    "primary",
    "rename",
    "replace",
    "revoke",
    "schema",
    "select",
    "set",
    "table",
    "to",
    "token",
    "truncate",
    "unlogged",
    "unset",
    "update",
    "use",
    "using",
    "view",
    "where",
    "with",
];

/// `name`, quoted only when CQL needs it.
pub(crate) fn quote(name: &str) -> String {
    let plain = name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED.contains(&name);
    if plain { name.to_owned() } else { crate::drivers::cassandra::client::ident(name) }
}

/// What a `DESCRIBE` statement asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Describe {
    Keyspaces,
    /// The tables of the current keyspace (of all user keyspaces when none
    /// is current).
    Tables,
    Keyspace(Option<String>),
    /// `(keyspace, table)`.
    Table(Option<String>, String),
    Type(Option<String>, String),
}

/// Parse a `DESCRIBE` / `DESC` statement; `None` for any other statement.
pub(crate) fn parse(cql: &str) -> Result<Option<Describe>> {
    let mut words = cql.split_whitespace();
    let Some(first) = words.next() else { return Ok(None) };
    if !(first.eq_ignore_ascii_case("describe") || first.eq_ignore_ascii_case("desc")) {
        return Ok(None);
    }
    let usage = "usage: DESCRIBE KEYSPACES | TABLES | KEYSPACE [ks] | TABLE [ks.]t | TYPE [ks.]t";
    let what = words.next().ok_or_else(|| Error::parse(usage))?;
    let arg = words.next();
    if words.next().is_some() {
        return Err(Error::parse(usage));
    }
    let name = |arg: Option<&str>| -> Result<(Option<String>, String)> {
        let arg = arg.ok_or_else(|| Error::parse(usage))?;
        Ok(split_name(arg))
    };
    Ok(Some(match what.to_ascii_lowercase().as_str() {
        "keyspaces" => Describe::Keyspaces,
        "tables" => Describe::Tables,
        "keyspace" | "schema" => Describe::Keyspace(arg.map(ident_value)),
        "table" | "columnfamily" => {
            let (ks, t) = name(arg)?;
            Describe::Table(ks, t)
        },
        "type" => {
            let (ks, t) = name(arg)?;
            Describe::Type(ks, t)
        },
        _ if arg.is_none() => {
            let (ks, t) = split_name(what);
            Describe::Table(ks, t)
        },
        _ => return Err(Error::parse(usage)),
    }))
}

/// `ks.t` or `t`, each part unquoted (`"Ks".t` → `Ks`, `t`).
fn split_name(s: &str) -> (Option<String>, String) {
    // A dot outside quotes separates the keyspace.
    let mut in_quotes = false;
    for (i, c) in s.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            '.' if !in_quotes => return (Some(ident_value(&s[..i])), ident_value(&s[i + 1..])),
            _ => {},
        }
    }
    (None, ident_value(s))
}

/// An identifier as written to its name: quoted keeps case, unquoted is
/// lowercase.
fn ident_value(s: &str) -> String {
    match s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None => s.to_lowercase(),
    }
}

/// Run `cql` when it is a `DESCRIBE`.
pub(crate) async fn run(db: &Cassandra, cql: &str) -> Result<Option<Output>> {
    let Some(what) = parse(cql)? else { return Ok(None) };
    let current = db.session.get_keyspace().map(|k| k.to_string());
    let keyspace = |ks: Option<String>| -> Result<String> {
        ks.or_else(|| current.clone())
            .ok_or_else(|| Error::parse("no keyspace: name one (ks.t) or USE one first"))
    };
    Ok(Some(match what {
        Describe::Keyspaces => {
            let mut t = Table::new(["keyspace_name"]);
            for (ks, _) in db.keyspaces().await? {
                t.push_row([ks]);
            }
            t.into()
        },
        Describe::Tables => {
            let mut t = Table::new(["keyspace_name", "table_name"]);
            let keyspaces = match &current {
                Some(ks) => vec![ks.clone()],
                None => db.keyspaces().await?.into_iter().map(|(k, _)| k).filter(|k| !schema::is_system(k)).collect(),
            };
            for ks in keyspaces {
                for table in db.names(&ks, "tables").await? {
                    t.push_row([ks.clone(), table]);
                }
            }
            t.into()
        },
        Describe::Keyspace(ks) => Output::text_as(keyspace_cql(db, &keyspace(ks)?).await?, "sql"),
        Describe::Table(ks, table) => {
            let ks = keyspace(ks)?;
            let columns = db.columns(&ks, &table).await?;
            if columns.is_empty() {
                return Err(Error::query(format!("table {ks}.{table} not found")));
            }
            let mut out = table_cql(db, &ks, &table, &columns).await?;
            for index in db.indexes(&ks, Some(&table)).await? {
                out.push('\n');
                out.push_str(&index_cql(&ks, &index));
            }
            Output::text_as(out, "sql")
        },
        Describe::Type(ks, name) => {
            let ks = keyspace(ks)?;
            let ty = db.types(&ks).await?.into_iter().find(|t| t.name == name);
            let ty = ty.ok_or_else(|| Error::query(format!("type {ks}.{name} not found")))?;
            Output::text_as(type_cql(&ks, &ty), "sql")
        },
    }))
}

async fn keyspace_cql(db: &Cassandra, ks: &str) -> Result<String> {
    let rows = db
        .rows(&format!(
            "SELECT replication, durable_writes FROM system_schema.keyspaces WHERE keyspace_name = {}",
            literal(ks)
        ))
        .await?;
    let row = rows.first().ok_or_else(|| Error::query(format!("keyspace {ks} not found")))?;
    let durable = !matches!(row.columns.get(1).and_then(Option::as_ref), Some(CqlValue::Boolean(false)));
    let mut out = format!(
        "CREATE KEYSPACE {} WITH replication = {} AND durable_writes = {durable};\n",
        quote(ks),
        map_literal(&text_map(row, 0))
    );
    for ty in db.types(ks).await? {
        out.push('\n');
        out.push_str(&type_cql(ks, &ty));
    }
    let indexes = db.indexes(ks, None).await?;
    for table in db.names(ks, "tables").await? {
        let columns = db.columns(ks, &table).await?;
        out.push('\n');
        out.push_str(&table_cql(db, ks, &table, &columns).await?);
        for index in indexes.iter().filter(|i| i.table == table) {
            out.push('\n');
            out.push_str(&index_cql(ks, index));
        }
    }
    for view in db.views(ks).await? {
        let columns = db.columns(ks, &view.name).await?;
        out.push('\n');
        out.push_str(&view_cql(ks, &view, &columns));
    }
    Ok(out)
}

/// `{'class': 'SimpleStrategy', 'replication_factor': '1'}`.
fn map_literal(pairs: &[(String, String)]) -> String {
    let items: Vec<String> = pairs.iter().map(|(k, v)| format!("{}: {}", literal(k), literal(v))).collect();
    format!("{{{}}}", items.join(", "))
}

/// `PRIMARY KEY ((p1, p2), c1, c2)` and the clustering order, from columns
/// in key order.
fn primary_key(columns: &[Column]) -> (String, Option<String>) {
    let partition: Vec<String> = columns.iter().filter(|c| c.kind == "partition_key").map(|c| quote(&c.name)).collect();
    let clustering: Vec<&Column> = columns.iter().filter(|c| c.kind == "clustering").collect();
    let mut key = if partition.len() == 1 { partition[0].clone() } else { format!("({})", partition.join(", ")) };
    for c in &clustering {
        key.push_str(", ");
        key.push_str(&quote(&c.name));
    }
    let order = (!clustering.is_empty()).then(|| {
        let parts: Vec<String> = clustering
            .iter()
            .map(|c| format!("{} {}", quote(&c.name), if c.order == "desc" { "DESC" } else { "ASC" }))
            .collect();
        format!("CLUSTERING ORDER BY ({})", parts.join(", "))
    });
    (format!("PRIMARY KEY ({key})"), order)
}

/// `CREATE TABLE` for a table, with its main options.
pub(crate) async fn table_cql(db: &Cassandra, ks: &str, table: &str, columns: &[Column]) -> Result<String> {
    let mut out = format!("CREATE TABLE {}.{} (\n", quote(ks), quote(table));
    for c in columns {
        let suffix = if c.kind == "static" { " static" } else { "" };
        out.push_str(&format!("    {} {}{suffix},\n", quote(&c.name), c.ty));
    }
    let (key, order) = primary_key(columns);
    out.push_str(&format!("    {key}\n)"));
    let mut with: Vec<String> = order.into_iter().collect();
    let options = db
        .rows(&format!(
            "SELECT comment, default_time_to_live, gc_grace_seconds, bloom_filter_fp_chance, caching, compaction, \
             compression FROM system_schema.tables WHERE keyspace_name = {} AND table_name = {}",
            literal(ks),
            literal(table)
        ))
        .await?;
    if let Some(row) = options.first() {
        with.push(format!("comment = {}", literal(&text(row, 0))));
        for (i, name) in [(1, "default_time_to_live"), (2, "gc_grace_seconds"), (3, "bloom_filter_fp_chance")] {
            let v = text(row, i);
            if !v.is_empty() {
                with.push(format!("{name} = {v}"));
            }
        }
        for (i, name) in [(4, "caching"), (5, "compaction"), (6, "compression")] {
            let pairs = text_map(row, i);
            if !pairs.is_empty() {
                with.push(format!("{name} = {}", map_literal(&pairs)));
            }
        }
    }
    if !with.is_empty() {
        out.push_str(" WITH ");
        out.push_str(&with.join("\n    AND "));
    }
    out.push_str(";\n");
    Ok(out)
}

pub(crate) fn index_cql(ks: &str, index: &Index) -> String {
    let target = index.option("target").unwrap_or("?");
    let target = if target.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        quote(target)
    } else {
        target.to_owned()
    };
    match (index.kind.as_str(), index.option("class_name")) {
        ("CUSTOM", Some(class)) => format!(
            "CREATE CUSTOM INDEX {} ON {}.{} ({target}) USING {};\n",
            quote(&index.name),
            quote(ks),
            quote(&index.table),
            literal(class)
        ),
        _ => format!("CREATE INDEX {} ON {}.{} ({target});\n", quote(&index.name), quote(ks), quote(&index.table)),
    }
}

fn type_cql(ks: &str, ty: &UserType) -> String {
    let fields: Vec<String> = ty.fields.iter().map(|(n, t)| format!("    {} {t}", quote(n))).collect();
    format!("CREATE TYPE {}.{} (\n{}\n);\n", quote(ks), quote(&ty.name), fields.join(",\n"))
}

fn view_cql(ks: &str, view: &View, columns: &[Column]) -> String {
    let selected = if view.all_columns {
        "*".to_owned()
    } else {
        columns.iter().map(|c| quote(&c.name)).collect::<Vec<_>>().join(", ")
    };
    let (key, order) = primary_key(columns);
    let mut out = format!(
        "CREATE MATERIALIZED VIEW {}.{} AS\n    SELECT {selected}\n    FROM {}.{}\n    WHERE {}\n    {key}",
        quote(ks),
        quote(&view.name),
        quote(ks),
        quote(&view.base),
        view.where_clause
    );
    if let Some(order) = order {
        out.push_str(&format!("\n    WITH {order}"));
    }
    out.push_str(";\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str, kind: &str, position: i32, order: &str) -> Column {
        Column { name: name.into(), ty: ty.into(), kind: kind.into(), position, order: order.into() }
    }

    #[test]
    fn parses_describe() {
        assert_eq!(parse("SELECT 1").unwrap(), None);
        assert_eq!(parse("desc keyspaces").unwrap(), Some(Describe::Keyspaces));
        assert_eq!(
            parse("DESCRIBE TABLE shop.Orders").unwrap(),
            Some(Describe::Table(Some("shop".into()), "orders".into()))
        );
        assert_eq!(
            parse("describe table \"Shop\".\"Odd.Name\"").unwrap(),
            Some(Describe::Table(Some("Shop".into()), "Odd.Name".into()))
        );
        assert_eq!(parse("describe orders").unwrap(), Some(Describe::Table(None, "orders".into())));
        assert_eq!(parse("DESCRIBE KEYSPACE").unwrap(), Some(Describe::Keyspace(None)));
        assert_eq!(parse("DESCRIBE TYPE ks.addr").unwrap(), Some(Describe::Type(Some("ks".into()), "addr".into())));
        assert!(parse("describe").is_err());
        assert!(parse("describe table").is_err());
        assert!(parse("describe table a b").is_err());
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("orders"), "orders");
        assert_eq!(quote("Orders"), "\"Orders\"");
        assert_eq!(quote("select"), "\"select\"");
        assert_eq!(quote("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn keys_and_order() {
        let cols = [
            col("p1", "int", "partition_key", 0, "none"),
            col("p2", "text", "partition_key", 1, "none"),
            col("ts", "timestamp", "clustering", 0, "desc"),
            col("v", "text", "regular", -1, "none"),
        ];
        let (key, order) = primary_key(&cols);
        assert_eq!(key, "PRIMARY KEY ((p1, p2), ts)");
        assert_eq!(order.as_deref(), Some("CLUSTERING ORDER BY (ts DESC)"));
        let (key, order) = primary_key(&cols[..1]);
        assert_eq!((key.as_str(), order), ("PRIMARY KEY (p1)", None));
    }

    #[test]
    fn indexes_types_views() {
        let ix = Index {
            name: "by_email".into(),
            table: "users".into(),
            kind: "COMPOSITES".into(),
            options: vec![("target".into(), "email".into())],
        };
        assert_eq!(index_cql("ks", &ix), "CREATE INDEX by_email ON ks.users (email);\n");
        let ix = Index { options: vec![("target".into(), "values(tags)".into())], ..ix };
        assert_eq!(index_cql("ks", &ix), "CREATE INDEX by_email ON ks.users (values(tags));\n");
        let ty = UserType { name: "addr".into(), fields: vec![("city".into(), "text".into())] };
        assert_eq!(type_cql("ks", &ty), "CREATE TYPE ks.addr (\n    city text\n);\n");
        let view = View { name: "v".into(), base: "t".into(), where_clause: "a IS NOT NULL".into(), all_columns: true };
        let cql = view_cql("ks", &view, &[col("a", "int", "partition_key", 0, "none")]);
        assert!(
            cql.starts_with("CREATE MATERIALIZED VIEW ks.v AS\n    SELECT *\n    FROM ks.t\n    WHERE a IS NOT NULL"),
            "{cql}"
        );
        assert_eq!(map_literal(&[("class".into(), "SimpleStrategy".into())]), "{'class': 'SimpleStrategy'}");
    }
}
