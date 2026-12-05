//! The sidebar tree and completions, read from DuckDB's `duckdb_*()`
//! catalog functions.
//!
//! Paths: the current database's schemas at the root, then other attached
//! databases (ids starting with `@`, holding their own schemas); under a
//! schema, folders whose ids start with `#`:
//!
//! ```text
//! main / #tables / users / #columns
//! @lake / main / #views / recent
//! ```

use crate::core::{Completion, CompletionKind, Node, NodeKind, Result};
use duckdb::{Connection, params};

use crate::drivers::duckdb::{
    exec::error,
    sql::{literal, qualified},
};

/// The most completion items offered.
const MAX_COMPLETIONS: usize = 5000;

/// The children of `path` (see the module docs).
pub fn children(conn: &Connection, path: &[String]) -> Result<Vec<Node>> {
    let current = current_database(conn)?;
    let (db, rest) = match path.first().and_then(|p| p.strip_prefix('@')) {
        Some(db) => (db.to_owned(), &path[1..]),
        None => (current.clone(), path),
    };
    let ctx = Ctx { conn, current: &current, db: &db };
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    match rest.as_slice() {
        [] if path.is_empty() => {
            let mut nodes = ctx.schemas()?;
            nodes.extend(ctx.databases()?);
            Ok(nodes)
        },
        [] => ctx.schemas(),
        [schema] => ctx.schema_folders(schema),
        [schema, folder @ ("#tables" | "#views")] => ctx.relations(schema, folder),
        [schema, folder @ ("#tables" | "#views"), table] => ctx.table_folders(schema, table, *folder == "#views"),
        [schema, _, table, "#columns"] => ctx.columns(schema, table),
        [schema, _, table, "#indexes"] => ctx.indexes(schema, table),
        [schema, _, table, "#constraints"] => ctx.constraints(schema, table),
        _ => Ok(Vec::new()),
    }
}

fn current_database(conn: &Connection) -> Result<String> {
    conn.query_row("SELECT current_database()", [], |r| r.get(0)).map_err(error)
}

/// Where a tree query looks: database `db`, seen from `current`.
struct Ctx<'a> {
    conn: &'a Connection,
    current: &'a str,
    db: &'a str,
}

