//! The sidebar tree and completions, read from the catalog views.
//!
//! ```text
//! app                      database (system ones last)
//! └─ dbo                   schema (those with objects, and dbo)
//!    ├─ Tables
//!    │  └─ users           table: SELECT TOP 100 …
//!    │     ├─ Columns
//!    │     └─ Indexes
//!    ├─ Views
//!    │  └─ active_users    view → its columns
//!    ├─ Procedures
//!    └─ Functions
//! ```

use crate::core::{Completion, CompletionKind, Node, NodeKind, Result};
use crate::drivers::mssql::{
    driver::MsSql,
    quote::{ident, literal, qualified},
};

/// The most completion items returned.
const MAX_COMPLETIONS: usize = 5000;

const TABLES: &str = "Tables";
const VIEWS: &str = "Views";
const PROCEDURES: &str = "Procedures";
const FUNCTIONS: &str = "Functions";
const COLUMNS: &str = "Columns";
const INDEXES: &str = "Indexes";

/// The object types listed as functions (scalar, inline, table-valued, CLR).
const FUNCTION_TYPES: &str = "'FN', 'IF', 'TF', 'FS', 'FT'";

/// The children of the node at `path`.
pub async fn children(db: &MsSql, path: &[String]) -> Result<Vec<Node>> {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    match path.as_slice() {
        [] => databases(db).await,
        [database] => schemas(db, database).await,
        [_, _] => Ok([TABLES, VIEWS, PROCEDURES, FUNCTIONS]
            .into_iter()
            .map(|f| Node::branch(f, NodeKind::Folder))
            .collect()),
        [database, schema, TABLES] => tables(db, database, schema, false).await,
        [database, schema, VIEWS] => tables(db, database, schema, true).await,
        [database, schema, kind @ (PROCEDURES | FUNCTIONS)] => routines(db, database, schema, kind).await,
        [_, _, TABLES, _] => Ok(vec![Node::branch(COLUMNS, NodeKind::Folder), Node::branch(INDEXES, NodeKind::Folder)]),
        [database, schema, VIEWS, view] => columns(db, database, schema, view).await,
        [database, schema, TABLES, table, COLUMNS] => columns(db, database, schema, table).await,
        [database, schema, TABLES, table, INDEXES] => indexes(db, database, schema, table).await,
        _ => Ok(Vec::new()),
    }
}

/// Names to complete: databases, then the connection's database's schemas,
/// tables and views, routines and columns, at most [`MAX_COMPLETIONS`].
pub async fn completions(db: &MsSql) -> Result<Vec<Completion>> {
    let mut out = Vec::new();
    for row in db.rows("SELECT name FROM sys.databases ORDER BY name", &[]).await? {
        out.push(Completion::new(text(&row, 0), CompletionKind::Database));
    }
    let schemas = "SELECT s.name FROM sys.schemas s \
                   WHERE EXISTS (SELECT 1 FROM sys.objects o WHERE o.schema_id = s.schema_id) ORDER BY s.name";
    for row in db.rows(schemas, &[]).await? {
        out.push(Completion::new(text(&row, 0), CompletionKind::Schema));
    }
    let objects = format!(
        "SELECT TOP ({MAX_COMPLETIONS}) s.name, o.name, o.type FROM sys.objects o \
         JOIN sys.schemas s ON s.schema_id = o.schema_id \
         WHERE o.is_ms_shipped = 0 AND o.type IN ('U', 'V', 'P', {FUNCTION_TYPES}) ORDER BY o.name"
    );
    for row in db.rows(&objects, &[]).await? {
        let (schema, name, ty) = (text(&row, 0), text(&row, 1), text(&row, 2));
        let kind = match ty.trim() {
            "U" => CompletionKind::Table,
            "V" => CompletionKind::View,
            _ => CompletionKind::Function,
        };
        out.push(Completion::new(name, kind).detail(schema));
    }
    let left = MAX_COMPLETIONS.saturating_sub(out.len());
    if left > 0 {
        let columns = format!(
            "SELECT TOP ({left}) o.name, c.name, TYPE_NAME(c.user_type_id) FROM sys.columns c \
             JOIN sys.objects o ON o.object_id = c.object_id \
             WHERE o.is_ms_shipped = 0 AND o.type IN ('U', 'V') ORDER BY o.name, c.column_id"
        );
        for row in db.rows(&columns, &[]).await? {
            let detail = format!("{}.{} {}", text(&row, 0), text(&row, 1), text(&row, 2));
            out.push(Completion::new(text(&row, 1), CompletionKind::Column).detail(detail));
        }
    }
    out.truncate(MAX_COMPLETIONS);
    Ok(out)
}

