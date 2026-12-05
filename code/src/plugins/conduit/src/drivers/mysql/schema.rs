//! The sidebar tree and completions, read from `information_schema`.
//!
//! ```text
//! app                      database (system ones last)
//! ├─ Tables
//! │  └─ users              table: SELECT … LIMIT 100
//! │     ├─ Columns
//! │     ├─ Indexes
//! │     └─ Foreign keys
//! ├─ Views
//! │  └─ active_users       view → its columns
//! ├─ Procedures
//! ├─ Functions
//! └─ Triggers
//! ```

use mysql_async::{Row, Value as My, prelude::Queryable};

use crate::core::{Completion, CompletionKind, Node, NodeKind, Result};
use crate::drivers::mysql::{
    driver::MySql,
    error,
    quote::{ident, literal, qualified},
};

/// The server's own databases, listed after the user's.
const SYSTEM: &[&str] = &["information_schema", "mysql", "performance_schema", "sys"];

/// The most completion items returned.
const MAX_COMPLETIONS: usize = 5000;

const TABLES: &str = "Tables";
const VIEWS: &str = "Views";
const PROCEDURES: &str = "Procedures";
const FUNCTIONS: &str = "Functions";
const TRIGGERS: &str = "Triggers";
const COLUMNS: &str = "Columns";
const INDEXES: &str = "Indexes";
const FOREIGN_KEYS: &str = "Foreign keys";

/// The children of the node at `path`.
pub async fn children(db: &MySql, path: &[String]) -> Result<Vec<Node>> {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    match path.as_slice() {
        [] => databases(db).await,
        [_] => Ok(folders(path[0])),
        [schema, TABLES] => tables(db, schema, false).await,
        [schema, VIEWS] => tables(db, schema, true).await,
        [schema, kind @ (PROCEDURES | FUNCTIONS)] => routines(db, schema, kind).await,
        [schema, TRIGGERS] => triggers(db, schema).await,
        [_, TABLES, _] => Ok(vec![
            Node::branch(COLUMNS, NodeKind::Folder),
            Node::branch(INDEXES, NodeKind::Folder),
            Node::branch(FOREIGN_KEYS, NodeKind::Folder),
        ]),
        [schema, VIEWS, view] => columns(db, schema, view).await,
        [schema, TABLES, table, COLUMNS] => columns(db, schema, table).await,
        [schema, TABLES, table, INDEXES] => indexes(db, schema, table).await,
        [schema, TABLES, table, FOREIGN_KEYS] => foreign_keys(db, schema, table).await,
        _ => Ok(Vec::new()),
    }
}

/// Names to complete: databases, tables and views, routines, then columns
/// (the current database's first), at most [`MAX_COMPLETIONS`].
pub async fn completions(db: &MySql) -> Result<Vec<Completion>> {
    let mut out = Vec::new();
    for row in rows(db, "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME", vec![]).await? {
        out.push(Completion::new(text(&row, 0), CompletionKind::Database));
    }
    let not_system = format!("NOT IN ({})", SYSTEM.iter().map(|s| literal(s)).collect::<Vec<_>>().join(", "));
    let sql = format!(
        "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA {not_system} \
         ORDER BY TABLE_SCHEMA = DATABASE() DESC, TABLE_SCHEMA, TABLE_NAME LIMIT {MAX_COMPLETIONS}"
    );
    for row in rows(db, &sql, vec![]).await? {
        let view = text(&row, 2).contains("VIEW");
        let kind = if view { CompletionKind::View } else { CompletionKind::Table };
        out.push(Completion::new(text(&row, 1), kind).detail(text(&row, 0)));
    }
    let sql = format!(
        "SELECT ROUTINE_SCHEMA, ROUTINE_NAME, ROUTINE_TYPE FROM information_schema.ROUTINES \
         WHERE ROUTINE_SCHEMA {not_system} ORDER BY ROUTINE_SCHEMA = DATABASE() DESC, ROUTINE_NAME LIMIT {MAX_COMPLETIONS}"
    );
    for row in rows(db, &sql, vec![]).await? {
        let detail = format!("{}.{} {}", text(&row, 0), text(&row, 1), text(&row, 2).to_lowercase());
        out.push(Completion::new(text(&row, 1), CompletionKind::Function).detail(detail));
    }
    let left = MAX_COMPLETIONS.saturating_sub(out.len());
    if left > 0 {
        let sql = format!(
            "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE FROM information_schema.COLUMNS WHERE TABLE_SCHEMA {not_system} \
             ORDER BY TABLE_SCHEMA = DATABASE() DESC, TABLE_SCHEMA, TABLE_NAME, ORDINAL_POSITION LIMIT {left}"
        );
        for row in rows(db, &sql, vec![]).await? {
            let detail = format!("{}.{} {}", text(&row, 0), text(&row, 1), text(&row, 2));
            out.push(Completion::new(text(&row, 1), CompletionKind::Column).detail(detail));
        }
    }
    out.truncate(MAX_COMPLETIONS);
    Ok(out)
}