impl Ctx<'_> {
    /// Rows of `sql` (whose first two parameters are always the database and
    /// schema, when it takes them), each read by `f`.
    fn rows<T>(
        &self,
        sql: &str,
        params: impl duckdb::Params,
        f: impl FnMut(&duckdb::Row<'_>) -> duckdb::Result<T>,
    ) -> Result<Vec<T>> {
        let mut stmt = self.conn.prepare(sql).map_err(error)?;
        let rows = stmt.query_map(params, f).map_err(error)?;
        rows.collect::<duckdb::Result<_>>().map_err(error)
    }

    /// The database's schemas (DuckDB's internal ones aside).
    fn schemas(&self) -> Result<Vec<Node>> {
        self.rows(
            "SELECT schema_name FROM duckdb_schemas() WHERE database_name = ? AND (NOT internal OR schema_name = 'main') \
             ORDER BY schema_name <> 'main', schema_name",
            params![self.db],
            |r| Ok(Node::branch(r.get::<_, String>(0)?, NodeKind::Schema)),
        )
    }

    /// Other attached databases (files, `:memory:`), not DuckDB's internal
    /// `system` and `temp`.
    fn databases(&self) -> Result<Vec<Node>> {
        self.rows(
            "SELECT database_name, coalesce(path, 'in memory'), readonly FROM duckdb_databases() \
             WHERE NOT internal AND database_name <> ? ORDER BY 1",
            params![self.current],
            |r| {
                let (name, path, ro): (String, String, bool) = (r.get(0)?, r.get(1)?, r.get(2)?);
                let detail = if ro { format!("{path} (read only)") } else { path };
                Ok(Node::branch(format!("@{name}"), NodeKind::Database).label(name).detail(detail))
            },
        )
    }

    /// Tables (always) and Views (when there are any).
    fn schema_folders(&self, schema: &str) -> Result<Vec<Node>> {
        let counts: Vec<(i64, i64)> = self.rows(
            "SELECT (SELECT count(*) FROM duckdb_tables() WHERE database_name = $1 AND schema_name = $2), \
                    (SELECT count(*) FROM duckdb_views() WHERE database_name = $1 AND schema_name = $2 AND NOT internal)",
            params![self.db, schema],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (tables, views) = counts.first().copied().unwrap_or_default();
        let mut nodes = vec![Node::branch("#tables", NodeKind::Folder).label("Tables").detail(tables.to_string())];
        if views > 0 {
            nodes.push(Node::branch("#views", NodeKind::Folder).label("Views").detail(views.to_string()));
        }
        Ok(nodes)
    }

    /// The tables (with their estimated row counts) or views of a schema.
    fn relations(&self, schema: &str, folder: &str) -> Result<Vec<Node>> {
        let sql = if folder == "#tables" {
            "SELECT table_name, estimated_size FROM duckdb_tables() WHERE database_name = ? AND schema_name = ? ORDER BY 1"
        } else {
            "SELECT view_name, NULL::BIGINT FROM duckdb_views() WHERE database_name = ? AND schema_name = ? AND NOT internal ORDER BY 1"
        };
        let rows: Vec<(String, Option<i64>)> =
            self.rows(sql, params![self.db, schema], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows
            .into_iter()
            .map(|(name, estimate)| {
                let node = self.relation_node(schema, &name, folder == "#views");
                match estimate {
                    Some(n) if n > 0 => node.detail(format!("~{n} rows")),
                    _ => node,
                }
            })
            .collect())
    }

    /// A table or view, with its queries.
    fn relation_node(&self, schema: &str, name: &str, view: bool) -> Node {
        let q = qualified(self.current, self.db, schema, name);
        let filter = format!(
            "database_name = {} AND schema_name = {} AND {} = {}",
            literal(self.db),
            literal(schema),
            if view { "view_name" } else { "table_name" },
            literal(name)
        );
        let mut node = Node::branch(name, if view { NodeKind::View } else { NodeKind::Table })
            .query(format!("SELECT * FROM {q} LIMIT 100"))
            .action("Count rows", format!("SELECT count(*) FROM {q}"))
            .action("Columns", format!("DESCRIBE {q}"))
            .action("Summarize", format!("SUMMARIZE {q}"));
        if !view {
            node = node
                .action("Indexes", format!("SELECT index_name, is_unique, sql FROM duckdb_indexes() WHERE {filter}"))
                .action(
                    "Constraints",
                    format!("SELECT constraint_type, constraint_text FROM duckdb_constraints() WHERE {filter}"),
                );
        }
        let catalog = if view { "duckdb_views()" } else { "duckdb_tables()" };
        node.action("DDL", format!("SELECT sql AS ddl FROM {catalog} WHERE {filter}"))
    }

    /// Under a table: Columns, then Indexes and Constraints when it has any.
    fn table_folders(&self, schema: &str, table: &str, view: bool) -> Result<Vec<Node>> {
        let counts: Vec<(i64, i64, i64)> = self.rows(
            "SELECT (SELECT count(*) FROM duckdb_columns() WHERE database_name = $1 AND schema_name = $2 AND table_name = $3), \
                    (SELECT count(*) FROM duckdb_indexes() WHERE database_name = $1 AND schema_name = $2 AND table_name = $3), \
                    (SELECT count(*) FROM duckdb_constraints() WHERE database_name = $1 AND schema_name = $2 AND table_name = $3 \
                       AND constraint_type <> 'NOT NULL')",
            params![self.db, schema, table],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let (columns, indexes, constraints) = counts.first().copied().unwrap_or_default();
        let mut nodes = vec![Node::branch("#columns", NodeKind::Folder).label("Columns").detail(columns.to_string())];
        if !view && indexes > 0 {
            nodes.push(Node::branch("#indexes", NodeKind::Folder).label("Indexes").detail(indexes.to_string()));
        }
        if !view && constraints > 0 {
            nodes.push(
                Node::branch("#constraints", NodeKind::Folder).label("Constraints").detail(constraints.to_string()),
            );
        }
        Ok(nodes)
    }

    /// A table's columns: `INTEGER PK`, `VARCHAR not null default 'x'`.
    fn columns(&self, schema: &str, table: &str) -> Result<Vec<Node>> {
        let pk: Vec<String> = self
            .rows(
                "SELECT unnest(constraint_column_names) FROM duckdb_constraints() \
                 WHERE database_name = ? AND schema_name = ? AND table_name = ? AND constraint_type = 'PRIMARY KEY'",
                params![self.db, schema, table],
                |r| r.get(0),
            )
            .unwrap_or_default();
        self.rows(
            "SELECT column_name, data_type, is_nullable, column_default FROM duckdb_columns() \
             WHERE database_name = ? AND schema_name = ? AND table_name = ? ORDER BY column_index",
            params![self.db, schema, table],
            |r| {
                let (name, ty, nullable, default): (String, String, bool, Option<String>) =
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                let mut detail = ty;
                if pk.contains(&name) {
                    detail.push_str(" PK");
                } else if !nullable {
                    detail.push_str(" not null");
                }
                if let Some(d) = default {
                    detail.push_str(&format!(" default {d}"));
                }
                Ok(Node::leaf(name, NodeKind::Column).detail(detail))
            },
        )
    }

    /// A table's indexes; `<CR>` shows the `CREATE INDEX`.
    fn indexes(&self, schema: &str, table: &str) -> Result<Vec<Node>> {
        self.rows(
            "SELECT index_name, is_unique, expressions FROM duckdb_indexes() \
             WHERE database_name = ? AND schema_name = ? AND table_name = ? ORDER BY 1",
            params![self.db, schema, table],
            |r| {
                let (name, unique, exprs): (String, bool, Option<String>) = (r.get(0)?, r.get(1)?, r.get(2)?);
                let mut detail = exprs.unwrap_or_default();
                if unique {
                    detail = format!("unique {detail}");
                }
                let query = format!(
                    "SELECT sql AS ddl FROM duckdb_indexes() WHERE database_name = {} AND schema_name = {} AND index_name = {}",
                    literal(self.db),
                    literal(schema),
                    literal(&name)
                );
                Ok(Node::leaf(name, NodeKind::Index).detail(detail).query(query))
            },
        )
    }

    /// A table's constraints (NOT NULL ones are on the columns already).
    fn constraints(&self, schema: &str, table: &str) -> Result<Vec<Node>> {
        self.rows(
            "SELECT constraint_name, constraint_type, constraint_text FROM duckdb_constraints() \
             WHERE database_name = ? AND schema_name = ? AND table_name = ? AND constraint_type <> 'NOT NULL' ORDER BY 2, 1",
            params![self.db, schema, table],
            |r| {
                let (name, kind, text): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
                Ok(Node::leaf(name, NodeKind::Constraint).detail(if text.is_empty() { kind } else { text }))
            },
        )
    }
}

/// Schemas, tables, views and columns of every attached database, then
/// functions and macros.
pub fn completions(conn: &Connection) -> Result<Vec<Completion>> {
    let current = current_database(conn)?;
    let ctx = Ctx { conn, current: &current, db: &current };
    let mut out: Vec<Completion> =
        ctx.rows("SELECT DISTINCT schema_name FROM duckdb_schemas() WHERE NOT internal ORDER BY 1", [], |r| {
            Ok(Completion::new(r.get::<_, String>(0)?, CompletionKind::Schema))
        })?;
    let relations: Vec<(String, String, String, bool)> = ctx.rows(
        "SELECT database_name, schema_name, table_name, false FROM duckdb_tables() \
         UNION ALL SELECT database_name, schema_name, view_name, true FROM duckdb_views() WHERE NOT internal \
         ORDER BY 1, 2, 3",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    for (db, schema, name, view) in relations {
        let label = qualified(&current, &db, &schema, &name);
        let kind = if view { CompletionKind::View } else { CompletionKind::Table };
        out.push(Completion::new(label, kind).detail(format!("{db}.{schema}.{name}")));
    }
    let columns: Vec<Completion> = ctx.rows(
        "SELECT column_name, table_name, data_type FROM duckdb_columns() WHERE NOT internal ORDER BY table_name, column_index LIMIT ?",
        params![MAX_COMPLETIONS as i64],
        |r| {
            let (col, table, ty): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            Ok(Completion::new(col.clone(), CompletionKind::Column).detail(format!("{table}.{col} {ty}")))
        },
    )?;
    out.extend(columns);
    if let Ok(functions) = ctx.rows(
        // Named functions only: operators (`+`, `~~`) and `__internal` ones aside.
        "SELECT DISTINCT function_name FROM duckdb_functions() \
         WHERE regexp_full_match(function_name, '[a-z][a-z0-9_]*') ORDER BY 1",
        [],
        |r| Ok(Completion::new(r.get::<_, String>(0)?, CompletionKind::Function)),
    ) {
        out.extend(functions);
    }
    out.truncate(MAX_COMPLETIONS);
    Ok(out)
}
