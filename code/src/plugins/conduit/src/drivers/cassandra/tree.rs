//! The sidebar tree (keyspaces → Tables / Materialized views / Types →
//! Columns / Indexes) and completion items.

use crate::core::{Completion, CompletionKind, Node, NodeKind, Result};

use crate::drivers::cassandra::{
    client::{Cassandra, ident, literal},
    schema,
};

const SYSTEM: &str = "System";
const TABLES: &str = "Tables";
const VIEWS: &str = "Materialized views";
const TYPES: &str = "Types";
const COLUMNS: &str = "Columns";
const INDEXES: &str = "Indexes";
/// The most completion items.
const MAX_COMPLETIONS: usize = 5000;

/// CQL keywords, for completion.
const KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "AND",
    "LIMIT",
    "PER PARTITION LIMIT",
    "ALLOW FILTERING",
    "ORDER BY",
    "GROUP BY",
    "DISTINCT",
    "COUNT",
    "INSERT INTO",
    "VALUES",
    "IF NOT EXISTS",
    "IF EXISTS",
    "USING TTL",
    "USING TIMESTAMP",
    "UPDATE",
    "SET",
    "DELETE",
    "BEGIN BATCH",
    "APPLY BATCH",
    "TRUNCATE",
    "USE",
    "CREATE KEYSPACE",
    "CREATE TABLE",
    "CREATE INDEX",
    "CREATE TYPE",
    "CREATE MATERIALIZED VIEW",
    "ALTER TABLE",
    "ALTER KEYSPACE",
    "DROP TABLE",
    "DROP KEYSPACE",
    "DROP INDEX",
    "PRIMARY KEY",
    "CLUSTERING ORDER BY",
    "WITH",
    "REPLICATION",
    "DESCRIBE",
    "TOKEN",
    "WRITETIME",
    "TTL",
    "JSON",
    "CONTAINS",
    "CONTAINS KEY",
    "IN",
    "ASC",
    "DESC",
    "frozen",
    "list",
    "set",
    "map",
    "tuple",
    "text",
    "int",
    "bigint",
    "varint",
    "uuid",
    "timeuuid",
    "timestamp",
    "date",
    "time",
    "boolean",
    "double",
    "float",
    "decimal",
    "blob",
    "inet",
    "counter",
    "duration",
    "smallint",
    "tinyint",
    "ascii",
];

/// `"ks"."t"`.
fn qualified(ks: &str, t: &str) -> String {
    format!("{}.{}", ident(ks), ident(t))
}

impl Cassandra {
    pub(crate) async fn tree(&self, path: &[String]) -> Result<Vec<Node>> {
        let path = match path {
            [first, rest @ ..] if first == SYSTEM && !rest.is_empty() => rest,
            _ => path,
        };
        match path {
            [] => self.keyspace_nodes(false).await,
            [folder] if folder == SYSTEM => self.keyspace_nodes(true).await,
            [_ks] => Ok(vec![
                Node::branch(TABLES, NodeKind::Folder),
                Node::branch(VIEWS, NodeKind::Folder),
                Node::branch(TYPES, NodeKind::Folder),
            ]),
            [ks, folder] if folder == TABLES => self.table_nodes(ks).await,
            [ks, folder] if folder == VIEWS => self.view_nodes(ks).await,
            [ks, folder] if folder == TYPES => self.type_nodes(ks).await,
            [_ks, folder, _table] if folder == TABLES => {
                Ok(vec![Node::branch(COLUMNS, NodeKind::Folder), Node::branch(INDEXES, NodeKind::Folder)])
            },
            [ks, folder, table, sub] if folder == TABLES && sub == COLUMNS => self.column_nodes(ks, table).await,
            [ks, folder, view] if folder == VIEWS => self.column_nodes(ks, view).await,
            [ks, folder, table, sub] if folder == TABLES && sub == INDEXES => self.index_nodes(ks, table).await,
            [ks, folder, ty] if folder == TYPES => {
                let types = self.types(ks).await?;
                Ok(types
                    .into_iter()
                    .find(|t| &t.name == ty)
                    .map(|t| t.fields.into_iter().map(|(n, ty)| Node::leaf(n, NodeKind::Column).detail(ty)).collect())
                    .unwrap_or_default())
            },
            _ => Ok(Vec::new()),
        }
    }

