//! The sidebar tree and completions, read from the system catalogs.
//!
//! Paths: schemas at the root (`pg_catalog` and `information_schema` under a
//! "System" folder, other databases under "Databases"), then a folder per
//! kind of object, then the object, then its parts. Folder ids start with
//! `@` so they can't be mistaken for a name:
//!
//! ```text
//! public / @tables / users / @columns
//! @system / pg_catalog / @views / pg_stat_activity / @columns
//! ```

use crate::core::{Completion, CompletionKind, Node, NodeKind, Result};
use tokio_postgres::{Row, types::ToSql};

use crate::drivers::postgres::{
    driver::Postgres,
    sql::{ident, literal, qualified},
};

/// The most completion items offered.
const MAX_COMPLETIONS: i64 = 5000;

const SYSTEM_SCHEMAS: [&str; 2] = ["pg_catalog", "information_schema"];

/// The relation `$1.$2`'s oid, inside catalog queries.
const REL: &str = "(SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                   WHERE n.nspname = $1 AND c.relname = $2)";

/// The children of `path` (see the module docs).
pub async fn children(pg: &Postgres, path: &[String]) -> Result<Vec<Node>> {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    // A system schema's subtree looks like any other once the folder is off.
    let path = match path.as_slice() {
        ["@system", rest @ ..] if !rest.is_empty() => rest.to_vec(),
        _ => path,
    };
    match path.as_slice() {
        [] => roots(pg).await,
        ["@system"] => Ok(SYSTEM_SCHEMAS.iter().map(|s| Node::branch(*s, NodeKind::Schema)).collect()),
        ["@databases"] => databases(pg).await,
        [schema] => schema_folders(pg, schema).await,
        [schema, folder @ ("@tables" | "@views" | "@matviews")] => relations(pg, schema, folder).await,
        [schema, "@functions"] => functions(pg, schema).await,
        [schema, "@sequences"] => sequences(pg, schema).await,
        [schema, folder @ ("@tables" | "@views" | "@matviews"), table] => {
            table_folders(pg, schema, table, folder).await
        },
        [schema, _, table, "@columns"] => columns(pg, schema, table).await,
        [schema, _, table, "@indexes"] => indexes(pg, schema, table).await,
        [schema, _, table, "@constraints"] => constraints(pg, schema, table).await,
        [schema, _, table, "@triggers"] => triggers(pg, schema, table).await,
        _ => Ok(Vec::new()),
    }
}

