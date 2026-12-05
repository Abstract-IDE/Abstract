//! Values in Postgres's text format, typed by their column's type.

use crate::core::Value;
use tokio_postgres::types::{Kind, Type};

/// A column type's name: `int4`, `varchar`, `int4[]`, `mood` (an enum).
pub fn type_name(ty: &Type) -> String {
    match ty.kind() {
        Kind::Array(elem) => format!("{}[]", type_name(elem)),
        _ => ty.name().to_owned(),
    }
}

/// The value of a cell whose text is `text` (`None` for NULL) in a column
/// of type `ty`. Numbers, booleans, `bytea`, JSON and arrays are parsed;
/// everything else stays in the server's format. Text that doesn't parse as
/// its type stays text: never a panic.
pub fn value(text: Option<&str>, ty: &Type) -> Value {
    let Some(text) = text else { return Value::Null };
    match ty.kind() {
        Kind::Domain(base) => return value(Some(text), base),
        Kind::Array(elem) => {
            // Box arrays separate their elements with `;`.
            let delim = if *elem == Type::BOX { ';' } else { ',' };
            return parse_array(text, delim).map_or_else(|| Value::text(text), |a| array_value(a, elem));
        },
        _ => {},
    }
    let parsed = match *ty {
        Type::BOOL => match text {
            "t" => Some(Value::Bool(true)),
            "f" => Some(Value::Bool(false)),
            _ => None,
        },
        Type::INT2 | Type::INT4 | Type::INT8 | Type::OID | Type::XID | Type::CID => text.parse().ok().map(Value::Int),
        Type::FLOAT4 | Type::FLOAT8 => text.parse().ok().map(Value::Float),
        Type::NUMERIC => Some(Value::Decimal(text.to_owned())),
        Type::BYTEA => bytea(text).map(Value::Bytes),
        Type::JSON | Type::JSONB => serde_json::from_str(text).ok().map(Value::Json),
        _ => None,
    };
    parsed.unwrap_or_else(|| Value::text(text))
}

/// A parsed array literal: nested for multi-dimensional arrays.
#[derive(Debug, PartialEq)]
enum Array {
    Items(Vec<Array>),
    /// An element: its text, `None` for NULL.
    Elem(Option<String>),
}

fn array_value(a: Array, elem: &Type) -> Value {
    match a {
        Array::Items(items) => Value::Array(items.into_iter().map(|i| array_value(i, elem)).collect()),
        Array::Elem(text) => value(text.as_deref(), elem),
    }
}

/// Parse an array literal: `{1,2,NULL}`, `{{"a b","c\"d"},{e,f}}`,
/// `[0:1]={x,y}` (bounds dropped).
fn parse_array(text: &str, delim: char) -> Option<Array> {
    let body = match text.find("={") {
        Some(i) if text.starts_with('[') => &text[i + 1..],
        _ => text,
    };
    let chars: Vec<char> = body.chars().collect();
    let mut pos = 0;
    let out = parse_items(&chars, &mut pos, delim)?;
    (pos == chars.len()).then_some(out)
}

fn parse_items(c: &[char], pos: &mut usize, delim: char) -> Option<Array> {
    if c.get(*pos) != Some(&'{') {
        return None;
    }
    *pos += 1;
    let mut items = Vec::new();
    if c.get(*pos) == Some(&'}') {
        *pos += 1;
        return Some(Array::Items(items));
    }
    loop {
        match c.get(*pos)? {
            '{' => items.push(parse_items(c, pos, delim)?),
            '"' => {
                *pos += 1;
                let mut s = String::new();
                loop {
                    match c.get(*pos)? {
                        '"' => break,
                        '\\' => {
                            *pos += 1;
                            s.push(*c.get(*pos)?);
                        },
                        ch => s.push(*ch),
                    }
                    *pos += 1;
                }
                *pos += 1;
                items.push(Array::Elem(Some(s)));
            },
            _ => {
                let start = *pos;
                while c.get(*pos).is_some_and(|ch| *ch != delim && *ch != '}') {
                    *pos += 1;
                }
                let s: String = c[start..*pos].iter().collect();
                let s = s.trim();
                items.push(Array::Elem((!s.eq_ignore_ascii_case("NULL")).then(|| s.to_owned())));
            },
        }
        match c.get(*pos)? {
            '}' => {
                *pos += 1;
                return Some(Array::Items(items));
            },
            ch if *ch == delim => *pos += 1,
            _ => return None,
        }
    }
}

