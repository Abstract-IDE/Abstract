//! Running one statement: rows into a [`Table`], or a status line.

use std::sync::atomic::Ordering;

use crate::core::{Column, Error, Output, Table, Value};
use duckdb::{Connection, arrow::datatypes::DataType};

use crate::drivers::duckdb::{runner::Cancelled, sql, types};

/// Run `statement`, keeping at most `max_rows` rows.
pub fn run(conn: &Connection, statement: &str, max_rows: usize, cancelled: &Cancelled) -> crate::core::Result<Output> {
    let mut stmt = conn.prepare(statement).map_err(error)?;
    // Logical types (DuckDB's names, `JSON` included) come from the prepared
    // statement; Arrow's only say `Utf8`, `Int32`.
    let declared: Vec<(String, bool)> = (0..stmt.column_count())
        .map(|i| {
            let t = stmt.column_logical_type(i);
            (types::type_name(&t), t.get_alias().is_some_and(|a| a.eq_ignore_ascii_case("json")))
        })
        .collect();
    let verb = sql::leading_words(statement, 1).pop().unwrap_or_default();
    let mut stream = stmt.stream_arrow([]).map_err(error)?;
    let schema = stream.get_schema();
    let fields = schema.fields();
    // DML answers with a lone `Count` column, some DDL with a lone, empty
    // `Success` one: a status, not a table.
    let lone = |name: &str, ty: DataType| fields.len() == 1 && fields[0].name() == name && *fields[0].data_type() == ty;
    let counted = lone("Count", DataType::Int64);
    let row_kind =
        matches!(verb.as_str(), "SELECT" | "FROM" | "WITH" | "VALUES" | "TABLE" | "SHOW" | "DESCRIBE" | "SUMMARIZE");
    if fields.is_empty() || ((counted || lone("Success", DataType::Boolean)) && !row_kind) {
        if matches!(verb.as_str(), "INSERT" | "UPDATE" | "DELETE") && counted {
            let n = match stream.next() {
                Some(batch) => {
                    let batch = batch.map_err(error)?;
                    match types::value(batch.column(0), 0, false) {
                        Value::Int(n) => n,
                        _ => 0,
                    }
                },
                None => 0,
            };
            return Ok(Output::Status(format!("{n} row{} affected", if n == 1 { "" } else { "s" })));
        }
        return Ok(Output::Status(sql::command_tag(statement)));
    }
    let typed = declared.len() == fields.len();
    let mut table = Table::new(fields.iter().enumerate().map(|(i, f)| Column {
        name: f.name().clone(),
        type_name: Some(if typed { declared[i].0.clone() } else { f.data_type().to_string() }),
    }));
    let json: Vec<bool> = (0..fields.len()).map(|i| typed && declared[i].1).collect();
    'batches: for batch in stream {
        let batch = batch.map_err(error)?;
        for row in 0..batch.num_rows() {
            if cancelled.load(Ordering::Relaxed) {
                return Err(Error::other("cancelled"));
            }
            if table.rows.len() == max_rows {
                table.truncated = true;
                break 'batches;
            }
            table.push(batch.columns().iter().zip(&json).map(|(col, json)| types::value(col, row, *json)).collect());
        }
    }
    Ok(shown(table))
}

/// Results meant for reading as text: `EXPLAIN`'s plan, and the one-row
/// `ddl` column of the DDL node actions.
fn shown(mut table: Table) -> Output {
    let names: Vec<&str> = table.columns.iter().map(|c| c.name.as_str()).collect();
    if names == ["explain_key", "explain_value"] {
        let plans: Vec<String> = table.rows.iter().map(|r| r[1].to_string()).collect();
        return Output::text(plans.join("\n"));
    }
    if names == ["ddl"]
        && table.rows.len() == 1
        && let Some(Value::Text(text)) = table.rows.pop().and_then(|mut r| r.pop())
    {
        return Output::text_as(text, "sql");
    }
    Output::Table(table)
}

/// A DuckDB error as Conduit's: failing to open or read the file drops the
/// connection, anything else is the statement's fault.
pub fn error(e: duckdb::Error) -> Error {
    let text = message(&e);
    if text.starts_with("IO Error") || text.contains("database has been invalidated") {
        Error::connection(text)
    } else if text.starts_with("INTERRUPT") {
        Error::query("interrupted")
    } else {
        Error::query(text)
    }
}

/// What went wrong, as DuckDB says it.
pub fn message(e: &duckdb::Error) -> String {
    match e {
        duckdb::Error::DuckDBFailure(f, msg) => msg.clone().unwrap_or_else(|| f.to_string()),
        _ => e.to_string(),
    }
}
