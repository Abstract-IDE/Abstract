//! CQL values and types as Conduit shows them.
//!
//! Integers are [`Value::Int`] (`varint` too when it fits, a
//! [`Value::Decimal`] otherwise), `decimal` is exact text, dates and times
//! are ISO-8601 text, UUIDs and addresses are text, `blob` is bytes,
//! collections and tuples are arrays and maps, UDTs are maps by field name.

use std::fmt::Write as _;

use crate::core::Value;
use scylla::{
    frame::response::result::{CollectionType, ColumnType, NativeType},
    value::{CqlDuration, CqlValue},
};

/// A cell.
pub(crate) fn cell(v: Option<&CqlValue>) -> Value {
    let Some(v) = v else { return Value::Null };
    match v {
        CqlValue::Ascii(s) | CqlValue::Text(s) => Value::Text(s.clone()),
        CqlValue::Boolean(b) => Value::Bool(*b),
        CqlValue::Blob(b) => Value::Bytes(b.clone()),
        CqlValue::Counter(c) => Value::Int(c.0),
        CqlValue::Decimal(d) => {
            let (bytes, scale) = d.as_signed_be_bytes_slice_and_exponent();
            Value::Decimal(decimal_string(bytes, scale))
        },
        CqlValue::Date(d) => Value::Text(date_string(i64::from(d.0) - (1 << 31))),
        CqlValue::Double(f) => Value::Float(*f),
        CqlValue::Duration(d) => Value::Text(duration_string(d)),
        CqlValue::Empty => Value::Null,
        CqlValue::Float(f) => Value::Float(f64::from(*f)),
        CqlValue::Int(n) => Value::Int(i64::from(*n)),
        CqlValue::BigInt(n) => Value::Int(*n),
        CqlValue::SmallInt(n) => Value::Int(i64::from(*n)),
        CqlValue::TinyInt(n) => Value::Int(i64::from(*n)),
        CqlValue::Timestamp(t) => Value::Text(timestamp_string(t.0)),
        CqlValue::Inet(ip) => Value::Text(ip.to_string()),
        CqlValue::List(items) | CqlValue::Set(items) | CqlValue::Vector(items) => {
            Value::Array(items.iter().map(|i| cell(Some(i))).collect())
        },
        CqlValue::Map(pairs) => Value::Map(pairs.iter().map(|(k, v)| (cell(Some(k)), cell(Some(v)))).collect()),
        CqlValue::UserDefinedType { fields, .. } => {
            Value::Map(fields.iter().map(|(name, v)| (Value::Text(name.clone()), cell(v.as_ref()))).collect())
        },
        CqlValue::Time(t) => Value::Text(time_string(t.0)),
        CqlValue::Timeuuid(u) => Value::Text(u.to_string()),
        CqlValue::Uuid(u) => Value::Text(u.to_string()),
        CqlValue::Tuple(items) => Value::Array(items.iter().map(|i| cell(i.as_ref())).collect()),
        CqlValue::Varint(v) => {
            let bytes = v.as_signed_bytes_be_slice();
            match small_int(bytes) {
                Some(n) => Value::Int(n),
                None => Value::Decimal(varint_string(bytes)),
            }
        },
        // A future variant: its debug form beats nothing.
        #[allow(unreachable_patterns)]
        other => Value::Text(format!("{other:?}")),
    }
}

/// A column type as CQL writes it (`map<text, frozen<list<int>>>`).
pub(crate) fn type_name(t: &ColumnType<'_>) -> String {
    match t {
        ColumnType::Native(n) => native_name(n).to_owned(),
        ColumnType::Collection { frozen, typ } => {
            let inner = match typ {
                CollectionType::List(e) => format!("list<{}>", type_name(e)),
                CollectionType::Set(e) => format!("set<{}>", type_name(e)),
                CollectionType::Map(k, v) => format!("map<{}, {}>", type_name(k), type_name(v)),
                #[allow(unreachable_patterns)]
                other => format!("{other:?}"),
            };
            if *frozen { format!("frozen<{inner}>") } else { inner }
        },
        ColumnType::Vector { typ, dimensions } => format!("vector<{}, {dimensions}>", type_name(typ)),
        ColumnType::UserDefinedType { frozen, definition } => {
            if *frozen {
                format!("frozen<{}>", definition.name)
            } else {
                definition.name.to_string()
            }
        },
        ColumnType::Tuple(items) => format!("tuple<{}>", items.iter().map(type_name).collect::<Vec<_>>().join(", ")),
        #[allow(unreachable_patterns)]
        other => format!("{other:?}"),
    }
}