async fn query(pg: &Postgres, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<Vec<Row>> {
    pg.client.query(sql, params).await.map_err(|e| pg.error(&e, sql))
}

/// Column `i` as text (empty for NULL or another type).
fn text(row: &Row, i: usize) -> String {
    row.try_get::<_, Option<String>>(i).ok().flatten().unwrap_or_default()
}

fn int(row: &Row, i: usize) -> i64 {
    row.try_get::<_, Option<i64>>(i).ok().flatten().unwrap_or_default()
}

fn flag(row: &Row, i: usize) -> bool {
    row.try_get::<_, Option<bool>>(i).ok().flatten().unwrap_or_default()
}

/// User schemas, then the System and Databases folders and the server's
/// version.
async fn roots(pg: &Postgres) -> Result<Vec<Node>> {
    let rows = query(
        pg,
        "SELECT nspname::text, nspname = current_schema() FROM pg_namespace \
         WHERE nspname NOT LIKE 'pg\\_%' AND nspname <> 'information_schema' ORDER BY nspname",
        &[],
    )
    .await?;
    let mut nodes: Vec<Node> = rows
        .iter()
        .map(|r| {
            let node = Node::branch(text(r, 0), NodeKind::Schema);
            if flag(r, 1) { node.detail("default") } else { node }
        })
        .collect();
    nodes.push(Node::branch("@system", NodeKind::Folder).label("System"));
    nodes.push(Node::branch("@databases", NodeKind::Folder).label("Databases"));
    let version = query(pg, "SELECT current_setting('server_version')", &[]).await?;
    if let Some(r) = version.first() {
        nodes.push(Node::leaf("@version", NodeKind::Info).label(format!("PostgreSQL {}", text(r, 0))));
    }
    Ok(nodes)
}

/// The server's databases (a connection reaches one: the others are for
/// reference).
async fn databases(pg: &Postgres) -> Result<Vec<Node>> {
    let sized = "SELECT datname::text, datname = current_database(), \
                 CASE WHEN has_database_privilege(oid, 'CONNECT') THEN pg_size_pretty(pg_database_size(oid)) END \
                 FROM pg_database WHERE NOT datistemplate ORDER BY datname";
    let rows = match pg.client.query(sized, &[]).await {
        Ok(rows) => rows,
        // Servers without database sizes (CockroachDB): names only.
        Err(_) => {
            query(pg, "SELECT datname::text, datname = current_database(), NULL::text FROM pg_database ORDER BY 1", &[])
                .await?
        },
    };
    Ok(rows
        .iter()
        .map(|r| {
            let detail = match (flag(r, 1), text(r, 2)) {
                (true, size) if size.is_empty() => "current".to_owned(),
                (true, size) => format!("current, {size}"),
                (false, size) => size,
            };
            let node = Node::leaf(text(r, 0), NodeKind::Database);
            if detail.is_empty() { node } else { node.detail(detail) }
        })
        .collect())
}

/// A schema's folders: Tables (always), then views, materialized views,
/// functions and sequences when it has any.
async fn schema_folders(pg: &Postgres, schema: &str) -> Result<Vec<Node>> {
    let rows = query(
        pg,
        "SELECT \
           (SELECT count(*) FROM pg_class c WHERE c.relnamespace = n.oid AND c.relkind IN ('r', 'p', 'f')), \
           (SELECT count(*) FROM pg_class c WHERE c.relnamespace = n.oid AND c.relkind = 'v'), \
           (SELECT count(*) FROM pg_class c WHERE c.relnamespace = n.oid AND c.relkind = 'm'), \
           (SELECT count(*) FROM pg_proc p WHERE p.pronamespace = n.oid AND p.prokind IN ('f', 'p')), \
           (SELECT count(*) FROM pg_class c WHERE c.relnamespace = n.oid AND c.relkind = 'S') \
         FROM pg_namespace n WHERE n.nspname = $1",
        &[&schema],
    )
    .await?;
    let Some(r) = rows.first() else { return Ok(Vec::new()) };
    let folders = [
        ("@tables", "Tables"),
        ("@views", "Views"),
        ("@matviews", "Materialized views"),
        ("@functions", "Functions"),
        ("@sequences", "Sequences"),
    ];
    Ok(folders
        .iter()
        .enumerate()
        .filter(|(i, _)| *i == 0 || int(r, *i) > 0)
        .map(|(i, (id, label))| Node::branch(*id, NodeKind::Folder).label(*label).detail(int(r, i).to_string()))
        .collect())
}

/// The tables, views or materialized views (`folder`) of a schema.
async fn relations(pg: &Postgres, schema: &str, folder: &str) -> Result<Vec<Node>> {
    let kinds = match folder {
        "@tables" => "'r', 'p', 'f'",
        "@views" => "'v'",
        _ => "'m'",
    };
    let sql = format!(
        "SELECT c.relname::text, c.relkind::text, c.reltuples::int8 FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ({kinds}) ORDER BY 1"
    );
    let rows = query(pg, &sql, &[&schema]).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let (name, relkind, estimate) = (text(r, 0), text(r, 1), int(r, 2));
            let node = relation_node(schema, &name, folder);
            match relkind.as_str() {
                "p" => node.detail("partitioned"),
                "f" => node.detail("foreign"),
                _ if estimate > 0 => node.detail(format!("~{} rows", compact(estimate))),
                _ => node,
            }
        })
        .collect())
}

/// `1234567` as `1.2M`.
fn compact(n: i64) -> String {
    match n {
        n if n >= 1_000_000_000 => format!("{:.1}G", n as f64 / 1e9),
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 1_000 => format!("{:.1}k", n as f64 / 1e3),
        n => n.to_string(),
    }
}

/// A table, view or materialized view, with its queries.
fn relation_node(schema: &str, name: &str, folder: &str) -> Node {
    let q = qualified(schema, name);
    let reg = format!("{}::regclass", literal(&q));
    let kind = if folder == "@tables" { NodeKind::Table } else { NodeKind::View };
    let mut node = Node::branch(name, kind)
        .query(format!("SELECT * FROM {q} LIMIT 100"))
        .action("Count rows", format!("SELECT count(*) FROM {q}"))
        .action(
            "Columns",
            format!(
                "SELECT a.attname AS column, format_type(a.atttypid, a.atttypmod) AS type, a.attnotnull AS not_null, \
                 pg_get_expr(d.adbin, d.adrelid) AS default \
                 FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
                 WHERE a.attrelid = {reg} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum"
            ),
        );
    if folder != "@views" {
        node = node.action(
            "Indexes",
            format!(
                "SELECT i.relname AS index, pg_get_indexdef(x.indexrelid) AS definition \
                 FROM pg_index x JOIN pg_class i ON i.oid = x.indexrelid WHERE x.indrelid = {reg} ORDER BY 1"
            ),
        );
    }
    if folder == "@tables" {
        node = node
            .action(
                "Constraints",
                format!(
                    "SELECT conname AS constraint, contype AS type, pg_get_constraintdef(oid) AS definition \
                     FROM pg_constraint WHERE conrelid = {reg} ORDER BY contype, conname"
                ),
            )
            .action(
                "Size",
                format!(
                    "SELECT pg_size_pretty(pg_total_relation_size({reg})) AS total, \
                     pg_size_pretty(pg_relation_size({reg})) AS data, pg_size_pretty(pg_indexes_size({reg})) AS indexes"
                ),
            );
    }
    node.action("DDL", ddl(&q, folder))
}

