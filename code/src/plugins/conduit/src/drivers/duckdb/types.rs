//! DuckDB results (Arrow arrays) as Conduit values, and type names.

use crate::core::Value;
use duckdb::{
    arrow::{
        array::{Array, ArrayRef, AsArray},
        datatypes::{
            DataType, Float16Type, Float32Type, Float64Type, Int8Type, Int16Type, Int32Type, Int64Type,
            IntervalMonthDayNano, IntervalMonthDayNanoType, IntervalUnit, UInt8Type, UInt16Type, UInt32Type,
            UInt64Type,
        },
        util::display::{ArrayFormatter, FormatOptions},
    },
    core::{LogicalTypeHandle, LogicalTypeId},
};

/// Dates and times like DuckDB prints them (`2024-01-02 03:04:05.5`), not
/// Arrow's RFC 3339 (`2024-01-02T03:04:05.5`).
const FORMAT: FormatOptions<'static> = FormatOptions::new()
    .with_timestamp_format(Some("%Y-%m-%d %H:%M:%S%.f"))
    .with_timestamp_tz_format(Some("%Y-%m-%d %H:%M:%S%.f%:z"))
    .with_datetime_format(Some("%Y-%m-%d %H:%M:%S%.f"));

/// The value at `row` of `array`. Numbers, booleans, text, blobs, lists,
/// structs and maps keep their shape; decimals, dates, times, UUIDs, enums
/// and the rest are text as DuckDB formats them. `json` parses text as JSON
/// (a `JSON` column, which Arrow sees as plain text).
pub fn value(array: &ArrayRef, row: usize, json: bool) -> Value {
    if array.is_null(row) {
        return Value::Null;
    }
    let typed = match array.data_type() {
        DataType::Boolean => array.as_boolean_opt().map(|a| Value::Bool(a.value(row))),
        DataType::Int8 => array.as_primitive_opt::<Int8Type>().map(|a| Value::Int(a.value(row).into())),
        DataType::Int16 => array.as_primitive_opt::<Int16Type>().map(|a| Value::Int(a.value(row).into())),
        DataType::Int32 => array.as_primitive_opt::<Int32Type>().map(|a| Value::Int(a.value(row).into())),
        DataType::Int64 => array.as_primitive_opt::<Int64Type>().map(|a| Value::Int(a.value(row))),
        DataType::UInt8 => array.as_primitive_opt::<UInt8Type>().map(|a| Value::UInt(a.value(row).into())),
        DataType::UInt16 => array.as_primitive_opt::<UInt16Type>().map(|a| Value::UInt(a.value(row).into())),
        DataType::UInt32 => array.as_primitive_opt::<UInt32Type>().map(|a| Value::UInt(a.value(row).into())),
        DataType::UInt64 => array.as_primitive_opt::<UInt64Type>().map(|a| Value::UInt(a.value(row))),
        DataType::Float16 => array.as_primitive_opt::<Float16Type>().map(|a| Value::Float(a.value(row).to_f64())),
        DataType::Float32 => array.as_primitive_opt::<Float32Type>().map(|a| Value::Float(a.value(row).into())),
        DataType::Float64 => array.as_primitive_opt::<Float64Type>().map(|a| Value::Float(a.value(row))),
        DataType::Decimal32(..) | DataType::Decimal64(..) | DataType::Decimal128(..) | DataType::Decimal256(..) => {
            display(array, row).map(Value::Decimal)
        },
        DataType::Utf8 => array.as_string_opt::<i32>().map(|a| text(a.value(row), json)),
        DataType::LargeUtf8 => array.as_string_opt::<i64>().map(|a| text(a.value(row), json)),
        DataType::Utf8View => array.as_string_view_opt().map(|a| text(a.value(row), json)),
        DataType::Binary => array.as_binary_opt::<i32>().map(|a| Value::Bytes(a.value(row).to_vec())),
        DataType::LargeBinary => array.as_binary_opt::<i64>().map(|a| Value::Bytes(a.value(row).to_vec())),
        DataType::BinaryView => array.as_binary_view_opt().map(|a| Value::Bytes(a.value(row).to_vec())),
        DataType::FixedSizeBinary(_) => array.as_fixed_size_binary_opt().map(|a| Value::Bytes(a.value(row).to_vec())),
        DataType::List(_) => array.as_list_opt::<i32>().map(|a| list(&a.value(row))),
        DataType::LargeList(_) => array.as_list_opt::<i64>().map(|a| list(&a.value(row))),
        DataType::FixedSizeList(..) => array.as_fixed_size_list_opt().map(|a| list(&a.value(row))),
        DataType::Struct(fields) => array.as_struct_opt().map(|a| {
            Value::Map(
                fields
                    .iter()
                    .zip(a.columns())
                    .map(|(f, col)| (Value::text(f.name()), value(col, row, false)))
                    .collect(),
            )
        }),
        DataType::Map(..) => array.as_map_opt().map(|a| {
            let entries = a.value(row);
            let (keys, values) = (entries.column(0), entries.column(1));
            Value::Map((0..entries.len()).map(|i| (value(keys, i, false), value(values, i, false))).collect())
        }),
        DataType::Interval(IntervalUnit::MonthDayNano) => {
            array.as_primitive_opt::<IntervalMonthDayNanoType>().map(|a| Value::Text(interval(a.value(row))))
        },
        _ => None,
    };
    typed.or_else(|| display(array, row).map(Value::Text)).unwrap_or(Value::Null)
}

fn text(s: &str, json: bool) -> Value {
    if json && let Ok(j) = serde_json::from_str(s) {
        return Value::Json(j);
    }
    Value::text(s)
}

