//! The sidebar tree and completions, read from `sqlite_master` and the
//! table-valued pragmas.
//!
//! Paths: `[]` lists the main database's folders and the attached databases;
//! an attached database's own folders are under its name. Folder ids start
//! with `#` so they can't be mistaken for a database or table name:
//!
//! ```text
//! #tables / users / #columns
//! aux / #views / recent / #columns
//! ```

use crate::core::{Completion, CompletionKind, Node, NodeKind, Result};
use rusqlite::{Connection, params};

use crate::drivers::sqlite::{
    exec::error,
    sql::{ident, literal, qualified},
};

/// The most completion items offered.
const MAX_COMPLETIONS: usize = 5000;

/// The children of `path` (see the module docs).
pub fn children(conn: &Connection, path: &[String]) -> Result<Vec<Node>> {
    let (db, rest) = match path.first() {
        Some(first) if !first.starts_with('#') => (first.as_str(), &path[1..]),
        _ => ("main", path),
    };
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    match rest.as_slice() {
        [] if path.is_empty() => {
            let mut nodes = folders(conn, "main")?;
            nodes.extend(databases(conn)?);
            Ok(nodes)
        },
        [] => folders(conn, db),
        ["#tables"] => tables(conn, db, "table"),
        ["#views"] => tables(conn, db, "view"),
        ["#indexes"] => indexes(conn, db, None),
        ["#triggers"] => triggers(conn, db, None),
        [kind @ ("#tables" | "#views"), table] => table_folders(conn, db, table, *kind == "#views"),
        ["#tables" | "#views", table, "#columns"] => columns(conn, db, table),
        ["#tables", table, "#indexes"] => indexes(conn, db, Some(table)),
        ["#tables", table, "#fks"] => foreign_keys(conn, db, table),
        ["#tables" | "#views", table, "#triggers"] => triggers(conn, db, Some(table)),
        _ => Ok(Vec::new()),
    }
}

/// The schema table of database `db`.
fn master(db: &str) -> String {
    if db == "temp" { "sqlite_temp_master".to_owned() } else { format!("{}.sqlite_master", ident(db)) }
}

/// How many objects of each kind `db` has (internal `sqlite_*` ones aside).
fn counts(conn: &Connection, db: &str) -> Result<Vec<(String, i64)>> {
    let sql =
        format!("SELECT type, count(*) FROM {} WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' GROUP BY type", master(db));
    let mut stmt = conn.prepare(&sql).map_err(error)?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(error)
}

/// Tables (always), then views, indexes and triggers when there are any.
fn folders(conn: &Connection, db: &str) -> Result<Vec<Node>> {
    let counts = counts(conn, db)?;
    let count = |kind: &str| counts.iter().find(|(k, _)| k == kind).map_or(0, |(_, n)| *n);
    let mut nodes = Vec::new();
    for (id, label, kind) in [
        ("#tables", "Tables", "table"),
        ("#views", "Views", "view"),
        ("#indexes", "Indexes", "index"),
        ("#triggers", "Triggers", "trigger"),
    ] {
        let n = count(kind);
        if n > 0 || kind == "table" {
            nodes.push(Node::branch(id, NodeKind::Folder).label(label).detail(n.to_string()));
        }
    }
    Ok(nodes)
}

/// Attached databases (and `temp`, when something was created in it).
fn databases(conn: &Connection) -> Result<Vec<Node>> {
    let mut stmt = conn.prepare("SELECT name, file FROM pragma_database_list WHERE name <> 'main'").map_err(error)?;
    let dbs: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default())))
        .map_err(error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(error)?;
    let mut nodes = Vec::new();
    for (name, file) in dbs {
        if name == "temp" && counts(conn, "temp")?.is_empty() {
            continue;
        }
        let detail = if file.is_empty() { "in memory".to_owned() } else { file };
        nodes.push(Node::branch(name, NodeKind::Database).detail(detail));
    }
    Ok(nodes)
}

/// The tables or views (`kind`) of `db`.
fn tables(conn: &Connection, db: &str, kind: &str) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT name, sql FROM {} WHERE type = ?1 AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
        master(db)
    );
    let mut stmt = conn.prepare(&sql).map_err(error)?;
    let rows: Vec<(String, Option<String>)> = stmt
        .query_map([kind], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(error)?;
    Ok(rows
        .into_iter()
        .map(|(name, ddl)| {
            let virtual_ =
                ddl.as_deref().is_some_and(|s| s.trim_start().to_ascii_uppercase().starts_with("CREATE VIRTUAL"));
            let node_kind = if kind == "view" { NodeKind::View } else { NodeKind::Table };
            let node = relation_node(db, &name, node_kind);
            if virtual_ { node.detail("virtual") } else { node }
        })
        .collect())
}