/// A query reconstructing the `CREATE` statement of relation `q` (quoted,
/// qualified): a view's from `pg_get_viewdef`, a table's from its columns,
/// constraints, indexes, triggers and comment.
fn ddl(q: &str, folder: &str) -> String {
    let name = literal(q);
    match folder {
        "@views" => format!(
            "SELECT 'CREATE OR REPLACE VIEW ' || {name} || E' AS\\n' || pg_get_viewdef({name}::regclass, true) AS ddl"
        ),
        "@matviews" => {
            format!(
                "SELECT 'CREATE MATERIALIZED VIEW ' || {name} || E' AS\\n' || pg_get_viewdef({name}::regclass, true) AS ddl"
            )
        },
        _ => format!(
            r"SELECT 'CREATE TABLE ' || {name} || E' (\n' || coalesce((
    SELECT string_agg(line, E',\n' ORDER BY ord) FROM (
        SELECT a.attnum AS ord, '    ' || quote_ident(a.attname) || ' ' || format_type(a.atttypid, a.atttypmod)
            || CASE a.attidentity WHEN 'a' THEN ' GENERATED ALWAYS AS IDENTITY' WHEN 'd' THEN ' GENERATED BY DEFAULT AS IDENTITY' ELSE '' END
            || CASE WHEN a.attgenerated = 's' THEN ' GENERATED ALWAYS AS (' || pg_get_expr(d.adbin, d.adrelid) || ') STORED'
                    WHEN d.adbin IS NOT NULL THEN ' DEFAULT ' || pg_get_expr(d.adbin, d.adrelid) ELSE '' END
            || CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE '' END AS line
        FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
        WHERE a.attrelid = r.oid AND a.attnum > 0 AND NOT a.attisdropped
        UNION ALL
        SELECT 100000 + row_number() OVER (ORDER BY k.contype <> 'p', k.conname),
            '    CONSTRAINT ' || quote_ident(k.conname) || ' ' || pg_get_constraintdef(k.oid)
        FROM pg_constraint k WHERE k.conrelid = r.oid AND k.contype IN ('p', 'u', 'f', 'c', 'x')
    ) cols), '') || E'\n)'
    || coalesce(' PARTITION BY ' || pg_get_partkeydef(r.oid), '') || ';'
    || coalesce(E'\n\n' || (SELECT string_agg(pg_get_indexdef(i.indexrelid) || ';', E'\n' ORDER BY i.indexrelid)
        FROM pg_index i WHERE i.indrelid = r.oid
        AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conrelid = r.oid AND k.conindid = i.indexrelid)), '')
    || coalesce(E'\n\n' || (SELECT string_agg(pg_get_triggerdef(t.oid, true) || ';', E'\n' ORDER BY t.tgname)
        FROM pg_trigger t WHERE t.tgrelid = r.oid AND NOT t.tgisinternal), '')
    || coalesce(E'\n\nCOMMENT ON TABLE ' || {name} || ' IS ' || quote_literal(obj_description(r.oid, 'pg_class')) || ';', '')
    AS ddl
FROM (SELECT {name}::regclass::oid AS oid) r"
        ),
    }
}

/// A schema's functions and procedures: `name(args)` with the result type.
async fn functions(pg: &Postgres, schema: &str) -> Result<Vec<Node>> {
    let rows = query(
        pg,
        "SELECT p.oid::int8, p.proname::text, pg_get_function_identity_arguments(p.oid), p.prokind::text, \
           CASE WHEN p.prokind = 'p' THEN NULL ELSE pg_get_function_result(p.oid) END \
         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
         WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') ORDER BY 2, 3",
        &[&schema],
    )
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let (oid, name, args, kind, result) = (int(r, 0), text(r, 1), text(r, 2), text(r, 3), text(r, 4));
            let node_kind = if kind == "p" { NodeKind::Procedure } else { NodeKind::Function };
            Node::leaf(oid.to_string(), node_kind)
                .label(format!("{name}({args})"))
                .detail(if kind == "p" { "procedure".to_owned() } else { format!("→ {result}") })
                .query(format!("SELECT pg_get_functiondef({oid}) AS ddl"))
        })
        .collect())
}

