//! Reading `system_schema`: keyspaces, tables, columns, views, types and
//! indexes, as plain structs.

use crate::core::Result;
use scylla::value::{CqlValue, Row};

use crate::drivers::cassandra::client::{Cassandra, literal, text};

/// Keyspaces whose names start with this are the cluster's own.
pub(crate) fn is_system(keyspace: &str) -> bool {
    keyspace.starts_with("system") || keyspace == "dse_system" || keyspace == "dse_security"
}

/// One column of a table or view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Column {
    pub name: String,
    /// The CQL type (`frozen<list<int>>`).
    pub ty: String,
    /// `partition_key`, `clustering`, `static` or `regular`.
    pub kind: String,
    /// Its place in the partition or clustering key.
    pub position: i32,
    /// `asc`, `desc` or `none`.
    pub order: String,
}

impl Column {
    /// Its role, for the tree (`partition key 1`, `clustering 1 desc`).
    pub(crate) fn role(&self) -> Option<String> {
        match self.kind.as_str() {
            "partition_key" => Some(format!("partition key {}", self.position + 1)),
            "clustering" => {
                let order = if self.order == "desc" { " desc" } else { "" };
                Some(format!("clustering {}{order}", self.position + 1))
            },
            "static" => Some("static".into()),
            _ => None,
        }
    }
}

/// Columns in key order: partition key, clustering, static, then regular by
/// name.
pub(crate) fn sort_columns(columns: &mut [Column]) {
    let rank = |c: &Column| match c.kind.as_str() {
        "partition_key" => 0,
        "clustering" => 1,
        "static" => 2,
        _ => 3,
    };
    columns.sort_by(|a, b| (rank(a), a.position, &a.name).cmp(&(rank(b), b.position, &b.name)));
}

/// A user-defined type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UserType {
    pub name: String,
    pub fields: Vec<(String, String)>,
}

/// A secondary index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Index {
    pub name: String,
    pub table: String,
    /// `COMPOSITES`, `KEYS` or `CUSTOM`.
    pub kind: String,
    pub options: Vec<(String, String)>,
}

impl Index {
    pub(crate) fn option(&self, key: &str) -> Option<&str> {
        self.options.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

/// A materialized view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub name: String,
    pub base: String,
    pub where_clause: String,
    pub all_columns: bool,
}

/// A map column as text pairs.
pub(crate) fn text_map(row: &Row, i: usize) -> Vec<(String, String)> {
    match row.columns.get(i).and_then(Option::as_ref) {
        Some(CqlValue::Map(pairs)) => pairs.iter().map(|(k, v)| (plain(k), plain(v))).collect(),
        _ => Vec::new(),
    }
}

/// A list column as text.
fn text_list(row: &Row, i: usize) -> Vec<String> {
    match row.columns.get(i).and_then(Option::as_ref) {
        Some(CqlValue::List(items)) => items.iter().map(plain).collect(),
        _ => Vec::new(),
    }
}

fn plain(v: &CqlValue) -> String {
    match v {
        CqlValue::Text(s) | CqlValue::Ascii(s) => s.clone(),
        other => crate::drivers::cassandra::convert::cell(Some(other)).to_string(),
    }
}

fn int(row: &Row, i: usize) -> i32 {
    match row.columns.get(i).and_then(Option::as_ref) {
        Some(CqlValue::Int(n)) => *n,
        _ => 0,
    }
}

fn boolean(row: &Row, i: usize) -> bool {
    matches!(row.columns.get(i).and_then(Option::as_ref), Some(CqlValue::Boolean(true)))
}

impl Cassandra {
    /// Every keyspace name, sorted.
    pub(crate) async fn keyspaces(&self) -> Result<Vec<(String, Vec<(String, String)>)>> {
        let rows = self.rows("SELECT keyspace_name, replication FROM system_schema.keyspaces").await?;
        let mut out: Vec<_> = rows.iter().map(|r| (text(r, 0), text_map(r, 1))).collect();
        out.sort();
        Ok(out)
    }