/// `bytea` text: hex (`\x0aff`, the default output) or escape format
/// (`a\000\\`).
fn bytea(text: &str) -> Option<Vec<u8>> {
    if let Some(hex) = text.strip_prefix("\\x") {
        if hex.len() % 2 != 0 {
            return None;
        }
        return (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect();
    }
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
        } else if b.get(i + 1) == Some(&b'\\') {
            out.push(b'\\');
            i += 2;
        } else {
            out.push(u8::from_str_radix(std::str::from_utf8(b.get(i + 1..i + 4)?).ok()?, 8).ok()?);
            i += 4;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalars() {
        assert_eq!(value(None, &Type::INT4), Value::Null);
        assert_eq!(value(Some("t"), &Type::BOOL), Value::Bool(true));
        assert_eq!(value(Some("-42"), &Type::INT8), Value::Int(-42));
        assert_eq!(value(Some("1.5"), &Type::FLOAT8), Value::Float(1.5));
        assert_eq!(value(Some("Infinity"), &Type::FLOAT8), Value::Float(f64::INFINITY));
        assert!(matches!(value(Some("NaN"), &Type::FLOAT4), Value::Float(f) if f.is_nan()));
        assert_eq!(value(Some("12.3400"), &Type::NUMERIC), Value::Decimal("12.3400".into()));
        assert_eq!(value(Some("\\x00ff"), &Type::BYTEA), Value::Bytes(vec![0, 255]));
        assert_eq!(value(Some("a\\000\\\\"), &Type::BYTEA), Value::Bytes(vec![b'a', 0, b'\\']));
        assert_eq!(value(Some("{\"a\": 1}"), &Type::JSONB), Value::Json(serde_json::json!({"a": 1})));
        assert_eq!(value(Some("2024-01-02"), &Type::DATE), Value::text("2024-01-02"));
        assert_eq!(value(Some("1 day 02:00:00"), &Type::INTERVAL), Value::text("1 day 02:00:00"));
        // Not what the type says: kept as text.
        assert_eq!(value(Some("x"), &Type::INT4), Value::text("x"));
    }

    #[test]
    fn arrays() {
        assert_eq!(
            value(Some("{1,NULL,3}"), &Type::INT4_ARRAY),
            Value::Array(vec![Value::Int(1), Value::Null, Value::Int(3)])
        );
        assert_eq!(
            value(Some(r#"{"a b","c\"d",NULL,"NULL"}"#), &Type::TEXT_ARRAY),
            Value::Array(vec![Value::text("a b"), Value::text("c\"d"), Value::Null, Value::text("NULL")])
        );
        assert_eq!(
            value(Some("{{1,2},{3,4}}"), &Type::INT8_ARRAY),
            Value::Array(vec![
                Value::Array(vec![Value::Int(1), Value::Int(2)]),
                Value::Array(vec![Value::Int(3), Value::Int(4)])
            ])
        );
        assert_eq!(value(Some("[0:1]={t,f}"), &Type::BOOL_ARRAY), Value::Array(vec![true.into(), false.into()]));
        assert_eq!(value(Some("{}"), &Type::TEXT_ARRAY), Value::Array(vec![]));
        assert_eq!(value(Some("{1,2"), &Type::INT4_ARRAY), Value::text("{1,2"));
        assert_eq!(type_name(&Type::INT4_ARRAY), "int4[]");
    }
}
