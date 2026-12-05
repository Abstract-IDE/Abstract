//! ClickHouse's JSON cells as Conduit's values, read by the column's type.
//!
//! Requests ask for 64-bit integers and decimals as JSON strings, so nothing
//! is rounded through a float on the way.

use serde_json::Value as J;

use crate::core::Value;

/// A cell of a column typed `ty` (`"Nullable(UInt64)"`, `"Array(String)"`).
pub fn value(ty: &str, v: J) -> Value {
    if v.is_null() {
        return Value::Null;
    }
    let ty = base(ty);
    if let Some(inner) = wrapped(ty, "Array") {
        return match v {
            J::Array(items) => Value::Array(items.into_iter().map(|i| value(inner, i)).collect()),
            other => Value::from_json(other),
        };
    }
    if let Some(args) = wrapped(ty, "Map") {
        let value_ty = split_args(args).get(1).copied().unwrap_or("");
        return match v {
            J::Object(pairs) => {
                Value::Map(pairs.into_iter().map(|(k, v)| (Value::Text(k), value(value_ty, v))).collect())
            },
            other => Value::from_json(other),
        };
    }
    if let Some(args) = wrapped(ty, "Tuple") {
        let types: Vec<&str> = split_args(args).into_iter().map(element_type).collect();
        return match v {
            J::Array(items) => Value::Array(
                items.into_iter().enumerate().map(|(i, v)| value(types.get(i).copied().unwrap_or(""), v)).collect(),
            ),
            // Named tuples may come as objects.
            other => Value::from_json(other),
        };
    }
    let name = ty.split('(').next().unwrap_or(ty);
    match name {
        "Int8" | "Int16" | "Int32" | "Int64" => int(v, Value::Int),
        "UInt8" | "UInt16" | "UInt32" | "UInt64" => int(v, Value::UInt),
        "Int128" | "Int256" | "UInt128" | "UInt256" | "Decimal" | "Decimal32" | "Decimal64" | "Decimal128"
        | "Decimal256" => match v {
            J::String(s) => Value::Decimal(s),
            J::Number(n) => Value::Decimal(n.to_string()),
            other => Value::from_json(other),
        },
        "Float32" | "Float64" | "BFloat16" => match v {
            J::Number(n) => n.as_f64().map_or(Value::Null, Value::Float),
            J::String(s) => s.parse().map_or(Value::Text(s), Value::Float),
            other => Value::from_json(other),
        },
        "Bool" => match v {
            J::Bool(b) => Value::Bool(b),
            J::Number(n) => Value::Bool(n.as_u64() != Some(0)),
            other => Value::from_json(other),
        },
        "JSON" | "Object" | "Dynamic" | "Variant" => Value::from_json(v),
        // Strings, dates, enums, UUIDs, IPs… as the server writes them.
        _ => match v {
            J::String(s) => Value::Text(s),
            other => Value::from_json(other),
        },
    }
}

/// An integer cell (a JSON number, or a string for 64-bit ones).
fn int<T: std::str::FromStr>(v: J, make: fn(T) -> Value) -> Value {
    match v {
        J::String(s) => s.parse().map_or(Value::Text(s), make),
        J::Number(n) => n.to_string().parse().map_or_else(|_| Value::from_json(J::Number(n)), make),
        other => Value::from_json(other),
    }
}

/// `ty` without the `Nullable(…)` and `LowCardinality(…)` around it.
fn base(mut ty: &str) -> &str {
    ty = ty.trim();
    loop {
        match wrapped(ty, "Nullable").or_else(|| wrapped(ty, "LowCardinality")) {
            Some(inner) => ty = inner.trim(),
            None => return ty,
        }
    }
}

/// What is inside `name(…)`, if `ty` is that.
fn wrapped<'a>(ty: &'a str, name: &str) -> Option<&'a str> {
    ty.strip_prefix(name)?.strip_prefix('(')?.strip_suffix(')')
}

/// Top-level comma-separated arguments (`"String, Array(Int8)"`).
fn split_args(args: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start, mut quoted) = (0i32, 0, false);
    for (i, c) in args.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth -= 1,
            ',' if !quoted && depth == 0 => {
                out.push(args[start..i].trim());
                start = i + 1;
            },
            _ => {},
        }
    }
    out.push(args[start..].trim());
    out
}

/// A tuple element's type, without its name (`"a String"` → `"String"`).
fn element_type(arg: &str) -> &str {
    match arg.split_once(' ') {
        Some((first, rest)) if !first.contains('(') => rest.trim(),
        _ => arg,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn integers() {
        assert_eq!(value("UInt64", json!("18446744073709551615")), Value::UInt(u64::MAX));
        assert_eq!(value("Int64", json!("-5")), Value::Int(-5));
        assert_eq!(value("Int32", json!(7)), Value::Int(7));
        assert_eq!(value("Nullable(UInt8)", json!(null)), Value::Null);
        assert_eq!(
            value("Int256", json!("123456789012345678901234567890")),
            Value::Decimal("123456789012345678901234567890".into())
        );
    }

    #[test]
    fn decimals_floats_bools() {
        assert_eq!(value("Decimal(10, 4)", json!("12.3400")), Value::Decimal("12.3400".into()));
        assert_eq!(value("Float64", json!(1.5)), Value::Float(1.5));
        assert_eq!(value("Float32", json!("inf")), Value::Float(f64::INFINITY));
        assert_eq!(value("Bool", json!(true)), Value::Bool(true));
    }

    #[test]
    fn text_like() {
        assert_eq!(value("LowCardinality(Nullable(String))", json!("x")), Value::text("x"));
        assert_eq!(
            value("DateTime64(3, 'UTC')", json!("2024-01-02 03:04:05.123")),
            Value::text("2024-01-02 03:04:05.123")
        );
        assert_eq!(value("Enum8('a' = 1, 'b' = 2)", json!("a")), Value::text("a"));
        assert_eq!(
            value("UUID", json!("61f0c404-5cb3-11e7-907b-a6006ad3dba0")),
            Value::text("61f0c404-5cb3-11e7-907b-a6006ad3dba0")
        );
    }

    #[test]
    fn nested() {
        assert_eq!(value("Array(UInt64)", json!(["1", "2"])), Value::Array(vec![Value::UInt(1), Value::UInt(2)]));
        assert_eq!(value("Map(String, Int64)", json!({"a": "3"})), Value::Map(vec![(Value::text("a"), Value::Int(3))]));
        assert_eq!(
            value("Tuple(a String, b Decimal(5, 2))", json!(["x", "1.50"])),
            Value::Array(vec![Value::text("x"), Value::Decimal("1.50".into())])
        );
        assert_eq!(value("JSON", json!({"k": [1]})), Value::Json(json!({"k": [1]})));
        // Unknown types never panic.
        assert_eq!(value("Weird(", json!([1])), Value::Json(json!([1])));
    }

    #[test]
    fn arguments() {
        assert_eq!(
            split_args("String, Array(Tuple(Int8, String)), Enum8('a,b' = 1)"),
            vec!["String", "Array(Tuple(Int8, String))", "Enum8('a,b' = 1)"]
        );
        assert_eq!(element_type("a String"), "String");
        assert_eq!(element_type("Array(Int8)"), "Array(Int8)");
    }
}