/// Every database, the system ones (`master`, `tempdb`, `model`, `msdb`)
/// last.
async fn databases(db: &MsSql) -> Result<Vec<Node>> {
    let sql = "SELECT name, CASE WHEN database_id <= 4 THEN 1 ELSE 0 END, state_desc FROM sys.databases \
               ORDER BY CASE WHEN database_id <= 4 THEN 1 ELSE 0 END, name";
    Ok(db
        .rows(sql, &[])
        .await?
        .iter()
        .map(|r| {
            let name = text(r, 0);
            let mut detail = Vec::new();
            if text(r, 1) == "1" {
                detail.push("system".to_owned());
            }
            let state = text(r, 2);
            if !state.is_empty() && state != "ONLINE" {
                detail.push(state.to_lowercase());
            }
            let node = Node::branch(&name, NodeKind::Database).action("Use", format!("USE {}", ident(&name)));
            if detail.is_empty() { node } else { node.detail(detail.join(" · ")) }
        })
        .collect())
}

/// The schemas of `database` that hold objects, `dbo` first.
async fn schemas(db: &MsSql, database: &str) -> Result<Vec<Node>> {
    let d = ident(database);
    let sql = format!(
        "SELECT s.name FROM {d}.sys.schemas s WHERE s.name = 'dbo' \
         OR EXISTS (SELECT 1 FROM {d}.sys.objects o WHERE o.schema_id = s.schema_id AND o.is_ms_shipped = 0) \
         ORDER BY CASE WHEN s.name = 'dbo' THEN 0 ELSE 1 END, s.name"
    );
    Ok(db.rows(&sql, &[]).await?.iter().map(|r| Node::branch(text(r, 0), NodeKind::Schema)).collect())
}

/// The tables (with their row counts) or views of `schema`.
async fn tables(db: &MsSql, database: &str, schema: &str, views: bool) -> Result<Vec<Node>> {
    let d = ident(database);
    let sql = if views {
        format!(
            "SELECT v.name, NULL FROM {d}.sys.views v JOIN {d}.sys.schemas s ON s.schema_id = v.schema_id \
             WHERE s.name = @P1 ORDER BY v.name"
        )
    } else {
        format!(
            "SELECT t.name, CAST(SUM(p.rows) AS bigint) FROM {d}.sys.tables t \
             JOIN {d}.sys.schemas s ON s.schema_id = t.schema_id \
             LEFT JOIN {d}.sys.partitions p ON p.object_id = t.object_id AND p.index_id IN (0, 1) \
             WHERE s.name = @P1 GROUP BY t.name ORDER BY t.name"
        )
    };
    Ok(db
        .rows(&sql, &[schema])
        .await?
        .iter()
        .map(|r| table_node(database, schema, &text(r, 0), r.get(1).cloned().flatten(), views))
        .collect())
}

/// A table or view node, with its row count when known.
fn table_node(database: &str, schema: &str, name: &str, rows: Option<String>, view: bool) -> Node {
    let q = qualified(&[database, schema, name]);
    let object = literal(&qualified(&[schema, name]));
    let columns = format!(
        "SELECT COLUMN_NAME, DATA_TYPE, CHARACTER_MAXIMUM_LENGTH, NUMERIC_PRECISION, NUMERIC_SCALE, IS_NULLABLE, \
         COLUMN_DEFAULT FROM {}.INFORMATION_SCHEMA.COLUMNS WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} \
         ORDER BY ORDINAL_POSITION",
        ident(database),
        literal(schema),
        literal(name)
    );
    let node = Node::branch(name, if view { NodeKind::View } else { NodeKind::Table })
        .query(format!("SELECT TOP 100 * FROM {q}"))
        .action("Count rows", format!("SELECT COUNT_BIG(*) FROM {q}"))
        .action("Columns", columns);
    let node = if view {
        node.action("DDL", format!("EXEC {}.sys.sp_helptext {object}", ident(database)))
    } else {
        node.action("Indexes", format!("EXEC {}.sys.sp_helpindex {object}", ident(database)))
            .action("Describe", format!("EXEC {}.sys.sp_help {object}", ident(database)))
    };
    match rows {
        Some(n) => node.detail(format!("{n} rows")),
        None => node,
    }
}

/// The procedures or functions of `schema`.
async fn routines(db: &MsSql, database: &str, schema: &str, kind: &str) -> Result<Vec<Node>> {
    let d = ident(database);
    let (filter, node_kind) = if kind == PROCEDURES {
        ("o.type IN ('P', 'PC')".to_owned(), NodeKind::Procedure)
    } else {
        (format!("o.type IN ({FUNCTION_TYPES})"), NodeKind::Function)
    };
    let sql = format!(
        "SELECT o.name, o.type_desc FROM {d}.sys.objects o JOIN {d}.sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = @P1 AND {filter} ORDER BY o.name"
    );
    Ok(db
        .rows(&sql, &[schema])
        .await?
        .iter()
        .map(|r| {
            let name = text(r, 0);
            let ddl = format!("EXEC {d}.sys.sp_helptext {}", literal(&qualified(&[schema, &name])));
            Node::leaf(&name, node_kind)
                .detail(text(r, 1).to_lowercase().replace('_', " "))
                .query(&ddl)
                .action("DDL", ddl)
        })
        .collect())
}