/// Every database, the system ones last.
async fn databases(db: &MySql) -> Result<Vec<Node>> {
    let names: Vec<String> =
        rows(db, "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME", vec![])
            .await?
            .iter()
            .map(|r| text(r, 0))
            .collect();
    let (system, user): (Vec<String>, Vec<String>) =
        names.into_iter().partition(|n| SYSTEM.contains(&n.to_ascii_lowercase().as_str()));
    let node = |name: String, system: bool| {
        let node = Node::branch(&name, NodeKind::Database).action("Use", format!("USE {}", ident(&name))).action(
            "Table sizes",
            format!(
                "SELECT TABLE_NAME, ENGINE, TABLE_ROWS, DATA_LENGTH, INDEX_LENGTH FROM information_schema.TABLES \
                 WHERE TABLE_SCHEMA = {} ORDER BY DATA_LENGTH + INDEX_LENGTH DESC",
                literal(&name)
            ),
        );
        if system { node.detail("system") } else { node }
    };
    Ok(user.into_iter().map(|n| node(n, false)).chain(system.into_iter().map(|n| node(n, true))).collect())
}

/// The groups under a database.
fn folders(_schema: &str) -> Vec<Node> {
    [TABLES, VIEWS, PROCEDURES, FUNCTIONS, TRIGGERS]
        .into_iter()
        .map(|f| Node::branch(f, NodeKind::Folder))
        .collect()
}

/// The tables (or views) of `schema`.
async fn tables(db: &MySql, schema: &str, views: bool) -> Result<Vec<Node>> {
    let filter = if views { "LIKE '%VIEW'" } else { "NOT LIKE '%VIEW'" };
    let sql = format!(
        "SELECT TABLE_NAME, ENGINE, TABLE_ROWS FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? AND TABLE_TYPE {filter} ORDER BY TABLE_NAME"
    );
    Ok(rows(db, &sql, vec![schema.into()]).await?.iter().map(|r| table_node(schema, r, views)).collect())
}

/// A table or view node from `(name, engine, rows)`.
fn table_node(schema: &str, row: &[Option<String>], view: bool) -> Node {
    let name = text(row, 0);
    let q = qualified(schema, &name);
    let node = Node::branch(&name, if view { NodeKind::View } else { NodeKind::Table })
        .query(format!("SELECT * FROM {q} LIMIT 100"))
        .action("Count rows", format!("SELECT COUNT(*) FROM {q}"))
        .action("Columns", format!("SHOW FULL COLUMNS FROM {q}"));
    if view {
        return node.action("DDL", format!("SHOW CREATE VIEW {q}"));
    }
    let detail = match (row.get(1).cloned().flatten(), row.get(2).cloned().flatten()) {
        (Some(engine), Some(n)) => format!("{engine} · ~{n} rows"),
        (Some(engine), None) => engine,
        (None, Some(n)) => format!("~{n} rows"),
        (None, None) => String::new(),
    };
    let node = node.action("Indexes", format!("SHOW INDEX FROM {q}")).action(
        "Foreign keys",
        format!(
            "SELECT CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
             FROM information_schema.KEY_COLUMN_USAGE WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} \
             AND REFERENCED_TABLE_NAME IS NOT NULL ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
            literal(schema),
            literal(&name)
        ),
    );
    let node = node.action("DDL", format!("SHOW CREATE TABLE {q}"));
    if detail.is_empty() { node } else { node.detail(detail) }
}

/// The procedures or functions of `schema`.
async fn routines(db: &MySql, schema: &str, kind: &str) -> Result<Vec<Node>> {
    let (routine, node_kind) =
        if kind == PROCEDURES { ("PROCEDURE", NodeKind::Procedure) } else { ("FUNCTION", NodeKind::Function) };
    let sql = "SELECT ROUTINE_NAME, DTD_IDENTIFIER FROM information_schema.ROUTINES \
               WHERE ROUTINE_SCHEMA = ? AND ROUTINE_TYPE = ? ORDER BY ROUTINE_NAME";
    let rows = rows(db, sql, vec![schema.into(), routine.into()]).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let name = text(r, 0);
            let node = Node::leaf(&name, node_kind)
                .query(format!("SHOW CREATE {routine} {}", qualified(schema, &name)))
                .action("DDL", format!("SHOW CREATE {routine} {}", qualified(schema, &name)));
            match r.get(1).cloned().flatten() {
                Some(returns) => node.detail(format!("returns {returns}")),
                None => node,
            }
        })
        .collect())
}

/// The triggers of `schema` (`BEFORE INSERT ON users`).
async fn triggers(db: &MySql, schema: &str) -> Result<Vec<Node>> {
    let sql = "SELECT TRIGGER_NAME, ACTION_TIMING, EVENT_MANIPULATION, EVENT_OBJECT_TABLE \
               FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ? ORDER BY TRIGGER_NAME";
    let rows = rows(db, sql, vec![schema.into()]).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let name = text(r, 0);
            let ddl = format!("SHOW CREATE TRIGGER {}", qualified(schema, &name));
            Node::leaf(&name, NodeKind::Trigger)
                .detail(format!("{} {} ON {}", text(r, 1), text(r, 2), text(r, 3)))
                .query(&ddl)
                .action("DDL", ddl)
        })
        .collect())
}