fn native_name(n: &NativeType) -> &'static str {
    match n {
        NativeType::Ascii => "ascii",
        NativeType::Boolean => "boolean",
        NativeType::Blob => "blob",
        NativeType::Counter => "counter",
        NativeType::Date => "date",
        NativeType::Decimal => "decimal",
        NativeType::Double => "double",
        NativeType::Duration => "duration",
        NativeType::Float => "float",
        NativeType::Int => "int",
        NativeType::BigInt => "bigint",
        NativeType::Text => "text",
        NativeType::Timestamp => "timestamp",
        NativeType::Inet => "inet",
        NativeType::SmallInt => "smallint",
        NativeType::TinyInt => "tinyint",
        NativeType::Time => "time",
        NativeType::Timeuuid => "timeuuid",
        NativeType::Uuid => "uuid",
        NativeType::Varint => "varint",
        #[allow(unreachable_patterns)]
        _ => "?",
    }
}

/// A two's complement big-endian integer of at most 8 bytes.
fn small_int(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || bytes.len() > 8 {
        return (bytes.is_empty()).then_some(0);
    }
    let fill = if bytes[0] & 0x80 != 0 { 0xff } else { 0 };
    let mut buf = [fill; 8];
    buf[8 - bytes.len()..].copy_from_slice(bytes);
    Some(i64::from_be_bytes(buf))
}

/// A two's complement big-endian integer of any size, in decimal.
pub(crate) fn varint_string(bytes: &[u8]) -> String {
    if let Some(n) = small_int(bytes) {
        return n.to_string();
    }
    let negative = bytes[0] & 0x80 != 0;
    let mut mag: Vec<u8> = bytes.to_vec();
    if negative {
        // Two's complement negation: invert and add one.
        for b in &mut mag {
            *b = !*b;
        }
        for b in mag.iter_mut().rev() {
            let (sum, carry) = b.overflowing_add(1);
            *b = sum;
            if !carry {
                break;
            }
        }
    }
    // Repeated division by 10^9.
    let mut chunks: Vec<u32> = Vec::new();
    while mag.iter().any(|&b| b != 0) {
        let mut rem: u64 = 0;
        for b in &mut mag {
            let cur = (rem << 8) | u64::from(*b);
            *b = (cur / 1_000_000_000) as u8;
            rem = cur % 1_000_000_000;
        }
        chunks.push(rem as u32);
    }
    let mut out = String::from(if negative { "-" } else { "" });
    match chunks.split_last() {
        None => out.push('0'),
        Some((first, rest)) => {
            let _ = write!(out, "{first}");
            for c in rest.iter().rev() {
                let _ = write!(out, "{c:09}");
            }
        },
    }
    out
}

/// `unscaled × 10^-scale` in decimal (`12345`, 2 → `123.45`).
pub(crate) fn decimal_string(unscaled: &[u8], scale: i32) -> String {
    let digits = varint_string(unscaled);
    let (sign, digits) = match digits.strip_prefix('-') {
        Some(d) => ("-", d.to_owned()),
        None => ("", digits),
    };
    if scale <= 0 {
        let zeros = if digits == "0" { 0 } else { (-scale) as usize };
        return format!("{sign}{digits}{}", "0".repeat(zeros));
    }
    let scale = scale as usize;
    let padded =
        if digits.len() <= scale { format!("{}{digits}", "0".repeat(scale - digits.len() + 1)) } else { digits };
    let (int, frac) = padded.split_at(padded.len() - scale);
    format!("{sign}{int}.{frac}")
}

/// Days since the Unix epoch as `YYYY-MM-DD` (proleptic Gregorian).
pub(crate) fn date_string(days: i64) -> String {
    let (y, m, d) = civil(days);
    if (0..=9999).contains(&y) { format!("{y:04}-{m:02}-{d:02}") } else { format!("{y}-{m:02}-{d:02}") }
}

/// Milliseconds since the Unix epoch as ISO-8601 UTC.
pub(crate) fn timestamp_string(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let (h, min, s, milli) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000);
    format!("{}T{h:02}:{min:02}:{s:02}.{milli:03}Z", date_string(days))
}

/// Nanoseconds since midnight as `HH:MM:SS.nnnnnnnnn`.
pub(crate) fn time_string(ns: i64) -> String {
    let s = ns / 1_000_000_000;
    format!("{:02}:{:02}:{:02}.{:09}", s / 3600, s / 60 % 60, s % 60, ns % 1_000_000_000)
}

/// A duration as CQL writes it (`1y2mo3d4h5m6s7ms8us9ns`).
pub(crate) fn duration_string(d: &CqlDuration) -> String {
    let negative = d.months < 0 || d.days < 0 || d.nanoseconds < 0;
    let (months, days, mut ns) =
        (i64::from(d.months).unsigned_abs(), i64::from(d.days).unsigned_abs(), d.nanoseconds.unsigned_abs());
    let mut out = String::from(if negative { "-" } else { "" });
    let mut part = |n: u64, unit: &str| {
        if n > 0 {
            let _ = write!(out, "{n}{unit}");
        }
    };
    part(months / 12, "y");
    part(months % 12, "mo");
    part(days, "d");
    for (size, unit) in [
        (3_600_000_000_000, "h"),
        (60_000_000_000, "m"),
        (1_000_000_000, "s"),
        (1_000_000, "ms"),
        (1000, "us"),
        (1, "ns"),
    ] {
        part(ns / size, unit);
        ns %= size;
    }
    if out.is_empty() || out == "-" {
        out = "0s".into();
    }
    out
}

