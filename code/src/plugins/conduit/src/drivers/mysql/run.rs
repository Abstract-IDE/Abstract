//! Running one statement and turning its results into outputs.

use mysql_async::{Conn, prelude::Queryable};

use crate::core::{Column, Exec, Output, Result, Table};
use crate::drivers::mysql::{error, types};

/// Run `sql` on `conn`, sending each result set to `exec.sink`: a table per
/// row-returning set, a status for the others, then a notice per warning.
///
/// Rows past `exec.max_rows` are read and dropped (the table is marked
/// truncated), so the session stays usable and later result sets still
/// show.
pub async fn statement(conn: &mut Conn, sql: &str, exec: &Exec) -> Result<()> {
    let mut warnings = 0u16;
    {
        let mut result = conn.query_iter(sql).await.map_err(error::map)?;
        let mut tables = 0usize;
        // `None`: nothing pending any more.
        while let Some(columns) = result.columns() {
            if columns.is_empty() {
                let (affected, id, info) = (result.affected_rows(), result.last_insert_id(), result.info());
                warnings = warnings.max(result.warnings());
                // After a procedure's result sets, its closing OK says nothing.
                if (tables == 0 || affected > 0) && !exec.sink.emit(Output::Status(status(affected, id, &info))) {
                    return Ok(());
                }
                // On to the next set.
                result.next().await.map_err(error::map)?;
            } else {
                let mut table = Table::new(columns.iter().map(|c| Column::typed(c.name_str(), types::type_name(c))));
                while let Some(row) = result.next().await.map_err(error::map)? {
                    if table.rows.len() < exec.max_rows {
                        table.push(
                            row.unwrap().into_iter().zip(columns.iter()).map(|(v, c)| types::value(c, v)).collect(),
                        );
                    } else {
                        table.truncated = true;
                    }
                }
                warnings = warnings.max(result.warnings());
                tables += 1;
                if !exec.sink.emit(table) {
                    return Ok(());
                }
            }
            if result.is_empty() {
                break;
            }
        }
    }
    if warnings > 0 {
        show_warnings(conn, exec, warnings).await;
    }
    Ok(())
}

/// `"3 rows affected, last insert id 7 (Records: 3  Duplicates: 0  Warnings: 0)"`.
pub fn status(affected: u64, last_insert_id: Option<u64>, info: &str) -> String {
    let mut out = format!("{affected} row{} affected", if affected == 1 { "" } else { "s" });
    if let Some(id) = last_insert_id.filter(|&id| id > 0) {
        out.push_str(&format!(", last insert id {id}"));
    }
    if !info.is_empty() {
        out.push_str(&format!(" ({info})"));
    }
    out
}

/// Each warning the last statement left, as a notice (just the count when
/// `SHOW WARNINGS` fails).
async fn show_warnings(conn: &mut Conn, exec: &Exec, count: u16) {
    let rows: Vec<(String, u32, String)> = match conn.query("SHOW WARNINGS").await {
        Ok(rows) => rows,
        Err(_) => {
            exec.sink.emit(Output::notice(format!("{count} warning{}", if count == 1 { "" } else { "s" })));
            return;
        },
    };
    for (level, code, message) in rows {
        if !exec.sink.emit(Output::notice(format!("{level} {code}: {message}"))) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses() {
        assert_eq!(status(1, None, ""), "1 row affected");
        assert_eq!(
            status(3, Some(7), "Records: 3  Duplicates: 0  Warnings: 0"),
            "3 rows affected, last insert id 7 (Records: 3  Duplicates: 0  Warnings: 0)"
        );
        assert_eq!(status(0, Some(0), ""), "0 rows affected");
    }
}