/// A schema's sequences.
async fn sequences(pg: &Postgres, schema: &str) -> Result<Vec<Node>> {
    let rows = query(
        pg,
        "SELECT c.relname::text, format_type(s.seqtypid, NULL) FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace LEFT JOIN pg_sequence s ON s.seqrelid = c.oid \
         WHERE n.nspname = $1 AND c.relkind = 'S' ORDER BY 1",
        &[&schema],
    )
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let name = text(r, 0);
            let q = qualified(schema, &name);
            Node::leaf(name, NodeKind::Sequence).detail(text(r, 1)).query(format!("SELECT * FROM {q}"))
        })
        .collect())
}

/// Under a table: Columns, then Indexes, Constraints and Triggers when it
/// has any.
async fn table_folders(pg: &Postgres, schema: &str, table: &str, folder: &str) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT \
           (SELECT count(*) FROM pg_attribute WHERE attrelid = r.oid AND attnum > 0 AND NOT attisdropped), \
           (SELECT count(*) FROM pg_index WHERE indrelid = r.oid), \
           (SELECT count(*) FROM pg_constraint WHERE conrelid = r.oid AND contype <> 'n'), \
           (SELECT count(*) FROM pg_trigger WHERE tgrelid = r.oid AND NOT tgisinternal) \
         FROM (SELECT {REL} AS oid) r"
    );
    let rows = query(pg, &sql, &[&schema, &table]).await?;
    let Some(r) = rows.first() else { return Ok(Vec::new()) };
    let parts =
        [("@columns", "Columns"), ("@indexes", "Indexes"), ("@constraints", "Constraints"), ("@triggers", "Triggers")];
    Ok(parts
        .iter()
        .enumerate()
        .filter(|(i, _)| *i == 0 || (int(r, *i) > 0 && !(folder == "@views" && *i == 1)))
        .map(|(i, (id, label))| Node::branch(*id, NodeKind::Folder).label(*label).detail(int(r, i).to_string()))
        .collect())
}

/// A relation's columns: `int4 PK`, `text not null default ''`.
async fn columns(pg: &Postgres, schema: &str, table: &str) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
           EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conrelid = a.attrelid AND k.contype = 'p' AND a.attnum = ANY (k.conkey)), \
           pg_get_expr(d.adbin, d.adrelid) \
         FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE a.attrelid = {REL} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum"
    );
    let rows = query(pg, &sql, &[&schema, &table]).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let mut detail = text(r, 1);
            if flag(r, 3) {
                detail.push_str(" PK");
            } else if flag(r, 2) {
                detail.push_str(" not null");
            }
            let default = text(r, 4);
            if !default.is_empty() {
                detail.push_str(&format!(" default {default}"));
            }
            Node::leaf(text(r, 0), NodeKind::Column).detail(detail)
        })
        .collect())
}

/// A relation's indexes: `unique btree (email)`.
async fn indexes(pg: &Postgres, schema: &str, table: &str) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT i.relname::text, x.indisunique, x.indisprimary, pg_get_indexdef(x.indexrelid) \
         FROM pg_index x JOIN pg_class i ON i.oid = x.indexrelid WHERE x.indrelid = {REL} ORDER BY 1"
    );
    let rows = query(pg, &sql, &[&schema, &table]).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let (name, def) = (text(r, 0), text(r, 3));
            let method = def.split_once(" USING ").map_or(def.as_str(), |(_, m)| m);
            let detail = match (flag(r, 2), flag(r, 1)) {
                (true, _) => format!("primary {method}"),
                (_, true) => format!("unique {method}"),
                _ => method.to_owned(),
            };
            let q = qualified(schema, &name);
            Node::leaf(name, NodeKind::Index)
                .detail(detail)
                .query(format!("SELECT pg_get_indexdef({}::regclass) AS ddl", literal(&q)))
        })
        .collect())
}

