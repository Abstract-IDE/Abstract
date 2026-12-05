//! BSON as Conduit shows it: cells ([`cell`]), relaxed Extended JSON
//! ([`to_json`], [`pretty`]) and tables of documents ([`docs_table`]).

use crate::core::{Table, Value};
use mongodb::bson::{Binary, Bson, Document, spec::BinarySubtype};
use serde_json::{Value as Json, json};

/// One BSON value as a table cell: ObjectIds as hex, dates as ISO-8601,
/// UUIDs as text, nested documents and arrays as JSON.
pub(crate) fn cell(b: &Bson) -> Value {
    match b {
        Bson::Double(n) => Value::Float(*n),
        Bson::String(s) | Bson::Symbol(s) | Bson::JavaScriptCode(s) => Value::Text(s.clone()),
        Bson::Document(_) | Bson::Array(_) | Bson::JavaScriptCodeWithScope(_) | Bson::DbPointer(_) => {
            Value::Json(to_json(b))
        },
        Bson::Boolean(v) => Value::Bool(*v),
        Bson::Null | Bson::Undefined => Value::Null,
        Bson::RegularExpression(r) => Value::Text(r.to_string()),
        Bson::Int32(n) => Value::Int((*n).into()),
        Bson::Int64(n) => Value::Int(*n),
        Bson::Timestamp(t) => Value::Text(format!("Timestamp({}, {})", t.time, t.increment)),
        Bson::Binary(bin) => match uuid_text(bin) {
            Some(u) => Value::Text(u),
            None => Value::Bytes(bin.bytes.clone()),
        },
        Bson::ObjectId(oid) => Value::Text(oid.to_hex()),
        Bson::DateTime(d) => {
            Value::Text(d.try_to_rfc3339_string().unwrap_or_else(|_| d.timestamp_millis().to_string()))
        },
        Bson::Decimal128(d) => Value::Decimal(d.to_string()),
        Bson::MaxKey => Value::text("MaxKey"),
        Bson::MinKey => Value::text("MinKey"),
    }
}

/// A binary that holds a UUID, as its text form.
fn uuid_text(bin: &Binary) -> Option<String> {
    if bin.subtype != BinarySubtype::Uuid || bin.bytes.len() != 16 {
        return None;
    }
    bin.to_uuid().ok().map(|u| u.to_string())
}

/// Relaxed Extended JSON (what mongosh's `EJSON.stringify` writes): plain
/// JSON numbers, strings and booleans; `{"$oid": …}`, `{"$date": "…"}` and
/// friends for the rest.
pub(crate) fn to_json(b: &Bson) -> Json {
    match b {
        Bson::Double(n) if n.is_finite() => serde_json::Number::from_f64(*n).map_or(Json::Null, Json::Number),
        Bson::Double(n) => {
            let s = if n.is_nan() {
                "NaN"
            } else if *n > 0.0 {
                "Infinity"
            } else {
                "-Infinity"
            };
            json!({ "$numberDouble": s })
        },
        Bson::String(s) => Json::String(s.clone()),
        Bson::Array(items) => Json::Array(items.iter().map(to_json).collect()),
        Bson::Document(d) => doc_json(d),
        Bson::Boolean(v) => Json::Bool(*v),
        Bson::Null => Json::Null,
        Bson::Undefined => json!({ "$undefined": true }),
        Bson::RegularExpression(r) => {
            json!({ "$regularExpression": { "pattern": r.pattern.as_str(), "options": r.options.as_str() } })
        },
        Bson::JavaScriptCode(code) => json!({ "$code": code }),
        Bson::JavaScriptCodeWithScope(c) => json!({ "$code": c.code, "$scope": doc_json(&c.scope) }),
        Bson::Int32(n) => json!(n),
        Bson::Int64(n) => json!(n),
        Bson::Timestamp(t) => json!({ "$timestamp": { "t": t.time, "i": t.increment } }),
        Bson::Binary(bin) => match uuid_text(bin) {
            Some(u) => json!({ "$uuid": u }),
            None => json!({
                "$binary": { "base64": base64_encode(&bin.bytes), "subType": format!("{:02x}", u8::from(bin.subtype)) }
            }),
        },
        Bson::ObjectId(oid) => json!({ "$oid": oid.to_hex() }),
        Bson::DateTime(d) => match d.try_to_rfc3339_string() {
            Ok(s) => json!({ "$date": s }),
            Err(_) => json!({ "$date": { "$numberLong": d.timestamp_millis().to_string() } }),
        },
        Bson::Symbol(s) => json!({ "$symbol": s }),
        Bson::Decimal128(d) => json!({ "$numberDecimal": d.to_string() }),
        Bson::MaxKey => json!({ "$maxKey": 1 }),
        Bson::MinKey => json!({ "$minKey": 1 }),
        Bson::DbPointer(_) => Json::String("DBPointer".into()),
    }
}

/// A document as relaxed Extended JSON.
pub(crate) fn doc_json(d: &Document) -> Json {
    Json::Object(d.iter().map(|(k, v)| (k.clone(), to_json(v))).collect())
}