/// A table or view node, with its queries.
fn relation_node(db: &str, name: &str, kind: NodeKind) -> Node {
    let q = qualified(db, name);
    let (t, d) = (literal(name), literal(db));
    let mut node = Node::branch(name, kind)
        .query(format!("SELECT * FROM {q} LIMIT 100"))
        .action("Count rows", format!("SELECT count(*) FROM {q}"))
        .action("Columns", format!("SELECT * FROM pragma_table_xinfo({t}, {d})"));
    if kind == NodeKind::Table {
        node = node
            .action("Indexes", format!("SELECT * FROM pragma_index_list({t}, {d})"))
            .action("Foreign keys", format!("SELECT * FROM pragma_foreign_key_list({t}, {d})"));
    }
    node.action(
        "DDL",
        format!(
            "SELECT group_concat(sql || ';', char(10) || char(10) ORDER BY type <> 'table', type <> 'index', name) AS ddl \
             FROM {} WHERE tbl_name = {t} AND sql IS NOT NULL",
            master(db)
        ),
    )
}

/// Under a table: columns, then indexes, foreign keys and triggers when it
/// has any.
fn table_folders(conn: &Connection, db: &str, table: &str, view: bool) -> Result<Vec<Node>> {
    let count = |sql: &str| -> Result<i64> { conn.query_row(sql, params![table, db], |r| r.get(0)).map_err(error) };
    let mut nodes = vec![
        Node::branch("#columns", NodeKind::Folder)
            .label("Columns")
            .detail(count("SELECT count(*) FROM pragma_table_xinfo(?1, ?2) WHERE hidden <> 1")?.to_string()),
    ];
    let mut more = Vec::new();
    if !view {
        more.push(("#indexes", "Indexes", count("SELECT count(*) FROM pragma_index_list(?1, ?2)")?));
        more.push(("#fks", "Foreign keys", count("SELECT count(DISTINCT id) FROM pragma_foreign_key_list(?1, ?2)")?));
    }
    let triggers = conn
        .query_row(
            &format!("SELECT count(*) FROM {} WHERE type = 'trigger' AND tbl_name = ?1", master(db)),
            [table],
            |r| r.get(0),
        )
        .map_err(error)?;
    more.push(("#triggers", "Triggers", triggers));
    nodes.extend(
        more.into_iter()
            .filter(|(_, _, n)| *n > 0)
            .map(|(id, label, n)| Node::branch(id, NodeKind::Folder).label(label).detail(n.to_string())),
    );
    Ok(nodes)
}

/// A table's columns: `INTEGER not null PK` beside each.
fn columns(conn: &Connection, db: &str, table: &str) -> Result<Vec<Node>> {
    let mut stmt = conn
        .prepare("SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?1, ?2) WHERE hidden <> 1 ORDER BY cid")
        .map_err(error)?;
    let rows = stmt
        .query_map(params![table, db], |r| {
            let (name, ty, notnull, default, pk, hidden): (String, String, bool, Option<String>, i64, i64) =
                (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?);
            let mut detail = if ty.is_empty() { "any".to_owned() } else { ty };
            if pk > 0 {
                detail.push_str(" PK");
            } else if notnull {
                detail.push_str(" not null");
            }
            if hidden >= 2 {
                detail.push_str(" generated");
            } else if let Some(d) = default {
                detail.push_str(&format!(" default {d}"));
            }
            Ok(Node::leaf(name, NodeKind::Column).detail(detail))
        })
        .map_err(error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(error)
}

/// The indexes of `db`, or of one table: `unique (a, b)` beside each.
fn indexes(conn: &Connection, db: &str, table: Option<&str>) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT name, tbl_name FROM {} WHERE type = 'index' AND (?1 IS NULL OR tbl_name = ?1) ORDER BY name",
        master(db)
    );
    let mut stmt = conn.prepare(&sql).map_err(error)?;
    let rows: Vec<(String, String)> = stmt
        .query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(error)?;
    let mut nodes = Vec::new();
    for (name, tbl) in rows {
        let cols: Vec<String> = conn
            .prepare("SELECT coalesce(name, '<expr>') FROM pragma_index_info(?1, ?2) ORDER BY seqno")
            .and_then(|mut s| s.query_map(params![name, db], |r| r.get(0))?.collect())
            .map_err(error)?;
        let unique: bool = conn
            .query_row(
                "SELECT \"unique\" FROM pragma_index_list(?1, ?2) WHERE name = ?3",
                params![tbl, db, name],
                |r| r.get(0),
            )
            .unwrap_or(false);
        let mut detail = format!("({})", cols.join(", "));
        if table.is_none() {
            detail = format!("{tbl} {detail}");
        }
        if unique {
            detail.push_str(" unique");
        }
        let (n, d) = (literal(&name), literal(db));
        nodes.push(
            Node::leaf(name, NodeKind::Index)
                .detail(detail)
                .query(format!("SELECT * FROM pragma_index_xinfo({n}, {d})"))
                .action("DDL", format!("SELECT sql AS ddl FROM {} WHERE type = 'index' AND name = {n}", master(db))),
        );
    }
    Ok(nodes)
}

