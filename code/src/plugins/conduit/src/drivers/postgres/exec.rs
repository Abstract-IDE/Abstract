//! Running one statement, and turning server errors into readable ones.

use std::{pin::pin, time::Duration};

use crate::core::{Column, Error, Exec, Output, Result, Table, Value};
use futures::{Stream, StreamExt};
use tokio_postgres::{
    SimpleQueryMessage,
    error::{DbError, ErrorPosition, SqlState},
    types::Type,
};

use crate::drivers::postgres::{
    driver::Postgres,
    sql::{self, Copy},
    types,
};

/// How long a result cut at `max_rows` may keep streaming before a cancel
/// request stops the server: a small remainder is quicker to read than to
/// cancel, and reading it to the end can't race the next statement.
const DRAIN_BEFORE_CANCEL: Duration = Duration::from_millis(250);

impl Postgres {
    /// Run one statement, sending its results to `exec.sink`.
    pub(crate) async fn run(&self, statement: &str, exec: &Exec) -> Result<()> {
        match sql::copy_kind(statement) {
            Some(Copy::In) => {
                return Err(Error::unsupported(
                    "COPY … FROM STDIN: there is no data to send (use INSERT, or COPY FROM a server file)",
                ));
            },
            Some(Copy::Out) => return self.copy_out(statement, exec).await,
            None => {},
        }
        // Describe it first for the column types: the simple protocol only
        // sends names. Several statements in one string can't be described;
        // they run untyped.
        let types: Option<Vec<Type>> = match self.client.prepare(statement).await {
            Ok(stmt) => Some(stmt.columns().iter().map(|c| c.type_().clone()).collect()),
            Err(e) if e.as_db_error().is_some_and(|db| db.message().contains("multiple commands")) => None,
            Err(e) => return Err(self.error(&e, statement)),
        };
        let stream = self.client.simple_query_raw(statement).await.map_err(|e| self.error(&e, statement))?;
        let mut stream = pin!(stream);
        let mut table: Option<(Table, Option<&[Type]>)> = None;
        let mut first = true;
        while let Some(msg) = stream.next().await {
            match msg.map_err(|e| self.error(&e, statement))? {
                SimpleQueryMessage::RowDescription(cols) => {
                    let typed = types.as_deref().filter(|t| first && t.len() == cols.len());
                    let columns = cols.iter().enumerate().map(|(i, c)| match typed {
                        Some(t) => Column::typed(c.name(), types::type_name(&t[i])),
                        None => Column::from(c.name()),
                    });
                    table = Some((Table::new(columns), typed));
                },
                SimpleQueryMessage::Row(row) => {
                    let Some((t, typed)) = table.as_mut() else { continue };
                    if t.rows.len() >= exec.max_rows {
                        t.truncated = true;
                        let (t, _) = table.take().unwrap_or_default();
                        exec.sink.emit(shown(t));
                        return self.stop(stream, statement).await;
                    }
                    t.push(
                        (0..row.len())
                            .map(|i| match typed {
                                Some(ty) => types::value(row.get(i), &ty[i]),
                                None => row.get(i).map_or(Value::Null, Value::text),
                            })
                            .collect(),
                    );
                },
                SimpleQueryMessage::CommandComplete(rows) => {
                    first = false;
                    match table.take() {
                        Some((t, _)) => exec.sink.emit(shown(t)),
                        None => exec.sink.emit(Output::Status(sql::command_tag(statement, rows))),
                    };
                },
                _ => {},
            }
        }
        Ok(())
    }

    /// Stop a result that has all the rows it keeps: read what is left
    /// for a moment, then ask the server to cancel it (outside a
    /// transaction block, which the cancel would abort), and read to the
    /// end so the connection is ready for the next statement.
    async fn stop<S>(&self, mut stream: std::pin::Pin<&mut S>, statement: &str) -> Result<()>
    where
        S: Stream<Item = Result<SimpleQueryMessage, tokio_postgres::Error>>,
    {
        let drained = tokio::time::timeout(DRAIN_BEFORE_CANCEL, drain(stream.as_mut())).await;
        let end = match drained {
            Ok(end) => end,
            Err(_) if self.in_transaction() => drain(stream.as_mut()).await,
            Err(_) => {
                let _ = self.client.cancel_token().cancel_query(self.tls.clone()).await;
                let end = drain(stream.as_mut()).await;
                // It finished before the cancel landed: give the request time
                // to arrive while idle (where the server ignores it).
                if !matches!(&end, Err(e) if e.code() == Some(&SqlState::QUERY_CANCELED)) {
                    let_cancel_land().await;
                }
                end
            },
        };
        match end {
            Err(e) if e.as_db_error().is_none() => Err(self.error(&e, statement)),
            _ => Ok(()),
        }
    }

