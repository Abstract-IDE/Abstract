//! The last run's tables as CSV or JSON, in a new buffer.

use crate::core::Table;
use wl_nvim::{Buffer, vimscript};
use wp_ui::Result;

use crate::results;
use crate::state::invalid;

/// What to export to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
}

impl Format {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// Open the last run's tables, as `format`, in a new split.
pub fn open(format: Format) -> Result<()> {
    open_tables(format, &results::last_tables())
}

/// Open `tables`, as `format`, in a new split.
pub fn open_tables(format: Format, tables: &[Table]) -> Result<()> {
    if tables.is_empty() {
        return Err(invalid("no rows to export"));
    }
    let text = match format {
        Format::Csv => tables.iter().map(csv).collect::<Vec<_>>().join("\n"),
        Format::Json => {
            let all: Vec<serde_json::Value> = tables.iter().map(json).collect();
            let value = if all.len() == 1 { all.into_iter().next().unwrap_or_default() } else { all.into() };
            serde_json::to_string_pretty(&value).unwrap_or_default()
        },
    };
    vimscript::command("botright new")?;
    let buf = Buffer::current();
    buf.set_option("buftype", "nofile")?;
    buf.set_option("bufhidden", "wipe")?;
    let lines: Vec<&str> = text.lines().collect();
    buf.set_lines(.., lines)?;
    buf.set_option("filetype", if format == Format::Csv { "csv" } else { "json" })?;
    Ok(())
}

/// RFC 4180: a header row, then the rows; fields with `,` `"` or line
/// breaks quoted.
pub fn csv(t: &Table) -> String {
    let field = |s: String| {
        if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
    };
    let mut out = t.columns.iter().map(|c| field(c.name.clone())).collect::<Vec<_>>().join(",");
    out.push('\n');
    for row in &t.rows {
        let cells: Vec<String> = row
            .iter()
            .map(|v| match v {
                crate::core::Value::Null => String::new(),
                v => field(v.to_string()),
            })
            .collect();
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

/// An array of objects, one per row.
pub fn json(t: &Table) -> serde_json::Value {
    t.rows
        .iter()
        .map(|row| {
            let obj: serde_json::Map<String, serde_json::Value> =
                t.columns.iter().zip(row).map(|(c, v)| (c.name.clone(), v.to_json())).collect();
            serde_json::Value::Object(obj)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::core::Value;

    use super::*;

    #[test]
    fn csv_quotes() {
        let mut t = Table::new(["a", "b"]);
        t.push(vec![Value::text("x,y"), Value::Null]);
        t.push(vec![Value::text("say \"hi\""), Value::Int(2)]);
        assert_eq!(csv(&t), "a,b\n\"x,y\",\n\"say \"\"hi\"\"\",2\n");
        assert_eq!(json(&t)[1]["b"], serde_json::json!(2));
    }
}
