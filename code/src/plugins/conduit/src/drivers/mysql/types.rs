//! Column types and values, from the server's to Conduit's.

use mysql_async::{
    Column, Value as My,
    consts::{ColumnFlags, ColumnType},
};

use crate::core::Value;

/// The `binary` character set: a string column holding bytes.
const BINARY_CHARSET: u16 = 63;

/// The SQL name of a result column's type (`"INT UNSIGNED"`, `"VARCHAR"`).
pub fn type_name(col: &Column) -> String {
    use ColumnType::*;
    let flags = col.flags();
    let binary = col.character_set() == BINARY_CHARSET;
    let name = match col.column_type() {
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => "DECIMAL",
        MYSQL_TYPE_TINY => "TINYINT",
        MYSQL_TYPE_SHORT => "SMALLINT",
        MYSQL_TYPE_INT24 => "MEDIUMINT",
        MYSQL_TYPE_LONG => "INT",
        MYSQL_TYPE_LONGLONG => "BIGINT",
        MYSQL_TYPE_FLOAT => "FLOAT",
        MYSQL_TYPE_DOUBLE => "DOUBLE",
        MYSQL_TYPE_NULL => "NULL",
        MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => "TIMESTAMP",
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => "DATE",
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => "TIME",
        MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 => "DATETIME",
        MYSQL_TYPE_YEAR => "YEAR",
        MYSQL_TYPE_BIT => "BIT",
        MYSQL_TYPE_JSON => "JSON",
        MYSQL_TYPE_VECTOR => "VECTOR",
        MYSQL_TYPE_GEOMETRY => "GEOMETRY",
        MYSQL_TYPE_ENUM => "ENUM",
        MYSQL_TYPE_SET => "SET",
        _ if flags.contains(ColumnFlags::ENUM_FLAG) => "ENUM",
        _ if flags.contains(ColumnFlags::SET_FLAG) => "SET",
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING => {
            if binary {
                "VARBINARY"
            } else {
                "VARCHAR"
            }
        },
        MYSQL_TYPE_STRING => {
            if binary {
                "BINARY"
            } else {
                "CHAR"
            }
        },
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB | MYSQL_TYPE_BLOB => {
            if binary {
                "BLOB"
            } else {
                "TEXT"
            }
        },
        _ => "UNKNOWN",
    };
    if col.column_type().is_numeric_type() && flags.contains(ColumnFlags::UNSIGNED_FLAG) {
        format!("{name} UNSIGNED")
    } else {
        name.to_owned()
    }
}

/// A cell of `col` as Conduit's value. The text protocol sends every value
/// as text (bytes for binary columns); this reads it by the column's type.
pub fn value(col: &Column, v: My) -> Value {
    use ColumnType::*;
    let ty = col.column_type();
    let bytes = match v {
        My::NULL => return Value::Null,
        My::Bytes(b) => b,
        My::Int(n) => return Value::Int(n),
        My::UInt(n) => return Value::UInt(n),
        My::Float(f) => return Value::Float(f.into()),
        My::Double(f) => return Value::Float(f),
        My::Date(y, mo, d, h, mi, s, us) => return Value::Text(date(ty, y, mo, d, h, mi, s, us)),
        My::Time(neg, days, h, mi, s, us) => return Value::Text(time(neg, days, h, mi, s, us)),
    };
    let text = || String::from_utf8_lossy(&bytes).into_owned();
    match ty {
        MYSQL_TYPE_TINY | MYSQL_TYPE_SHORT | MYSQL_TYPE_INT24 | MYSQL_TYPE_LONG | MYSQL_TYPE_LONGLONG
        | MYSQL_TYPE_YEAR => {
            let s = text();
            if col.flags().contains(ColumnFlags::UNSIGNED_FLAG) {
                s.parse().map_or(Value::Text(s), Value::UInt)
            } else {
                s.parse().map_or(Value::Text(s), Value::Int)
            }
        },
        MYSQL_TYPE_FLOAT | MYSQL_TYPE_DOUBLE => {
            let s = text();
            s.parse().map_or(Value::Text(s), Value::Float)
        },
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => Value::Decimal(text()),
        MYSQL_TYPE_BIT => bit(col, &bytes),
        MYSQL_TYPE_JSON => serde_json::from_slice(&bytes).map_or_else(|_| Value::from_bytes(bytes), Value::Json),
        MYSQL_TYPE_GEOMETRY | MYSQL_TYPE_VECTOR => Value::Bytes(bytes),
        MYSQL_TYPE_VARCHAR
        | MYSQL_TYPE_VAR_STRING
        | MYSQL_TYPE_STRING
        | MYSQL_TYPE_TINY_BLOB
        | MYSQL_TYPE_MEDIUM_BLOB
        | MYSQL_TYPE_LONG_BLOB
        | MYSQL_TYPE_BLOB
            if col.character_set() == BINARY_CHARSET =>
        {
            Value::Bytes(bytes)
        },
        // Dates and times come in the server's standard text format.
        _ => Value::from_bytes(bytes),
    }
}

/// `BIT(1)` as a boolean, wider ones as an unsigned number (big-endian).
fn bit(col: &Column, bytes: &[u8]) -> Value {
    let n = bytes.iter().take(8).fold(0u64, |n, &b| (n << 8) | u64::from(b));
    if col.column_length() == 1 { Value::Bool(n != 0) } else { Value::UInt(n) }
}

