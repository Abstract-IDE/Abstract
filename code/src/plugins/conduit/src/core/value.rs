//! One cell of a result, a message's key or payload.

use std::fmt::{self, Write as _};

/// A value as the server returned it, typed enough to render and export.
///
/// Dates, times, UUIDs, intervals and other server-specific types are
/// [`Value::Text`] in the server's own format; exact numerics (`NUMERIC`,
/// `DECIMAL`) are [`Value::Decimal`] so no precision is lost.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    /// An exact number, as text (`"12.3400"`).
    Decimal(String),
    Text(String),
    /// Binary data (shown as text when it is UTF-8, hex otherwise).
    Bytes(Vec<u8>),
    /// A JSON document (JSON columns, MongoDB documents, Elasticsearch hits).
    Json(serde_json::Value),
    /// An array (Postgres arrays, Redis lists).
    Array(Vec<Value>),
    /// Ordered key-value pairs (Redis hashes, Cassandra maps).
    Map(Vec<(Value, Value)>),
}

/// How many bytes of binary data a cell shows before it is cut.
const CELL_BYTES: usize = 64;

impl Value {
    /// Text from anything printable.
    pub fn text(s: impl Into<String>) -> Self {
        Self::Text(s.into())
    }

    /// Bytes as text when they are UTF-8, [`Value::Bytes`] otherwise.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        match String::from_utf8(bytes) {
            Ok(s) => Self::Text(s),
            Err(e) => Self::Bytes(e.into_bytes()),
        }
    }

    /// Whether this is [`Value::Null`].
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Whether this is a number (right-aligned in tables).
    pub fn is_numeric(&self) -> bool {
        matches!(self, Self::Int(_) | Self::UInt(_) | Self::Float(_) | Self::Decimal(_))
    }

    /// One line for a table cell: newlines and tabs escaped, JSON compact,
    /// long binary data cut. `NULL` for null.
    pub fn cell(&self) -> String {
        let mut out = String::new();
        self.write_cell(&mut out);
        out
    }

    fn write_cell(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("NULL"),
            Self::Text(s) => escape_into(s, out),
            Self::Bytes(b) => {
                out.push_str("\\x");
                for byte in b.iter().take(CELL_BYTES) {
                    let _ = write!(out, "{byte:02x}");
                }
                if b.len() > CELL_BYTES {
                    let _ = write!(out, "… ({} bytes)", b.len());
                }
            },
            Self::Json(j) => escape_into(&j.to_string(), out),
            Self::Array(items) => {
                out.push('[');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    v.write_cell(out);
                }
                out.push(']');
            },
            Self::Map(pairs) => {
                out.push('{');
                for (i, (k, v)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    k.write_cell(out);
                    out.push_str(": ");
                    v.write_cell(out);
                }
                out.push('}');
            },
            other => {
                let _ = write!(out, "{other}");
            },
        }
    }

    /// The whole value, for viewing on its own: JSON pretty-printed, text as
    /// is, binary as a hex dump when it is not UTF-8.
    pub fn full(&self) -> String {
        match self {
            Self::Json(j) => serde_json::to_string_pretty(j).unwrap_or_else(|_| j.to_string()),
            Self::Text(s) => s.clone(),
            Self::Bytes(b) => hex_dump(b),
            Self::Array(_) | Self::Map(_) => serde_json::to_string_pretty(&self.to_json()).unwrap_or_default(),
            other => other.to_string(),
        }
    }

    /// The value as JSON (for exporting results). Bytes become a hex string.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as J;
        match self {
            Self::Null => J::Null,
            Self::Bool(b) => J::Bool(*b),
            Self::Int(n) => J::from(*n),
            Self::UInt(n) => J::from(*n),
            Self::Float(f) => serde_json::Number::from_f64(*f).map_or_else(|| J::String(f.to_string()), J::Number),
            Self::Decimal(s) | Self::Text(s) => J::String(s.clone()),
            Self::Bytes(b) => J::String(b.iter().fold(String::from("\\x"), |mut s, byte| {
                let _ = write!(s, "{byte:02x}");
                s
            })),
            Self::Json(j) => j.clone(),
            Self::Array(items) => J::Array(items.iter().map(Value::to_json).collect()),
            Self::Map(pairs) => J::Object(
                pairs
                    .iter()
                    .map(|(k, v)| {
                        let key = match k {
                            Self::Text(s) => s.clone(),
                            other => other.cell(),
                        };
                        (key, v.to_json())
                    })
                    .collect(),
            ),
        }
    }

    /// A JSON value, kept as JSON for objects and arrays, mapped to the
    /// matching scalar otherwise.
    pub fn from_json(j: serde_json::Value) -> Self {
        use serde_json::Value as J;
        match j {
            J::Null => Self::Null,
            J::Bool(b) => Self::Bool(b),
            J::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Self::Int(i)
                } else if let Some(u) = n.as_u64() {
                    Self::UInt(u)
                } else {
                    Self::Float(n.as_f64().unwrap_or(f64::NAN))
                }
            },
            J::String(s) => Self::Text(s),
            other => Self::Json(other),
        }
    }
}