/// `(year, month, day)` of a day count since 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use scylla::value::{Counter, CqlDate, CqlDecimal, CqlTime, CqlTimestamp, CqlVarint};

    use super::*;

    #[test]
    fn scalars() {
        assert_eq!(cell(None), Value::Null);
        assert_eq!(cell(Some(&CqlValue::Int(-3))), Value::Int(-3));
        assert_eq!(cell(Some(&CqlValue::Counter(Counter(7)))), Value::Int(7));
        assert_eq!(cell(Some(&CqlValue::Blob(vec![0, 1]))), Value::Bytes(vec![0, 1]));
        assert_eq!(cell(Some(&CqlValue::Inet(IpAddr::V4(Ipv4Addr::LOCALHOST)))), Value::text("127.0.0.1"));
        assert_eq!(cell(Some(&CqlValue::Date(CqlDate((1 << 31) + 19_753)))), Value::text("2024-01-31"));
        assert_eq!(
            cell(Some(&CqlValue::Timestamp(CqlTimestamp(1_706_702_400_123)))),
            Value::text("2024-01-31T12:00:00.123Z")
        );
        assert_eq!(cell(Some(&CqlValue::Time(CqlTime(3_723_000_000_004)))), Value::text("01:02:03.000000004"));
        let d = CqlValue::Decimal(CqlDecimal::from_signed_be_bytes_and_exponent(vec![0x30, 0x39], 2));
        assert_eq!(cell(Some(&d)), Value::Decimal("123.45".into()));
        let v = CqlValue::Varint(CqlVarint::from_signed_bytes_be(vec![0xff]));
        assert_eq!(cell(Some(&v)), Value::Int(-1));
    }

    #[test]
    fn collections() {
        let list = CqlValue::List(vec![CqlValue::Int(1), CqlValue::Int(2)]);
        assert_eq!(cell(Some(&list)), Value::Array(vec![Value::Int(1), Value::Int(2)]));
        let map = CqlValue::Map(vec![(CqlValue::Text("k".into()), CqlValue::Boolean(true))]);
        assert_eq!(cell(Some(&map)), Value::Map(vec![(Value::text("k"), Value::Bool(true))]));
        let udt = CqlValue::UserDefinedType {
            keyspace: "ks".into(),
            name: "addr".into(),
            fields: vec![("city".into(), Some(CqlValue::Text("Oslo".into()))), ("zip".into(), None)],
        };
        assert_eq!(
            cell(Some(&udt)),
            Value::Map(vec![(Value::text("city"), Value::text("Oslo")), (Value::text("zip"), Value::Null)])
        );
        let tuple = CqlValue::Tuple(vec![Some(CqlValue::Int(1)), None]);
        assert_eq!(cell(Some(&tuple)), Value::Array(vec![Value::Int(1), Value::Null]));
    }

    #[test]
    fn big_numbers() {
        // 2^64 = 18446744073709551616.
        assert_eq!(varint_string(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0]), "18446744073709551616");
        assert_eq!(varint_string(&[0xff, 0, 0, 0, 0, 0, 0, 0, 0]), "-18446744073709551616");
        assert_eq!(varint_string(&[0x00, 0x80, 0, 0, 0, 0, 0, 0, 0]), "9223372036854775808");
        assert_eq!(varint_string(&[]), "0");
        assert_eq!(decimal_string(&[0xfb], 3), "-0.005");
        assert_eq!(decimal_string(&[0x05], -2), "500");
        assert_eq!(decimal_string(&[0x00], 2), "0.00");
    }

    #[test]
    fn dates_and_durations() {
        assert_eq!(date_string(0), "1970-01-01");
        assert_eq!(date_string(-1), "1969-12-31");
        assert_eq!(date_string(11_016), "2000-02-29");
        assert_eq!(timestamp_string(-1), "1969-12-31T23:59:59.999Z");
        let d = CqlDuration { months: 14, days: 3, nanoseconds: 3_661_000_000_001 };
        assert_eq!(duration_string(&d), "1y2mo3d1h1m1s1ns");
        assert_eq!(duration_string(&CqlDuration { months: 0, days: -1, nanoseconds: 0 }), "-1d");
        assert_eq!(duration_string(&CqlDuration { months: 0, days: 0, nanoseconds: 0 }), "0s");
    }
}
