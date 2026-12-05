//! The sidebar tree and completions, read from the `system` tables.
//!
//! ```text
//! analytics                 database (system ones last)
//! └─ events                 table (engine, rows): SELECT … LIMIT 100
//!    └─ ts                  column (type, key)
//! ```

use crate::core::{Completion, CompletionKind, Node, NodeKind, Result, Value};
use crate::drivers::clickhouse::{
    driver::ClickHouse,
    quote::{ident, literal, qualified},
};

/// The server's own databases, listed after the user's.
const SYSTEM: &[&str] = &["system", "information_schema", "INFORMATION_SCHEMA"];

/// The most completion items returned.
const MAX_COMPLETIONS: usize = 5000;
/// How many of them are kept for built-in functions.
const FUNCTION_SHARE: usize = 1500;

/// The children of the node at `path`.
pub async fn children(db: &ClickHouse, path: &[String]) -> Result<Vec<Node>> {
    match path {
        [] => databases(db).await,
        [database] => tables(db, database).await,
        [database, table] => columns(db, database, table).await,
        _ => Ok(Vec::new()),
    }
}

/// Names to complete: databases, tables, columns (the connection's database
/// first), then built-in functions, at most [`MAX_COMPLETIONS`].
pub async fn completions(db: &ClickHouse) -> Result<Vec<Completion>> {
    let current = db.database().unwrap_or("default");
    let params = [("param_current", current)];
    let mut out = Vec::new();
    for row in db.rows("SELECT name FROM system.databases ORDER BY name", &[]).await? {
        out.push(Completion::new(text(&row, 0), CompletionKind::Database));
    }
    let not_system = SYSTEM.iter().map(|s| literal(s)).collect::<Vec<_>>().join(", ");
    let sql = format!(
        "SELECT database, name, engine FROM system.tables WHERE database NOT IN ({not_system}) \
         ORDER BY database != {{current:String}}, database, name LIMIT {MAX_COMPLETIONS}"
    );
    for row in db.rows(&sql, &params).await? {
        let kind = if text(&row, 2).ends_with("View") { CompletionKind::View } else { CompletionKind::Table };
        out.push(Completion::new(text(&row, 1), kind).detail(text(&row, 0)));
    }
    let left = MAX_COMPLETIONS.saturating_sub(out.len() + FUNCTION_SHARE);
    if left > 0 {
        let sql = format!(
            "SELECT table, name, type FROM system.columns WHERE database NOT IN ({not_system}) \
             ORDER BY database != {{current:String}}, database, table, position LIMIT {left}"
        );
        for row in db.rows(&sql, &params).await? {
            let detail = format!("{}.{} {}", text(&row, 0), text(&row, 1), text(&row, 2));
            out.push(Completion::new(text(&row, 1), CompletionKind::Column).detail(detail));
        }
    }
    let left = MAX_COMPLETIONS.saturating_sub(out.len());
    if left > 0 {
        let sql = format!(
            "SELECT name, is_aggregate FROM system.functions WHERE alias_to = '' AND name NOT LIKE '\\\\_%' \
             ORDER BY name LIMIT {left}"
        );
        for row in db.rows(&sql, &[]).await? {
            let detail = if row.get(1) == Some(&Value::UInt(1)) { "aggregate function" } else { "function" };
            out.push(Completion::new(text(&row, 0), CompletionKind::Function).detail(detail));
        }
    }
    out.truncate(MAX_COMPLETIONS);
    Ok(out)
}

/// Every database, the system ones last.
async fn databases(db: &ClickHouse) -> Result<Vec<Node>> {
    let rows = db.rows("SELECT name, engine FROM system.databases ORDER BY name", &[]).await?;
    let (system, user): (Vec<_>, Vec<_>) = rows.iter().partition(|r| SYSTEM.contains(&text(r, 0).as_str()));
    Ok(user
        .into_iter()
        .map(|r| Node::branch(text(r, 0), NodeKind::Database).detail(text(r, 1)))
        .chain(system.into_iter().map(|r| Node::branch(text(r, 0), NodeKind::Database).detail("system")))
        .collect())
}