    /// `COPY … TO STDOUT`: the data as text, at most `max_rows` lines.
    async fn copy_out(&self, statement: &str, exec: &Exec) -> Result<()> {
        let stream = self.client.copy_out(statement).await.map_err(|e| self.error(&e, statement))?;
        let mut stream = pin!(stream);
        let mut data = Vec::new();
        let mut lines = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| self.error(&e, statement))?;
            if lines <= exec.max_rows {
                lines += chunk.iter().filter(|b| **b == b'\n').count();
                data.extend_from_slice(&chunk);
            }
        }
        let mut text = String::from_utf8_lossy(&data).into_owned();
        if lines > exec.max_rows {
            let cut = text.match_indices('\n').nth(exec.max_rows.saturating_sub(1)).map_or(0, |(i, _)| i + 1);
            text.truncate(cut);
            text.push_str(&format!("… (first {} lines)\n", exec.max_rows));
        }
        exec.sink.emit(Output::text(text));
        Ok(())
    }

    /// A `tokio-postgres` error as Conduit's. Server errors are the
    /// statement's (unless the server is going away); anything else means the
    /// connection itself failed.
    pub(crate) fn error(&self, e: &tokio_postgres::Error, statement: &str) -> Error {
        match e.as_db_error() {
            Some(db) => {
                let text = db_message(db, statement);
                let code = db.code().code();
                if code.starts_with("08") || matches!(code, "57P01" | "57P02" | "57P03") {
                    Error::connection(text)
                } else {
                    Error::query(text)
                }
            },
            None => Error::connection(message(e)),
        }
    }
}

/// Read a stream to its end; the first error, if any.
async fn drain<S>(mut stream: std::pin::Pin<&mut S>) -> Result<(), tokio_postgres::Error>
where
    S: Stream<Item = Result<SimpleQueryMessage, tokio_postgres::Error>>,
{
    while let Some(msg) = stream.next().await {
        msg?;
    }
    Ok(())
}

/// Wait long enough for a cancel request already sent to reach the server.
pub(crate) async fn let_cancel_land() {
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// Results meant for reading as text: `EXPLAIN`'s plan, and the one-row
/// `ddl` column of the DDL node actions.
fn shown(mut table: Table) -> Output {
    if table.columns.len() == 1 {
        let col = &table.columns[0];
        if col.name == "QUERY PLAN" {
            let json = col.type_name.as_deref() == Some("json");
            let lines: Vec<String> = table.rows.iter().map(|r| r[0].to_string()).collect();
            let text = lines.join("\n");
            return if json { Output::text_as(text, "json") } else { Output::text(text) };
        }
        if col.name == "ddl"
            && table.rows.len() == 1
            && let Some(Value::Text(text)) = table.rows.pop().and_then(|mut r| r.pop())
        {
            return Output::text_as(text, "sql");
        }
    }
    Output::Table(table)
}

/// A server error like psql shows it: severity, SQLSTATE, message, the line
/// it points at with a caret, then detail, hint and context.
pub fn db_message(db: &DbError, statement: &str) -> String {
    let mut out = format!("{} {}: {}", db.severity(), db.code().code(), db.message());
    if let Some(ErrorPosition::Original(pos)) = db.position() {
        out.push_str(&pointer(statement, *pos as usize));
    }
    for (label, value) in [("DETAIL", db.detail()), ("HINT", db.hint()), ("CONTEXT", db.where_())] {
        if let Some(v) = value {
            out.push_str(&format!("\n{label}: {v}"));
        }
    }
    out
}

/// `\nLINE 2: from nope\n             ^` for 1-based character `pos`.
fn pointer(statement: &str, pos: usize) -> String {
    let before: String = statement.chars().take(pos.saturating_sub(1)).collect();
    let line_no = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let col = before[line_start..].chars().count();
    let line = statement[line_start..].lines().next().unwrap_or("");
    let prefix = format!("LINE {line_no}: ");
    format!("\n{prefix}{line}\n{}^", " ".repeat(prefix.chars().count() + col))
}

/// A notice: `NOTICE: message`, with its detail and hint.
pub fn notice(db: &DbError) -> String {
    let mut out = format!("{}: {}", db.severity(), db.message());
    for (label, value) in [("DETAIL", db.detail()), ("HINT", db.hint())] {
        if let Some(v) = value {
            out.push_str(&format!("\n{label}: {v}"));
        }
    }
    out
}

/// An error and its causes, on one line (`error connecting to server:
/// Connection refused`).
pub fn message(e: &tokio_postgres::Error) -> String {
    if let Some(db) = e.as_db_error() {
        return format!("{} {}: {}", db.severity(), db.code().code(), db.message());
    }
    let mut out = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        out.push_str(&format!(": {s}"));
        source = s.source();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointers() {
        assert_eq!(pointer("select * from nope", 15), "\nLINE 1: select * from nope\n                      ^");
        assert_eq!(pointer("select *\nfrom nope", 15), "\nLINE 2: from nope\n             ^");
    }

    #[test]
    fn text_results() {
        let mut plan = Table::new([Column::typed("QUERY PLAN", "text")]);
        plan.push_row(["Seq Scan on t", "  Filter: x"]);
        plan.rows = vec![vec!["Seq Scan on t".into()], vec!["  Filter: x".into()]];
        assert_eq!(shown(plan), Output::text("Seq Scan on t\n  Filter: x"));
        let mut ddl = Table::new([Column::typed("ddl", "text")]);
        ddl.push_row(["CREATE TABLE t ();"]);
        assert_eq!(shown(ddl), Output::text_as("CREATE TABLE t ();", "sql"));
        let other = Table::new(["a"]);
        assert_eq!(shown(other.clone()), Output::Table(other));
    }
}