/// A table's constraints, with their definitions.
async fn constraints(pg: &Postgres, schema: &str, table: &str) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT conname::text, pg_get_constraintdef(oid) FROM pg_constraint \
         WHERE conrelid = {REL} AND contype <> 'n' ORDER BY contype, conname"
    );
    let rows = query(pg, &sql, &[&schema, &table]).await?;
    let q = qualified(schema, table);
    Ok(rows
        .iter()
        .map(|r| {
            let (name, def) = (text(r, 0), text(r, 1));
            let query = format!(
                "SELECT 'ALTER TABLE {} ADD CONSTRAINT {} ' || pg_get_constraintdef(oid) || ';' AS ddl FROM pg_constraint \
                 WHERE conrelid = {}::regclass AND conname = {}",
                q.replace('\'', "''"),
                ident(&name).replace('\'', "''"),
                literal(&q),
                literal(&name)
            );
            Node::leaf(name, NodeKind::Constraint).detail(def).query(query)
        })
        .collect())
}

/// A table's triggers: `BEFORE INSERT OR UPDATE` beside each.
async fn triggers(pg: &Postgres, schema: &str, table: &str) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT tgname::text, pg_get_triggerdef(oid) FROM pg_trigger WHERE tgrelid = {REL} AND NOT tgisinternal ORDER BY 1"
    );
    let rows = query(pg, &sql, &[&schema, &table]).await?;
    let q = qualified(schema, table);
    Ok(rows
        .iter()
        .map(|r| {
            let (name, def) = (text(r, 0), text(r, 1));
            // `CREATE TRIGGER name BEFORE INSERT ON t …` → `BEFORE INSERT`.
            let when = def
                .split_once(&format!("TRIGGER {} ", ident(&name)))
                .and_then(|(_, rest)| rest.split_once(" ON "))
                .map_or("", |(w, _)| w)
                .to_owned();
            let query = format!(
                "SELECT pg_get_triggerdef(oid, true) || ';' AS ddl FROM pg_trigger WHERE tgrelid = {}::regclass AND tgname = {}",
                literal(&q),
                literal(&name)
            );
            let node = Node::leaf(name, NodeKind::Trigger).query(query);
            if when.is_empty() { node } else { node.detail(when) }
        })
        .collect())
}

/// Schemas, tables, views, functions and columns outside the system schemas
/// (qualified when their schema isn't on the search path).
pub async fn completions(pg: &Postgres) -> Result<Vec<Completion>> {
    let rows = query(
        pg,
        "SELECT kind, label, detail FROM ( \
           SELECT 1 AS ord, 'schema' AS kind, nspname::text AS label, NULL::text AS detail FROM pg_namespace n \
           WHERE nspname NOT LIKE 'pg\\_%' AND nspname <> 'information_schema' \
         UNION ALL \
           SELECT 2, CASE WHEN c.relkind IN ('v', 'm') THEN 'view' ELSE 'table' END, \
             CASE WHEN n.nspname = ANY (current_schemas(false)) THEN c.relname::text ELSE n.nspname || '.' || c.relname END, \
             n.nspname || '.' || c.relname \
           FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
           WHERE c.relkind IN ('r', 'p', 'f', 'v', 'm') AND n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema' \
         UNION ALL \
           SELECT 3, 'function', p.proname::text, \
             n.nspname || '.' || p.proname || '(' || pg_get_function_identity_arguments(p.oid) || ')' \
           FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
           WHERE p.prokind IN ('f', 'p') AND n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema' \
         UNION ALL \
           SELECT 4, 'column', a.attname::text, c.relname || '.' || a.attname || ' ' || format_type(a.atttypid, a.atttypmod) \
           FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
           WHERE a.attnum > 0 AND NOT a.attisdropped AND c.relkind IN ('r', 'p', 'f', 'v', 'm') \
             AND n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema' \
         ) x ORDER BY ord, label LIMIT $1",
        &[&MAX_COMPLETIONS],
    )
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let kind = match text(r, 0).as_str() {
                "schema" => CompletionKind::Schema,
                "table" => CompletionKind::Table,
                "view" => CompletionKind::View,
                "function" => CompletionKind::Function,
                _ => CompletionKind::Column,
            };
            let item = Completion::new(text(r, 1), kind);
            match text(r, 2) {
                d if d.is_empty() => item,
                d => item.detail(d),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_counts() {
        assert_eq!(compact(999), "999");
        assert_eq!(compact(1234), "1.2k");
        assert_eq!(compact(2_500_000), "2.5M");
    }

    #[test]
    fn table_queries_quote_names() {
        let n = relation_node("public", "My Table", "@tables");
        assert_eq!(n.query.as_deref(), Some("SELECT * FROM public.\"My Table\" LIMIT 100"));
        assert!(n.actions.iter().any(|a| a.label == "DDL" && a.query.contains("'public.\"My Table\"'::regclass")));
        assert!(n.actions.iter().all(|a| !a.query.to_ascii_uppercase().contains("DROP ")));
    }
}