/// A table's foreign keys: `(a) → other (id)` for each.
fn foreign_keys(conn: &Connection, db: &str, table: &str) -> Result<Vec<Node>> {
    let mut stmt = conn
        .prepare("SELECT id, \"table\", \"from\", \"to\" FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq")
        .map_err(error)?;
    let rows: Vec<(i64, String, String, Option<String>)> = stmt
        .query_map(params![table, db], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(error)?;
    let mut nodes: Vec<(i64, String, Vec<String>, Vec<String>)> = Vec::new();
    for (id, other, from, to) in rows {
        match nodes.last_mut() {
            Some(last) if last.0 == id => {
                last.2.push(from);
                last.3.extend(to);
            },
            _ => nodes.push((id, other, vec![from], to.into_iter().collect())),
        }
    }
    Ok(nodes
        .into_iter()
        .map(|(id, other, from, to)| {
            let target = if to.is_empty() { other.clone() } else { format!("{other} ({})", to.join(", ")) };
            Node::leaf(format!("fk{id}"), NodeKind::Constraint)
                .label(format!("({})", from.join(", ")))
                .detail(format!("→ {target}"))
        })
        .collect())
}

/// The triggers of `db`, or of one table.
fn triggers(conn: &Connection, db: &str, table: Option<&str>) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT name, tbl_name FROM {} WHERE type = 'trigger' AND (?1 IS NULL OR tbl_name = ?1) ORDER BY name",
        master(db)
    );
    let mut stmt = conn.prepare(&sql).map_err(error)?;
    let rows: Vec<(String, String)> = stmt
        .query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(error)?;
    Ok(rows
        .into_iter()
        .map(|(name, tbl)| {
            let query =
                format!("SELECT sql AS ddl FROM {} WHERE type = 'trigger' AND name = {}", master(db), literal(&name));
            let node = Node::leaf(name, NodeKind::Trigger).query(query);
            if table.is_none() { node.detail(format!("on {tbl}")) } else { node }
        })
        .collect())
}

/// Tables, views and their columns in every database, then SQL functions.
pub fn completions(conn: &Connection) -> Result<Vec<Completion>> {
    let mut dbs: Vec<String> = conn
        .prepare("SELECT name FROM pragma_database_list")
        .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        .map_err(error)?;
    dbs.retain(|d| d != "temp" || counts(conn, "temp").is_ok_and(|c| !c.is_empty()));
    let mut out = Vec::new();
    for db in &dbs {
        if db != "main" {
            out.push(Completion::new(db.clone(), CompletionKind::Database));
        }
        let sql = format!(
            "SELECT name, type FROM {} WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
            master(db)
        );
        let rels: Vec<(String, String)> = conn
            .prepare(&sql)
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .map_err(error)?;
        for (name, kind) in rels {
            if out.len() >= MAX_COMPLETIONS {
                return Ok(out);
            }
            let ck = if kind == "view" { CompletionKind::View } else { CompletionKind::Table };
            out.push(Completion::new(name.clone(), ck).detail(if db == "main" {
                kind
            } else {
                format!("{db} {kind}")
            }));
            let cols: Vec<(String, String)> = conn
                .prepare("SELECT name, type FROM pragma_table_info(?1, ?2)")
                .and_then(|mut s| s.query_map(params![name, db], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
                .map_err(error)?;
            for (col, ty) in cols {
                out.push(Completion::new(col.clone(), CompletionKind::Column).detail(format!("{name}.{col} {ty}")));
            }
        }
    }
    // Built-in and registered functions (needs SQLite's introspection
    // pragmas; skipped when they are compiled out).
    if let Ok(names) = conn
        .prepare("SELECT DISTINCT name FROM pragma_function_list ORDER BY name")
        .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>())
    {
        let room = MAX_COMPLETIONS.saturating_sub(out.len());
        out.extend(names.into_iter().take(room).map(|n| Completion::new(n, CompletionKind::Function)));
    }
    out.truncate(MAX_COMPLETIONS);
    Ok(out)
}