/// The tables and views of `database`.
async fn tables(db: &ClickHouse, database: &str) -> Result<Vec<Node>> {
    let sql = "SELECT name, engine, total_rows FROM system.tables WHERE database = {db:String} ORDER BY name";
    let rows = db.rows(sql, &[("param_db", database)]).await?;
    Ok(rows.iter().map(|r| table_node(database, &text(r, 0), &text(r, 1), r.get(2))).collect())
}

/// A table or view node (`MergeTree · 1200 rows`).
fn table_node(database: &str, name: &str, engine: &str, rows: Option<&Value>) -> Node {
    let q = qualified(database, name);
    let view = engine.ends_with("View");
    let mut detail = engine.to_owned();
    if let Some(n) = rows.filter(|v| !v.is_null()) {
        detail.push_str(&format!(" · {n} rows"));
    }
    let node = Node::branch(name, if view { NodeKind::View } else { NodeKind::Table })
        .detail(detail)
        .query(format!("SELECT * FROM {q} LIMIT 100"))
        .action("Count rows", format!("SELECT count() FROM {q}"))
        .action("Describe", format!("DESCRIBE TABLE {q}"));
    let node = if view {
        node
    } else {
        node.action(
            "Indexes",
            format!(
                "SELECT 'sorting key' AS kind, sorting_key AS expr FROM system.tables WHERE database = {d} AND name = {t} \
                 UNION ALL SELECT 'primary key', primary_key FROM system.tables WHERE database = {d} AND name = {t} \
                 UNION ALL SELECT 'partition key', partition_key FROM system.tables WHERE database = {d} AND name = {t} \
                 UNION ALL SELECT concat('skip index ', name, ' (', type, ')'), expr FROM system.data_skipping_indices \
                 WHERE database = {d} AND table = {t}",
                d = literal(database),
                t = literal(name)
            ),
        )
        .action(
            "Parts",
            format!(
                "SELECT partition, name, rows, formatReadableSize(bytes_on_disk) AS size FROM system.parts \
                 WHERE active AND database = {} AND table = {} ORDER BY partition, name",
                literal(database),
                literal(name)
            ),
        )
    };
    node.action("DDL", format!("SHOW CREATE TABLE {q}"))
}

/// The columns of `table` (`UInt64 · primary key · DEFAULT now()`).
async fn columns(db: &ClickHouse, database: &str, table: &str) -> Result<Vec<Node>> {
    let sql = "SELECT name, type, is_in_primary_key, default_kind, default_expression, comment FROM system.columns \
               WHERE database = {db:String} AND table = {t:String} ORDER BY position";
    let rows = db.rows(sql, &[("param_db", database), ("param_t", table)]).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let mut detail = vec![text(r, 1)];
            if r.get(2) == Some(&Value::UInt(1)) {
                detail.push("primary key".into());
            }
            if !text(r, 3).is_empty() {
                detail.push(format!("{} {}", text(r, 3), text(r, 4)));
            }
            if !text(r, 5).is_empty() {
                detail.push(text(r, 5));
            }
            Node::leaf(text(r, 0), NodeKind::Column).detail(detail.join(" · ")).query(format!(
                "SELECT {} FROM {} LIMIT 100",
                ident(&text(r, 0)),
                qualified(database, table)
            ))
        })
        .collect())
}

/// Cell `i` of `row` as text, `""` for NULL.
fn text(row: &[Value], i: usize) -> String {
    match row.get(i) {
        None | Some(Value::Null) => String::new(),
        Some(v) => v.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_nodes() {
        let node = table_node("db", "events", "MergeTree", Some(&Value::UInt(12)));
        assert_eq!(node.detail.as_deref(), Some("MergeTree · 12 rows"));
        assert_eq!(node.query.as_deref(), Some("SELECT * FROM `db`.`events` LIMIT 100"));
        let labels: Vec<&str> = node.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, ["Count rows", "Describe", "Indexes", "Parts", "DDL"]);
        let view = table_node("db", "v", "MaterializedView", None);
        assert_eq!(view.kind, NodeKind::View);
        assert_eq!(view.detail.as_deref(), Some("MaterializedView"));
    }
}