impl fmt::Display for Value {
    /// The value as plain text, unescaped (what [`Value::full`] shows,
    /// with JSON compact).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("NULL"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Int(n) => write!(f, "{n}"),
            Self::UInt(n) => write!(f, "{n}"),
            Self::Float(n) => write!(f, "{n}"),
            Self::Decimal(s) | Self::Text(s) => f.write_str(s),
            Self::Json(j) => write!(f, "{j}"),
            Self::Bytes(_) | Self::Array(_) | Self::Map(_) => f.write_str(&self.cell()),
        }
    }
}

macro_rules! from_int {
    ($($t:ty => $v:ident),*) => {$(
        impl From<$t> for Value {
            fn from(n: $t) -> Self {
                Self::$v(n.into())
            }
        }
    )*};
}
from_int!(i8 => Int, i16 => Int, i32 => Int, i64 => Int, u8 => UInt, u16 => UInt, u32 => UInt, u64 => UInt);

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Self::Bool(b)
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Self {
        Self::Float(n)
    }
}

impl From<f32> for Value {
    fn from(n: f32) -> Self {
        Self::Float(n.into())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Self::Text(s)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Self::Text(s.to_owned())
    }
}

impl From<Vec<u8>> for Value {
    fn from(b: Vec<u8>) -> Self {
        Self::Bytes(b)
    }
}

impl From<serde_json::Value> for Value {
    fn from(j: serde_json::Value) -> Self {
        Self::Json(j)
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        v.map_or(Self::Null, Into::into)
    }
}

/// `s` on one line: newline, carriage return and tab as `\n`, `\r`, `\t`.
fn escape_into(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            },
            c => out.push(c),
        }
    }
}

/// `xxd`-style: offset, 16 bytes in hex, then the printable ones.
fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, chunk) in bytes.chunks(16).enumerate() {
        let _ = write!(out, "{:08x}: ", i * 16);
        for j in 0..16 {
            match chunk.get(j) {
                Some(b) => {
                    let _ = write!(out, "{b:02x}");
                },
                None => out.push_str("  "),
            }
            if j % 2 == 1 {
                out.push(' ');
            }
        }
        out.push(' ');
        out.extend(chunk.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_one_line() {
        assert_eq!(Value::text("a\nb\tc").cell(), "a\\nb\\tc");
        assert_eq!(Value::Null.cell(), "NULL");
        assert_eq!(Value::Bytes(vec![0, 255]).cell(), "\\x00ff");
        assert_eq!(Value::Array(vec![1i64.into(), Value::Null]).cell(), "[1, NULL]");
        assert_eq!(Value::Map(vec![("k".into(), 2i64.into())]).cell(), "{k: 2}");
    }

    #[test]
    fn utf8_bytes_become_text() {
        assert_eq!(Value::from_bytes(b"hi".to_vec()), Value::text("hi"));
        assert_eq!(Value::from_bytes(vec![0xff]), Value::Bytes(vec![0xff]));
    }

    #[test]
    fn json_roundtrip() {
        let j = serde_json::json!({"a": [1, 2], "b": null});
        assert_eq!(Value::from_json(j.clone()), Value::Json(j.clone()));
        assert_eq!(Value::from_json(serde_json::json!(3)), Value::Int(3));
        assert_eq!(Value::Map(vec![("a".into(), true.into())]).to_json(), serde_json::json!({"a": true}));
    }
}