/// A document pretty-printed as relaxed Extended JSON.
pub(crate) fn pretty(d: &Document) -> String {
    serde_json::to_string_pretty(&doc_json(d)).unwrap_or_default()
}

/// Documents as a table: the union of their top-level fields in first-seen
/// order (`_id` first), missing fields as nulls.
pub(crate) fn docs_table(docs: &[Document]) -> Table {
    let mut names: Vec<&str> = Vec::new();
    if docs.iter().any(|d| d.contains_key("_id")) {
        names.push("_id");
    }
    for d in docs {
        for k in d.keys() {
            if !names.contains(&k.as_str()) {
                names.push(k);
            }
        }
    }
    let mut table = Table::new(names.iter().copied());
    for d in docs {
        table.push(names.iter().map(|n| d.get(n).map_or(Value::Null, cell)).collect());
    }
    table
}

/// The type name `$type` would give (for inferred fields).
pub(crate) fn type_name(b: &Bson) -> &'static str {
    match b {
        Bson::Double(_) => "double",
        Bson::String(_) => "string",
        Bson::Array(_) => "array",
        Bson::Document(_) => "object",
        Bson::Boolean(_) => "bool",
        Bson::Null => "null",
        Bson::Undefined => "undefined",
        Bson::RegularExpression(_) => "regex",
        Bson::JavaScriptCode(_) => "javascript",
        Bson::JavaScriptCodeWithScope(_) => "javascriptWithScope",
        Bson::Int32(_) => "int",
        Bson::Int64(_) => "long",
        Bson::Timestamp(_) => "timestamp",
        Bson::Binary(b) if b.subtype == BinarySubtype::Uuid => "uuid",
        Bson::Binary(_) => "binData",
        Bson::ObjectId(_) => "objectId",
        Bson::DateTime(_) => "date",
        Bson::Symbol(_) => "symbol",
        Bson::Decimal128(_) => "decimal",
        Bson::MaxKey => "maxKey",
        Bson::MinKey => "minKey",
        Bson::DbPointer(_) => "dbPointer",
    }
}

/// A byte count for people (`1.5 MiB`).
pub(crate) fn human_bytes(n: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut n = n.max(0.0);
    let mut unit = 0;
    while n >= 1024.0 && unit < UNITS.len() - 1 {
        n /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{n:.0} B") } else { format!("{n:.1} {}", UNITS[unit]) }
}

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |acc, (i, &b)| acc | (u32::from(b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{DateTime, Decimal128, doc, oid::ObjectId};

    use super::*;

    #[test]
    fn cells() {
        let oid = ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap();
        assert_eq!(cell(&Bson::ObjectId(oid)), Value::text("65a1b2c3d4e5f60718293a4b"));
        assert_eq!(cell(&Bson::DateTime(DateTime::from_millis(0))), Value::text("1970-01-01T00:00:00Z"));
        assert_eq!(cell(&Bson::Int32(3)), Value::Int(3));
        assert_eq!(cell(&Bson::Decimal128("1.50".parse::<Decimal128>().unwrap())), Value::Decimal("1.50".into()));
        assert_eq!(cell(&Bson::Document(doc! {"a": [1, 2]})), Value::Json(json!({"a": [1, 2]})));
        assert_eq!(cell(&Bson::Null), Value::Null);
        let uuid = Binary::from_uuid(mongodb::bson::Uuid::parse_str("123e4567-e89b-12d3-a456-426614174000").unwrap());
        assert_eq!(cell(&Bson::Binary(uuid)), Value::text("123e4567-e89b-12d3-a456-426614174000"));
        let bin = Binary { subtype: BinarySubtype::Generic, bytes: vec![1, 2] };
        assert_eq!(cell(&Bson::Binary(bin)), Value::Bytes(vec![1, 2]));
    }

    #[test]
    fn relaxed_json() {
        let oid = ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap();
        let d = doc! {"_id": oid, "at": DateTime::from_millis(0), "n": 1_i64, "f": 1.5, "bin": Binary { subtype: BinarySubtype::Generic, bytes: b"hi!".to_vec() }};
        assert_eq!(
            doc_json(&d),
            json!({
                "_id": {"$oid": "65a1b2c3d4e5f60718293a4b"},
                "at": {"$date": "1970-01-01T00:00:00Z"},
                "n": 1,
                "f": 1.5,
                "bin": {"$binary": {"base64": "aGkh", "subType": "00"}},
            })
        );
        assert_eq!(to_json(&Bson::Double(f64::INFINITY)), json!({"$numberDouble": "Infinity"}));
    }

    #[test]
    fn tables_union_fields_id_first() {
        let t = docs_table(&[doc! {"a": 1, "_id": 1}, doc! {"b": "x", "_id": 2}]);
        let names: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["_id", "a", "b"]);
        assert_eq!(t.rows[1], vec![Value::Int(2), Value::Null, Value::text("x")]);
    }

    #[test]
    fn base64() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_bytes(512.0), "512 B");
        assert_eq!(human_bytes(1536.0), "1.5 KiB");
    }
}