/// A binary-protocol date (`DATE`, `DATETIME`, `TIMESTAMP`) as text.
#[allow(clippy::too_many_arguments)]
fn date(ty: ColumnType, y: u16, mo: u8, d: u8, h: u8, mi: u8, s: u8, us: u32) -> String {
    let day = format!("{y:04}-{mo:02}-{d:02}");
    if matches!(ty, ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE) {
        return day;
    }
    let mut out = format!("{day} {h:02}:{mi:02}:{s:02}");
    if us > 0 {
        out.push_str(&format!(".{us:06}"));
    }
    out
}

/// A binary-protocol `TIME` as text (`-838:59:59`).
fn time(neg: bool, days: u32, h: u8, mi: u8, s: u8, us: u32) -> String {
    let hours = u64::from(days) * 24 + u64::from(h);
    let mut out = format!("{}{hours:02}:{mi:02}:{s:02}", if neg { "-" } else { "" });
    if us > 0 {
        out.push_str(&format!(".{us:06}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(ty: ColumnType) -> Column {
        Column::new(ty).with_character_set(33)
    }

    fn bytes(s: &str) -> My {
        My::Bytes(s.as_bytes().to_vec())
    }

    #[test]
    fn names() {
        assert_eq!(type_name(&col(ColumnType::MYSQL_TYPE_LONG)), "INT");
        let unsigned = col(ColumnType::MYSQL_TYPE_LONGLONG).with_flags(ColumnFlags::UNSIGNED_FLAG);
        assert_eq!(type_name(&unsigned), "BIGINT UNSIGNED");
        assert_eq!(type_name(&col(ColumnType::MYSQL_TYPE_VAR_STRING)), "VARCHAR");
        let bin = Column::new(ColumnType::MYSQL_TYPE_BLOB).with_character_set(BINARY_CHARSET);
        assert_eq!(type_name(&bin), "BLOB");
        assert_eq!(type_name(&col(ColumnType::MYSQL_TYPE_BLOB)), "TEXT");
        let e = col(ColumnType::MYSQL_TYPE_STRING).with_flags(ColumnFlags::ENUM_FLAG);
        assert_eq!(type_name(&e), "ENUM");
        assert_eq!(type_name(&col(ColumnType::MYSQL_TYPE_UNKNOWN)), "UNKNOWN");
    }

    #[test]
    fn numbers() {
        assert_eq!(value(&col(ColumnType::MYSQL_TYPE_LONG), bytes("-42")), Value::Int(-42));
        let u = col(ColumnType::MYSQL_TYPE_LONGLONG).with_flags(ColumnFlags::UNSIGNED_FLAG);
        assert_eq!(value(&u, bytes("18446744073709551615")), Value::UInt(u64::MAX));
        assert_eq!(value(&col(ColumnType::MYSQL_TYPE_DOUBLE), bytes("1.5")), Value::Float(1.5));
        assert_eq!(value(&col(ColumnType::MYSQL_TYPE_NEWDECIMAL), bytes("12.3400")), Value::Decimal("12.3400".into()));
        assert_eq!(value(&col(ColumnType::MYSQL_TYPE_YEAR), bytes("2024")), Value::Int(2024));
        // Never panics on odd text.
        assert_eq!(value(&col(ColumnType::MYSQL_TYPE_LONG), bytes("x")), Value::text("x"));
    }

    #[test]
    fn bits_and_bools() {
        let b1 = col(ColumnType::MYSQL_TYPE_BIT).with_column_length(1);
        assert_eq!(value(&b1, My::Bytes(vec![1])), Value::Bool(true));
        let b16 = col(ColumnType::MYSQL_TYPE_BIT).with_column_length(16);
        assert_eq!(value(&b16, My::Bytes(vec![1, 2])), Value::UInt(258));
    }

    #[test]
    fn text_binary_json() {
        assert_eq!(value(&col(ColumnType::MYSQL_TYPE_VAR_STRING), bytes("hé")), Value::text("hé"));
        let bin = Column::new(ColumnType::MYSQL_TYPE_STRING).with_character_set(BINARY_CHARSET);
        assert_eq!(value(&bin, My::Bytes(vec![0, 1])), Value::Bytes(vec![0, 1]));
        assert_eq!(
            value(&col(ColumnType::MYSQL_TYPE_JSON), bytes(r#"{"a":1}"#)),
            Value::Json(serde_json::json!({"a": 1}))
        );
        assert_eq!(value(&col(ColumnType::MYSQL_TYPE_JSON), bytes("{bad")), Value::text("{bad"));
        assert_eq!(
            value(&col(ColumnType::MYSQL_TYPE_DATETIME), bytes("2024-01-02 03:04:05")),
            Value::text("2024-01-02 03:04:05")
        );
        assert_eq!(value(&col(ColumnType::MYSQL_TYPE_LONG), My::NULL), Value::Null);
    }

    #[test]
    fn binary_protocol_dates() {
        let d = value(&col(ColumnType::MYSQL_TYPE_DATE), My::Date(2024, 1, 2, 0, 0, 0, 0));
        assert_eq!(d, Value::text("2024-01-02"));
        let dt = value(&col(ColumnType::MYSQL_TYPE_DATETIME), My::Date(2024, 1, 2, 3, 4, 5, 6));
        assert_eq!(dt, Value::text("2024-01-02 03:04:05.000006"));
        let t = value(&col(ColumnType::MYSQL_TYPE_TIME), My::Time(true, 1, 2, 3, 4, 0));
        assert_eq!(t, Value::text("-26:03:04"));
    }
}