/// The columns of `table` (`int unsigned · not null · PRI · auto_increment`).
async fn columns(db: &MySql, schema: &str, table: &str) -> Result<Vec<Node>> {
    let sql = "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, EXTRA, COLUMN_DEFAULT \
               FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION";
    let rows = rows(db, sql, vec![schema.into(), table.into()]).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let mut detail = vec![text(r, 1)];
            if text(r, 2) == "NO" {
                detail.push("not null".into());
            }
            detail.extend([text(r, 3), text(r, 4)].into_iter().filter(|s| !s.is_empty()));
            if let Some(default) = r.get(5).cloned().flatten() {
                detail.push(format!("default {default}"));
            }
            Node::leaf(text(r, 0), NodeKind::Column).detail(detail.join(" · "))
        })
        .collect())
}

/// The indexes of `table` (`unique (a, b)`).
async fn indexes(db: &MySql, schema: &str, table: &str) -> Result<Vec<Node>> {
    let sql = "SELECT INDEX_NAME, MIN(NON_UNIQUE), GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX SEPARATOR ', '), \
               MIN(INDEX_TYPE) FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
               GROUP BY INDEX_NAME ORDER BY INDEX_NAME = 'PRIMARY' DESC, INDEX_NAME";
    let rows = rows(db, sql, vec![schema.into(), table.into()]).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let unique = if text(r, 1) == "0" { "unique " } else { "" };
            Node::leaf(text(r, 0), NodeKind::Index).detail(format!("{unique}{} ({})", text(r, 3), text(r, 2)))
        })
        .collect())
}

/// The foreign keys of `table` (`(user_id) → app.users(id)`).
async fn foreign_keys(db: &MySql, schema: &str, table: &str) -> Result<Vec<Node>> {
    let sql = "SELECT CONSTRAINT_NAME, GROUP_CONCAT(COLUMN_NAME ORDER BY ORDINAL_POSITION SEPARATOR ', '), \
               MIN(REFERENCED_TABLE_SCHEMA), MIN(REFERENCED_TABLE_NAME), \
               GROUP_CONCAT(REFERENCED_COLUMN_NAME ORDER BY ORDINAL_POSITION SEPARATOR ', ') \
               FROM information_schema.KEY_COLUMN_USAGE WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
               AND REFERENCED_TABLE_NAME IS NOT NULL GROUP BY CONSTRAINT_NAME ORDER BY CONSTRAINT_NAME";
    let rows = rows(db, sql, vec![schema.into(), table.into()]).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let detail = format!("({}) → {}.{}({})", text(r, 1), text(r, 2), text(r, 3), text(r, 4));
            Node::leaf(text(r, 0), NodeKind::Constraint).detail(detail)
        })
        .collect())
}

/// Run a metadata query on a pooled connection; each cell as text.
async fn rows(db: &MySql, sql: &str, params: Vec<My>) -> Result<Vec<Vec<Option<String>>>> {
    let mut conn = db.meta().await?;
    let rows: Vec<Row> = conn.exec(sql, params).await.map_err(error::map)?;
    Ok(rows.into_iter().map(|r| r.unwrap().into_iter().map(cell).collect()).collect())
}

/// A metadata cell as text (`None` for NULL).
fn cell(v: My) -> Option<String> {
    match v {
        My::NULL => None,
        My::Bytes(b) => Some(String::from_utf8_lossy(&b).into_owned()),
        My::Int(n) => Some(n.to_string()),
        My::UInt(n) => Some(n.to_string()),
        My::Float(f) => Some(f.to_string()),
        My::Double(f) => Some(f.to_string()),
        other => Some(other.as_sql(true)),
    }
}

/// Cell `i` of `row`, `""` for NULL.
fn text(row: &[Option<String>], i: usize) -> String {
    row.get(i).cloned().flatten().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_nodes() {
        let row = vec![Some("order items".into()), Some("InnoDB".into()), Some("12".into())];
        let node = table_node("app", &row, false);
        assert_eq!(node.query.as_deref(), Some("SELECT * FROM `app`.`order items` LIMIT 100"));
        assert_eq!(node.detail.as_deref(), Some("InnoDB · ~12 rows"));
        let labels: Vec<&str> = node.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, ["Count rows", "Columns", "Indexes", "Foreign keys", "DDL"]);
        assert_eq!(node.actions[4].query, "SHOW CREATE TABLE `app`.`order items`");

        let view = table_node("app", &[Some("v".into()), None, None], true);
        assert_eq!(view.kind, NodeKind::View);
        assert_eq!(view.actions.last().unwrap().query, "SHOW CREATE VIEW `app`.`v`");
    }

    #[test]
    fn cells() {
        assert_eq!(cell(My::NULL), None);
        assert_eq!(cell(My::Bytes(b"x".to_vec())).as_deref(), Some("x"));
        assert_eq!(cell(My::UInt(3)).as_deref(), Some("3"));
    }
}
