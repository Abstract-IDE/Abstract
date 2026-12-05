//! Column types and values, from the server's to Conduit's.

use tiberius::{
    ColumnData, ColumnType, FromSql,
    numeric::Numeric,
    time::chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime},
};

use crate::core::Value;

/// The T-SQL name of a result column's type (`"nvarchar"`, `"datetime2"`).
pub fn type_name(ty: ColumnType) -> &'static str {
    use ColumnType::*;
    match ty {
        Null => "null",
        Bit | Bitn => "bit",
        Int1 => "tinyint",
        Int2 => "smallint",
        Int4 | Intn => "int",
        Int8 => "bigint",
        Datetime4 => "smalldatetime",
        Float4 => "real",
        Float8 | Floatn => "float",
        Money => "money",
        Money4 => "smallmoney",
        Datetime | Datetimen => "datetime",
        Guid => "uniqueidentifier",
        Decimaln => "decimal",
        Numericn => "numeric",
        Daten => "date",
        Timen => "time",
        Datetime2 => "datetime2",
        DatetimeOffsetn => "datetimeoffset",
        BigVarBin => "varbinary",
        BigVarChar => "varchar",
        BigBinary => "binary",
        BigChar => "char",
        NVarchar => "nvarchar",
        NChar => "nchar",
        Xml => "xml",
        Udt => "udt",
        Text => "text",
        Image => "image",
        NText => "ntext",
        SSVariant => "sql_variant",
    }
}

/// A cell of a column typed `ty` as Conduit's value.
pub fn value(ty: ColumnType, data: ColumnData<'static>) -> Value {
    match data {
        ColumnData::U8(v) => v.into(),
        ColumnData::I16(v) => v.into(),
        ColumnData::I32(v) => v.into(),
        ColumnData::I64(v) => v.into(),
        ColumnData::F32(v) => v.into(),
        // Money arrives as a float; it has four decimals.
        ColumnData::F64(Some(f)) if matches!(ty, ColumnType::Money | ColumnType::Money4) => {
            Value::Decimal(format!("{f:.4}"))
        },
        ColumnData::F64(v) => v.into(),
        ColumnData::Bit(v) => v.into(),
        ColumnData::String(v) => v.map(|s| s.into_owned()).into(),
        ColumnData::Guid(v) => v.map(|g| g.to_string().to_uppercase()).into(),
        ColumnData::Binary(v) => v.map(|b| Value::Bytes(b.into_owned())).unwrap_or_default(),
        ColumnData::Numeric(v) => v.map(|n| Value::Decimal(decimal(n))).unwrap_or_default(),
        ColumnData::Xml(v) => v.map(|x| x.into_owned().into_string()).into(),
        ref d @ (ColumnData::DateTime(_) | ColumnData::SmallDateTime(_) | ColumnData::DateTime2(_)) => {
            chrono_text::<NaiveDateTime>(d, |t| t.format("%Y-%m-%d %H:%M:%S%.f").to_string())
        },
        ref d @ ColumnData::Date(_) => chrono_text::<NaiveDate>(d, |t| t.format("%Y-%m-%d").to_string()),
        ref d @ ColumnData::Time(_) => chrono_text::<NaiveTime>(d, |t| t.format("%H:%M:%S%.f").to_string()),
        ref d @ ColumnData::DateTimeOffset(_) => {
            chrono_text::<DateTime<FixedOffset>>(d, |t| t.format("%Y-%m-%d %H:%M:%S%.f %:z").to_string())
        },
    }
}

/// A date or time cell read as `T` and formatted (NULL, or text saying
/// why it could not be read).
fn chrono_text<T>(data: &ColumnData<'static>, format: impl Fn(T) -> String) -> Value
where
    T: for<'a> FromSql<'a>,
{
    match T::from_sql(data) {
        Ok(Some(t)) => Value::Text(format(t)),
        Ok(None) => Value::Null,
        Err(e) => Value::Text(format!("<{e}>")),
    }
}

/// A decimal's exact text (`"-12.3400"`, `"7"`).
fn decimal(n: Numeric) -> String {
    let scale = usize::from(n.scale());
    let digits = n.value().unsigned_abs().to_string();
    let sign = if n.value() < 0 { "-" } else { "" };
    if scale == 0 {
        return format!("{sign}{digits}");
    }
    let digits = format!("{digits:0>width$}", width = scale + 1);
    let (int, frac) = digits.split_at(digits.len() - scale);
    format!("{sign}{int}.{frac}")
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use tiberius::time::{Date, DateTime2, Time};

    use super::*;

    #[test]
    fn names() {
        assert_eq!(type_name(ColumnType::NVarchar), "nvarchar");
        assert_eq!(type_name(ColumnType::Datetime2), "datetime2");
        assert_eq!(type_name(ColumnType::Intn), "int");
    }

    #[test]
    fn decimals() {
        assert_eq!(decimal(Numeric::new_with_scale(-123400, 4)), "-12.3400");
        assert_eq!(decimal(Numeric::new_with_scale(5, 3)), "0.005");
        assert_eq!(decimal(Numeric::new_with_scale(7, 0)), "7");
        assert_eq!(value(ColumnType::Money, ColumnData::F64(Some(1.5))), Value::Decimal("1.5000".into()));
    }

    #[test]
    fn scalars() {
        assert_eq!(value(ColumnType::Int4, ColumnData::I32(Some(-3))), Value::Int(-3));
        assert_eq!(value(ColumnType::Int1, ColumnData::U8(Some(200))), Value::UInt(200));
        assert_eq!(value(ColumnType::Int4, ColumnData::I32(None)), Value::Null);
        assert_eq!(value(ColumnType::Bit, ColumnData::Bit(Some(true))), Value::Bool(true));
        assert_eq!(value(ColumnType::NVarchar, ColumnData::String(Some(Cow::from("hé")))), Value::text("hé"));
        assert_eq!(
            value(ColumnType::BigVarBin, ColumnData::Binary(Some(Cow::from(vec![0u8, 1])))),
            Value::Bytes(vec![0, 1])
        );
        let guid = tiberius::Uuid::parse_str("a1a2a3a4-b1b2-c1c2-d1d2-d3d4d5d6d7d8").unwrap();
        assert_eq!(
            value(ColumnType::Guid, ColumnData::Guid(Some(guid))),
            Value::text("A1A2A3A4-B1B2-C1C2-D1D2-D3D4D5D6D7D8")
        );
    }

    #[test]
    fn dates() {
        // 2024-01-02: days since 0001-01-01.
        let days = NaiveDate::from_ymd_opt(2024, 1, 2)
            .unwrap()
            .signed_duration_since(NaiveDate::from_ymd_opt(1, 1, 1).unwrap())
            .num_days() as u32;
        assert_eq!(value(ColumnType::Daten, ColumnData::Date(Some(Date::new(days)))), Value::text("2024-01-02"));
        // 03:04:05.5 at scale 1 (tenths of a second).
        let time = Time::new((3 * 3600 + 4 * 60 + 5) * 10 + 5, 1);
        assert_eq!(value(ColumnType::Timen, ColumnData::Time(Some(time))), Value::text("03:04:05.500"));
        let dt2 = DateTime2::new(Date::new(days), time);
        assert_eq!(
            value(ColumnType::Datetime2, ColumnData::DateTime2(Some(dt2))),
            Value::text("2024-01-02 03:04:05.500")
        );
        assert_eq!(value(ColumnType::Daten, ColumnData::Date(None)), Value::Null);
    }
}