fn list(items: &ArrayRef) -> Value {
    Value::Array((0..items.len()).map(|i| value(items, i, false)).collect())
}

/// Arrow's text for a value (enums, dates, times, decimals…).
fn display(array: &ArrayRef, row: usize) -> Option<String> {
    let f = ArrayFormatter::try_new(array.as_ref(), &FORMAT).ok()?;
    f.value(row).try_to_string().ok()
}

/// An interval like DuckDB prints it: `1 year 2 months 3 days 04:05:06.5`.
pub fn interval(i: IntervalMonthDayNano) -> String {
    let mut parts = Vec::new();
    let plural = |n: i64, unit: &str| format!("{n} {unit}{}", if n.abs() == 1 { "" } else { "s" });
    let (years, months) = (i.months / 12, i.months % 12);
    if years != 0 {
        parts.push(plural(years.into(), "year"));
    }
    if months != 0 {
        parts.push(plural(months.into(), "month"));
    }
    if i.days != 0 {
        parts.push(plural(i.days.into(), "day"));
    }
    if i.nanoseconds != 0 || parts.is_empty() {
        let sign = if i.nanoseconds < 0 { "-" } else { "" };
        let ns = i.nanoseconds.unsigned_abs();
        let secs = ns / 1_000_000_000;
        let frac = ns % 1_000_000_000;
        let mut t = format!("{sign}{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60);
        if frac != 0 {
            t.push_str(format!(".{frac:09}").trim_end_matches('0'));
        }
        parts.push(t);
    }
    parts.join(" ")
}

/// A logical type's SQL name: `INTEGER`, `DECIMAL(10,2)`, `VARCHAR[]`,
/// `STRUCT(a INTEGER, b VARCHAR)`, `JSON` (an alias keeps its name).
pub fn type_name(t: &LogicalTypeHandle) -> String {
    if let Some(alias) = t.get_alias() {
        return alias;
    }
    use LogicalTypeId as T;
    let Ok(id) = t.try_id() else { return "UNKNOWN".to_owned() };
    let name = match id {
        T::Boolean => "BOOLEAN",
        T::Tinyint => "TINYINT",
        T::Smallint => "SMALLINT",
        T::Integer => "INTEGER",
        T::Bigint => "BIGINT",
        T::Hugeint => "HUGEINT",
        T::UTinyint => "UTINYINT",
        T::USmallint => "USMALLINT",
        T::UInteger => "UINTEGER",
        T::UBigint => "UBIGINT",
        T::UHugeint => "UHUGEINT",
        T::Float => "FLOAT",
        T::Double => "DOUBLE",
        T::Decimal => return format!("DECIMAL({},{})", t.decimal_width(), t.decimal_scale()),
        T::Varchar => "VARCHAR",
        T::Blob => "BLOB",
        T::Date => "DATE",
        T::Time | T::TimeNs => "TIME",
        T::TimeTZ => "TIME WITH TIME ZONE",
        T::Timestamp => "TIMESTAMP",
        T::TimestampS => "TIMESTAMP_S",
        T::TimestampMs => "TIMESTAMP_MS",
        T::TimestampNs => "TIMESTAMP_NS",
        T::TimestampTZ => "TIMESTAMP WITH TIME ZONE",
        T::Interval => "INTERVAL",
        T::Uuid => "UUID",
        T::Enum => "ENUM",
        T::Bit => "BIT",
        T::Bignum => "BIGNUM",
        T::Union => "UNION",
        T::Map => return format!("MAP({}, {})", type_name(&t.child(0)), type_name(&t.child(1))),
        T::SqlNull => "NULL",
        T::List | T::Array if t.num_children() == 1 => return format!("{}[]", type_name(&t.child(0))),
        T::Struct => {
            let fields: Vec<String> = (0..t.num_children())
                .map(|i| format!("{} {}", t.try_child_name(i).unwrap_or_default(), type_name(&t.child(i))))
                .collect();
            return format!("STRUCT({})", fields.join(", "));
        },
        _ => "UNKNOWN",
    };
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use duckdb::arrow::array::{Int32Array, ListArray, StringArray, StructArray};

    use super::*;

    #[test]
    fn intervals() {
        assert_eq!(interval(IntervalMonthDayNano::new(14, 3, 3_723_500_000_000)), "1 year 2 months 3 days 01:02:03.5");
        assert_eq!(interval(IntervalMonthDayNano::new(0, 0, 0)), "00:00:00");
        assert_eq!(interval(IntervalMonthDayNano::new(1, 1, 0)), "1 month 1 day");
    }

    #[test]
    fn arrays() {
        let ints: ArrayRef = Arc::new(Int32Array::from(vec![Some(1), None]));
        assert_eq!(value(&ints, 0, false), Value::Int(1));
        assert_eq!(value(&ints, 1, false), Value::Null);
        let text: ArrayRef = Arc::new(StringArray::from(vec!["{\"a\":1}"]));
        assert_eq!(value(&text, 0, false), Value::text("{\"a\":1}"));
        assert_eq!(value(&text, 0, true), Value::Json(serde_json::json!({"a": 1})));
        let lists: ArrayRef =
            Arc::new(ListArray::from_iter_primitive::<Int32Type, _, _>(vec![Some(vec![Some(1), None, Some(3)])]));
        assert_eq!(value(&lists, 0, false), Value::Array(vec![Value::Int(1), Value::Null, Value::Int(3)]));
        let st: ArrayRef = Arc::new(StructArray::from(vec![(
            Arc::new(duckdb::arrow::datatypes::Field::new("k", DataType::Int32, true)),
            ints.clone(),
        )]));
        assert_eq!(value(&st, 0, false), Value::Map(vec![(Value::text("k"), Value::Int(1))]));
    }
}
