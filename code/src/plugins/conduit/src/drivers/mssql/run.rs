//! Running one statement (a T-SQL batch) and turning its results into
//! outputs.

use futures::TryStreamExt;
use tiberius::{ColumnType, QueryItem};

use crate::core::{Column, Exec, Output, Result, Table};
use crate::drivers::mssql::{client::Client, error, types};

/// Run `sql` on `client`, sending each result set to `exec.sink` as a
/// table; a batch without any gets a status with `@@ROWCOUNT`.
///
/// Rows past `exec.max_rows` are read and dropped (the table is marked
/// truncated), so the rest of the batch still runs and later result sets
/// still show.
pub async fn statement(client: &mut Client, sql: &str, exec: &Exec) -> Result<()> {
    let mut tables = 0usize;
    {
        let mut stream = client.simple_query(sql).await.map_err(error::map)?;
        let mut current: Option<(Table, Vec<ColumnType>)> = None;
        while let Some(item) = stream.try_next().await.map_err(error::map)? {
            match item {
                QueryItem::Metadata(meta) => {
                    if let Some((table, _)) = current.take() {
                        tables += 1;
                        if !exec.sink.emit(table) {
                            return Ok(());
                        }
                    }
                    let types: Vec<ColumnType> = meta.columns().iter().map(|c| c.column_type()).collect();
                    let table = Table::new(
                        meta.columns().iter().map(|c| Column::typed(c.name(), types::type_name(c.column_type()))),
                    );
                    current = Some((table, types));
                },
                QueryItem::Row(row) => {
                    let Some((table, types)) = current.as_mut() else { continue };
                    if table.rows.len() < exec.max_rows {
                        table.push(row.into_iter().zip(types.iter()).map(|(d, &ty)| types::value(ty, d)).collect());
                    } else {
                        table.truncated = true;
                    }
                },
            }
        }
        if let Some((table, _)) = current.take() {
            tables += 1;
            if !exec.sink.emit(table) {
                return Ok(());
            }
        }
    }
    if tables == 0 {
        // tiberius does not pass on the DONE tokens' counts; the session's
        // @@ROWCOUNT still holds the last statement's.
        let count = client
            .simple_query("SELECT CAST(@@ROWCOUNT AS bigint)")
            .await
            .map_err(error::map)?
            .into_row()
            .await
            .map_err(error::map)?
            .and_then(|row| row.get::<i64, _>(0))
            .unwrap_or(0);
        exec.sink.emit(Output::Status(status(count)));
    }
    Ok(())
}

/// `"3 rows affected"`.
pub fn status(count: i64) -> String {
    format!("{count} row{} affected", if count == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses() {
        assert_eq!(status(1), "1 row affected");
        assert_eq!(status(0), "0 rows affected");
    }
}
