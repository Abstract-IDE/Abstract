//! Running one statement: rows into a [`Table`], or a status line.

use std::sync::atomic::Ordering;

use crate::core::{Column, Error, Output, Table, Value};
use rusqlite::{Connection, ErrorCode, types::ValueRef};

use crate::drivers::sqlite::{runner::Cancelled, sql};

/// Run `statement`, keeping at most `max_rows` rows.
pub fn run(conn: &Connection, statement: &str, max_rows: usize, cancelled: &Cancelled) -> crate::core::Result<Output> {
    let mut stmt = conn.prepare(statement).map_err(error)?;
    if stmt.column_count() == 0 {
        let before = conn.total_changes();
        stmt.raw_execute().map_err(error)?;
        let changed = conn.total_changes() != before;
        let verb = sql::leading_words(statement, 1).pop().unwrap_or_default();
        // `changes()` only counts INSERT/UPDATE/DELETE and keeps its value
        // across other statements, so it is read only when this one changed
        // rows.
        let dml = matches!(verb.as_str(), "INSERT" | "UPDATE" | "DELETE" | "REPLACE");
        return Ok(Output::Status(if dml || (verb == "WITH" && changed) {
            let n = if changed { conn.changes() } else { 0 };
            format!("{n} row{} affected", if n == 1 { "" } else { "s" })
        } else {
            sql::command_tag(statement)
        }));
    }
    let decls: Vec<Option<String>> = stmt.columns().map(|c| c.decl_type().map(str::to_owned)).collect();
    let mut table = Table::new(
        stmt.columns()
            .map(|c| Column { name: c.name().to_owned(), type_name: c.decl_type().map(str::to_owned) }),
    );
    let mut rows = stmt.raw_query();
    while let Some(row) = rows.next().map_err(error)? {
        if cancelled.load(Ordering::Relaxed) {
            return Err(Error::other("cancelled"));
        }
        if table.rows.len() == max_rows {
            table.truncated = true;
            break;
        }
        let values = decls
            .iter()
            .enumerate()
            .map(|(i, decl)| row.get_ref(i).map(|v| value(v, decl.as_deref())))
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(error)?;
        table.push(values);
    }
    Ok(shown(table))
}

/// A one-row `ddl` column (the DDL node action) as SQL text to read, not a
/// one-cell table.
fn shown(mut table: Table) -> Output {
    if table.columns.len() == 1
        && table.columns[0].name == "ddl"
        && table.rows.len() == 1
        && let Some(Value::Text(text)) = table.rows.pop().and_then(|mut r| r.pop())
    {
        return Output::text_as(text, "sql");
    }
    Output::Table(table)
}

/// A cell, read with its column's declared type: SQLite stores booleans as
/// integers and JSON as text, the declaration says which they are.
pub fn value(v: ValueRef<'_>, decl: Option<&str>) -> Value {
    let decl = decl.map(str::to_ascii_uppercase);
    let decl = decl.as_deref().unwrap_or("");
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i @ (0 | 1)) if decl.contains("BOOL") => Value::Bool(i == 1),
        ValueRef::Integer(i) => Value::Int(i),
        ValueRef::Real(f) => Value::Float(f),
        ValueRef::Text(bytes) => {
            let text = String::from_utf8_lossy(bytes);
            if decl.contains("JSON")
                && let Ok(j @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) =
                    serde_json::from_str(&text)
            {
                return Value::Json(j);
            }
            Value::Text(text.into_owned())
        },
        ValueRef::Blob(bytes) => Value::Bytes(bytes.to_vec()),
    }
}

/// A rusqlite error as Conduit's: a broken or unreadable file drops the
/// connection, anything else is the statement's fault.
pub fn error(e: rusqlite::Error) -> Error {
    match &e {
        rusqlite::Error::SqliteFailure(f, _) => {
            let text = message(&e);
            match f.code {
                ErrorCode::CannotOpen
                | ErrorCode::NotADatabase
                | ErrorCode::DatabaseCorrupt
                | ErrorCode::SystemIoFailure => Error::connection(text),
                ErrorCode::OperationInterrupted => Error::query("interrupted"),
                _ => Error::query(text),
            }
        },
        _ => Error::query(e),
    }
}

/// What went wrong, as SQLite says it.
pub fn message(e: &rusqlite::Error) -> String {
    match e {
        rusqlite::Error::SqliteFailure(f, msg) => msg.clone().unwrap_or_else(|| f.to_string()),
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_follow_declarations() {
        assert_eq!(value(ValueRef::Integer(1), Some("boolean")), Value::Bool(true));
        assert_eq!(value(ValueRef::Integer(2), Some("BOOLEAN")), Value::Int(2));
        assert_eq!(value(ValueRef::Integer(1), Some("INTEGER")), Value::Int(1));
        assert_eq!(value(ValueRef::Text(b"{\"a\":1}"), Some("JSON")), Value::Json(serde_json::json!({"a": 1})));
        assert_eq!(value(ValueRef::Text(b"{\"a\":1}"), None), Value::text("{\"a\":1}"));
        assert_eq!(value(ValueRef::Text(b"3"), Some("JSON")), Value::text("3"));
        assert_eq!(value(ValueRef::Real(1.5), None), Value::Float(1.5));
        assert_eq!(value(ValueRef::Blob(&[0, 1]), None), Value::Bytes(vec![0, 1]));
        assert_eq!(value(ValueRef::Null, Some("TEXT")), Value::Null);
    }
}