    /// The names of a keyspace's tables (or views), sorted.
    pub(crate) async fn names(&self, ks: &str, what: &str) -> Result<Vec<String>> {
        let (table, column) = match what {
            "views" => ("views", "view_name"),
            "types" => ("types", "type_name"),
            _ => ("tables", "table_name"),
        };
        let cql = format!("SELECT {column} FROM system_schema.{table} WHERE keyspace_name = {}", literal(ks));
        let mut names: Vec<String> = self.rows(&cql).await?.iter().map(|r| text(r, 0)).collect();
        names.sort();
        Ok(names)
    }

    /// A table's (or view's) columns, in key order.
    pub(crate) async fn columns(&self, ks: &str, table: &str) -> Result<Vec<Column>> {
        let cql = format!(
            "SELECT column_name, type, kind, position, clustering_order FROM system_schema.columns \
             WHERE keyspace_name = {} AND table_name = {}",
            literal(ks),
            literal(table)
        );
        let mut columns: Vec<Column> = self
            .rows(&cql)
            .await?
            .iter()
            .map(|r| Column {
                name: text(r, 0),
                ty: text(r, 1),
                kind: text(r, 2),
                position: int(r, 3),
                order: text(r, 4),
            })
            .collect();
        sort_columns(&mut columns);
        Ok(columns)
    }

    /// A keyspace's indexes (one table's with `table`).
    pub(crate) async fn indexes(&self, ks: &str, table: Option<&str>) -> Result<Vec<Index>> {
        let mut cql = format!(
            "SELECT index_name, table_name, kind, options FROM system_schema.indexes WHERE keyspace_name = {}",
            literal(ks)
        );
        if let Some(t) = table {
            cql.push_str(&format!(" AND table_name = {}", literal(t)));
        }
        let mut out: Vec<Index> = self
            .rows(&cql)
            .await?
            .iter()
            .map(|r| Index { name: text(r, 0), table: text(r, 1), kind: text(r, 2), options: text_map(r, 3) })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// A keyspace's user-defined types.
    pub(crate) async fn types(&self, ks: &str) -> Result<Vec<UserType>> {
        let cql = format!(
            "SELECT type_name, field_names, field_types FROM system_schema.types WHERE keyspace_name = {}",
            literal(ks)
        );
        let mut out: Vec<UserType> = self
            .rows(&cql)
            .await?
            .iter()
            .map(|r| UserType { name: text(r, 0), fields: text_list(r, 1).into_iter().zip(text_list(r, 2)).collect() })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// A keyspace's materialized views.
    pub(crate) async fn views(&self, ks: &str) -> Result<Vec<View>> {
        let cql = format!(
            "SELECT view_name, base_table_name, where_clause, include_all_columns FROM system_schema.views \
             WHERE keyspace_name = {}",
            literal(ks)
        );
        let mut out: Vec<View> = self
            .rows(&cql)
            .await?
            .iter()
            .map(|r| View { name: text(r, 0), base: text(r, 1), where_clause: text(r, 2), all_columns: boolean(r, 3) })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, kind: &str, position: i32) -> Column {
        Column { name: name.into(), ty: "int".into(), kind: kind.into(), position, order: "none".into() }
    }

    #[test]
    fn key_order() {
        let mut cols = vec![
            col("z", "regular", -1),
            col("c2", "clustering", 1),
            col("p", "partition_key", 0),
            col("a", "regular", -1),
            col("c1", "clustering", 0),
            col("s", "static", -1),
        ];
        sort_columns(&mut cols);
        let names: Vec<_> = cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["p", "c1", "c2", "s", "a", "z"]);
        assert_eq!(cols[0].role().as_deref(), Some("partition key 1"));
        assert_eq!(cols[4].role(), None);
        assert!(is_system("system_auth"));
        assert!(!is_system("shop"));
    }
}