    /// User keyspaces then a System folder, or (with `system`) the system
    /// keyspaces.
    async fn keyspace_nodes(&self, system: bool) -> Result<Vec<Node>> {
        let mut nodes: Vec<Node> = self
            .keyspaces()
            .await?
            .into_iter()
            .filter(|(ks, _)| schema::is_system(ks) == system)
            .map(|(ks, replication)| {
                let class = replication
                    .iter()
                    .find(|(k, _)| k == "class")
                    .map(|(_, v)| v.rsplit('.').next().unwrap_or(v).to_owned())
                    .unwrap_or_default();
                let factors: Vec<String> =
                    replication.iter().filter(|(k, _)| k != "class").map(|(k, v)| format!("{k}={v}")).collect();
                let detail = format!("{class} {}", factors.join(" ")).replace("replication_factor", "rf");
                Node::branch(&ks, NodeKind::Keyspace)
                    .detail(detail.trim().to_owned())
                    .action("Describe", format!("DESCRIBE KEYSPACE {}", ident(&ks)))
                    .action(
                        "Tables",
                        format!("SELECT table_name FROM system_schema.tables WHERE keyspace_name = {}", literal(&ks)),
                    )
            })
            .collect();
        if !system {
            nodes.push(Node::branch(SYSTEM, NodeKind::Folder).detail("system keyspaces"));
        }
        Ok(nodes)
    }

    async fn table_nodes(&self, ks: &str) -> Result<Vec<Node>> {
        Ok(self
            .names(ks, "tables")
            .await?
            .into_iter()
            .map(|t| {
                let q = qualified(ks, &t);
                Node::branch(&t, NodeKind::Table)
                    .query(format!("SELECT * FROM {q} LIMIT 100"))
                    .action("Count (full scan, slow on big tables)", format!("SELECT COUNT(*) FROM {q}"))
                    .action("Describe", format!("DESCRIBE TABLE {q}"))
                    .action(
                        "Indexes",
                        format!(
                            "SELECT index_name, kind, options FROM system_schema.indexes \
                             WHERE keyspace_name = {} AND table_name = {}",
                            literal(ks),
                            literal(&t)
                        ),
                    )
            })
            .collect())
    }

    async fn view_nodes(&self, ks: &str) -> Result<Vec<Node>> {
        Ok(self
            .views(ks)
            .await?
            .into_iter()
            .map(|v| {
                let q = qualified(ks, &v.name);
                Node::branch(&v.name, NodeKind::View)
                    .detail(format!("on {}", v.base))
                    .query(format!("SELECT * FROM {q} LIMIT 100"))
                    .action("Count (full scan, slow on big views)", format!("SELECT COUNT(*) FROM {q}"))
            })
            .collect())
    }

    async fn type_nodes(&self, ks: &str) -> Result<Vec<Node>> {
        Ok(self
            .types(ks)
            .await?
            .into_iter()
            .map(|t| {
                Node::branch(&t.name, NodeKind::Info)
                    .detail(format!("{} fields", t.fields.len()))
                    .action("Describe", format!("DESCRIBE TYPE {}", qualified(ks, &t.name)))
            })
            .collect())
    }

    async fn column_nodes(&self, ks: &str, table: &str) -> Result<Vec<Node>> {
        Ok(self
            .columns(ks, table)
            .await?
            .into_iter()
            .map(|c| {
                let detail = match c.role() {
                    Some(role) => format!("{} · {role}", c.ty),
                    None => c.ty.clone(),
                };
                Node::leaf(&c.name, NodeKind::Column).detail(detail)
            })
            .collect())
    }

    async fn index_nodes(&self, ks: &str, table: &str) -> Result<Vec<Node>> {
        Ok(self
            .indexes(ks, Some(table))
            .await?
            .into_iter()
            .map(|i| {
                let detail = format!("{} ({})", i.option("target").unwrap_or("?"), i.kind.to_lowercase());
                Node::leaf(&i.name, NodeKind::Index).detail(detail)
            })
            .collect())
    }

    pub(crate) async fn complete(&self) -> Result<Vec<Completion>> {
        let mut out: Vec<Completion> = KEYWORDS.iter().map(|k| Completion::new(*k, CompletionKind::Keyword)).collect();
        let keyspaces = self.keyspaces().await?;
        for (ks, _) in &keyspaces {
            out.push(Completion::new(ks, CompletionKind::Schema));
        }
        let rows = self.rows("SELECT keyspace_name, table_name FROM system_schema.tables").await?;
        for r in &rows {
            let ks = crate::drivers::cassandra::client::text(r, 0);
            if schema::is_system(&ks) && ks != "system_schema" {
                continue;
            }
            out.push(Completion::new(crate::drivers::cassandra::client::text(r, 1), CompletionKind::Table).detail(ks));
        }
        let rows = self.rows("SELECT keyspace_name, table_name, column_name, type FROM system_schema.columns").await?;
        let mut seen = std::collections::HashSet::new();
        for r in &rows {
            if out.len() >= MAX_COMPLETIONS {
                break;
            }
            let ks = crate::drivers::cassandra::client::text(r, 0);
            if schema::is_system(&ks) {
                continue;
            }
            let (table, column) =
                (crate::drivers::cassandra::client::text(r, 1), crate::drivers::cassandra::client::text(r, 2));
            if seen.insert(column.clone()) {
                let detail = format!("{table} {}", crate::drivers::cassandra::client::text(r, 3));
                out.push(Completion::new(column, CompletionKind::Column).detail(detail));
            }
        }
        out.truncate(MAX_COMPLETIONS);
        Ok(out)
    }
}