/// The columns of a table or view (`nvarchar(50) · not null · identity`).
async fn columns(db: &MsSql, database: &str, schema: &str, table: &str) -> Result<Vec<Node>> {
    let d = ident(database);
    let sql = format!(
        "SELECT c.name, TYPE_NAME(c.user_type_id), c.max_length, c.precision, c.scale, c.is_nullable, c.is_identity, \
         CASE WHEN EXISTS (SELECT 1 FROM {d}.sys.index_columns ic \
           JOIN {d}.sys.indexes i ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
           WHERE i.is_primary_key = 1 AND ic.object_id = c.object_id AND ic.column_id = c.column_id) THEN 1 ELSE 0 END \
         FROM {d}.sys.columns c WHERE c.object_id = OBJECT_ID(@P1) ORDER BY c.column_id"
    );
    let object = qualified(&[database, schema, table]);
    Ok(db
        .rows(&sql, &[&object])
        .await?
        .iter()
        .map(|r| {
            let mut detail = vec![column_type(&text(r, 1), &text(r, 2), &text(r, 3), &text(r, 4))];
            if text(r, 7) == "1" {
                detail.push("PK".into());
            }
            if text(r, 5) == "false" {
                detail.push("not null".into());
            }
            if text(r, 6) == "true" {
                detail.push("identity".into());
            }
            Node::leaf(text(r, 0), NodeKind::Column).detail(detail.join(" · "))
        })
        .collect())
}

/// A column's full type from the catalog's parts: `nvarchar(50)`,
/// `varchar(max)`, `decimal(10, 2)`, `datetime2(3)`.
pub fn column_type(name: &str, max_length: &str, precision: &str, scale: &str) -> String {
    let len: i64 = max_length.parse().unwrap_or(0);
    match name {
        "varchar" | "char" | "varbinary" | "binary" => {
            if len < 0 {
                format!("{name}(max)")
            } else {
                format!("{name}({len})")
            }
        },
        "nvarchar" | "nchar" => {
            if len < 0 {
                format!("{name}(max)")
            } else {
                format!("{name}({})", len / 2)
            }
        },
        "decimal" | "numeric" => format!("{name}({precision}, {scale})"),
        "datetime2" | "time" | "datetimeoffset" => format!("{name}({scale})"),
        _ => name.to_owned(),
    }
}

/// The indexes of a table (`clustered unique (id)`).
async fn indexes(db: &MsSql, database: &str, schema: &str, table: &str) -> Result<Vec<Node>> {
    let d = ident(database);
    let sql = format!(
        "SELECT i.name, i.type_desc, i.is_unique, i.is_primary_key, \
         STUFF((SELECT ', ' + c.name FROM {d}.sys.index_columns ic \
           JOIN {d}.sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
           WHERE ic.object_id = i.object_id AND ic.index_id = i.index_id AND ic.is_included_column = 0 \
           ORDER BY ic.key_ordinal FOR XML PATH('')), 1, 2, '') \
         FROM {d}.sys.indexes i WHERE i.object_id = OBJECT_ID(@P1) AND i.name IS NOT NULL \
         ORDER BY i.is_primary_key DESC, i.name"
    );
    let object = qualified(&[database, schema, table]);
    Ok(db
        .rows(&sql, &[&object])
        .await?
        .iter()
        .map(|r| {
            let mut detail = text(r, 1).to_lowercase().replace('_', " ");
            if text(r, 3) == "true" {
                detail.push_str(" primary key");
            } else if text(r, 2) == "true" {
                detail.push_str(" unique");
            }
            Node::leaf(text(r, 0), NodeKind::Index).detail(format!("{detail} ({})", text(r, 4)))
        })
        .collect())
}

/// Cell `i` of `row`, `""` for NULL.
fn text(row: &[Option<String>], i: usize) -> String {
    row.get(i).cloned().flatten().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_types() {
        assert_eq!(column_type("nvarchar", "100", "0", "0"), "nvarchar(50)");
        assert_eq!(column_type("varchar", "-1", "0", "0"), "varchar(max)");
        assert_eq!(column_type("decimal", "9", "10", "2"), "decimal(10, 2)");
        assert_eq!(column_type("int", "4", "10", "0"), "int");
    }

    #[test]
    fn table_nodes() {
        let node = table_node("app", "dbo", "order items", Some("12".into()), false);
        assert_eq!(node.query.as_deref(), Some("SELECT TOP 100 * FROM [app].[dbo].[order items]"));
        assert_eq!(node.detail.as_deref(), Some("12 rows"));
        let labels: Vec<&str> = node.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, ["Count rows", "Columns", "Indexes", "Describe"]);
        assert_eq!(node.actions[2].query, "EXEC [app].sys.sp_helpindex N'[dbo].[order items]'");
        let view = table_node("app", "dbo", "v", None, true);
        assert_eq!(view.actions.last().unwrap().query, "EXEC [app].sys.sp_helptext N'[dbo].[v]'");
    }
}
