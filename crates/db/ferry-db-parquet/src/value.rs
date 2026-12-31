//! A Parquet value as SQLite has it, and its type's name.
//!
//! What SQLite has no type for becomes text: dates and times as its own date functions read them,
//! nested values as JSON, so its JSON functions take them apart.

use arrow_array::cast::AsArray;
use arrow_array::types::*;
use arrow_array::{Array, ArrowPrimitiveType};
use arrow_schema::{DataType, Field, IntervalUnit, TimeUnit};
use chrono::{DateTime, NaiveTime};
use rusqlite::types::{ToSqlOutput, Value, ValueRef};
use std::fmt::Write;

/// The most digits a number keeps exactly as a double.
const EXACT: usize = 15;
/// The longest a type's name is shown.
const TYPE_MAX: usize = 200;

/// What a column's bytes are, when its Arrow type doesn't say.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Bytes {
    Plain,
    /// An ENUM's name, which is UTF-8.
    Name,
    Uuid,
}

fn null() -> ToSqlOutput<'static> {
    ToSqlOutput::Owned(Value::Null)
}

fn int<'a>(v: impl Into<i64>) -> ToSqlOutput<'a> {
    ToSqlOutput::Owned(Value::Integer(v.into()))
}

fn text<'a>(s: String) -> ToSqlOutput<'a> {
    ToSqlOutput::Owned(Value::Text(s))
}

/// SQLite would make NaN NULL, which says the value is missing.
fn real<'a>(v: f64) -> ToSqlOutput<'a> {
    if v.is_nan() {
        text("NaN".into())
    } else {
        ToSqlOutput::Owned(Value::Real(v))
    }
}

/// The double written as the single is: 0.1, not 0.10000000149011612.
fn single(v: f32) -> f64 {
    v.to_string().parse().unwrap_or(f64::from(v))
}

/// A decimal as a number when one holds it exactly, else as text, so no digit is lost.
fn decimal<'a>(s: String) -> ToSqlOutput<'a> {
    if let Ok(v) = s.parse::<i64>() {
        return int(v);
    }
    match s.parse::<f64>() {
        Ok(v) if digits(&s) <= EXACT => real(v),
        _ => text(s),
    }
}

/// How many significant digits `s` has.
fn digits(s: &str) -> usize {
    let d: String = s.chars().filter(char::is_ascii_digit).collect();
    let d = d.trim_start_matches('0');
    if s.contains('.') {
        d.trim_end_matches('0').len()
    } else {
        d.len()
    }
}

/// `nanos` of a second as `.5`, without the zeros at its end; nothing for none.
fn fraction(nanos: u32) -> String {
    if nanos == 0 {
        return String::new();
    }
    format!(".{nanos:09}").trim_end_matches('0').to_string()
}

fn per_second(unit: &TimeUnit) -> i64 {
    match unit {
        TimeUnit::Second => 1,
        TimeUnit::Millisecond => 1_000,
        TimeUnit::Microsecond => 1_000_000,
        TimeUnit::Nanosecond => 1_000_000_000,
    }
}

/// `v` units as seconds and nanoseconds.
fn split(v: i64, unit: &TimeUnit) -> (i64, u32) {
    let per = per_second(unit);
    let nanos = v.rem_euclid(per) * (1_000_000_000 / per);
    (v.div_euclid(per), nanos as u32)
}

fn date(days: i32) -> Option<String> {
    let t = DateTime::from_timestamp(i64::from(days) * 86_400, 0)?;
    Some(t.format("%Y-%m-%d").to_string())
}

fn timestamp(v: i64, unit: &TimeUnit) -> Option<String> {
    let (secs, nanos) = split(v, unit);
    let t = DateTime::from_timestamp(secs, 0)?;
    Some(format!(
        "{}{}",
        t.format("%Y-%m-%d %H:%M:%S"),
        fraction(nanos)
    ))
}

fn time(v: i64, unit: &TimeUnit) -> Option<String> {
    let (secs, nanos) = split(v, unit);
    let t = NaiveTime::from_num_seconds_from_midnight_opt(u32::try_from(secs).ok()?, 0)?;
    Some(format!("{}{}", t.format("%H:%M:%S"), fraction(nanos)))
}

fn uuid(b: &[u8]) -> String {
    let mut s = String::with_capacity(36);
    for (i, b) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn at<T: ArrowPrimitiveType>(a: &dyn Array, i: usize) -> T::Native {
    a.as_primitive::<T>().value(i)
}

fn bytes(b: &[u8], how: Bytes) -> ToSqlOutput<'_> {
    match how {
        Bytes::Uuid if b.len() == 16 => text(uuid(b)),
        Bytes::Name => match std::str::from_utf8(b) {
            Ok(s) => ToSqlOutput::Borrowed(ValueRef::Text(s.as_bytes())),
            Err(_) => ToSqlOutput::Borrowed(ValueRef::Blob(b)),
        },
        _ => ToSqlOutput::Borrowed(ValueRef::Blob(b)),
    }
}

/// A date or time, or the number it's kept as when no calendar has it.
fn or_number<'a>(shown: Option<String>, v: i64) -> ToSqlOutput<'a> {
    shown.map_or_else(|| int(v), text)
}

/// Row `i` of `a`, which it must have.
pub fn value(a: &dyn Array, i: usize, how: Bytes) -> ToSqlOutput<'_> {
    if a.is_null(i) {
        return null();
    }
    match a.data_type() {
        DataType::Null => null(),
        DataType::Boolean => int(a.as_boolean().value(i)),
        DataType::Int8 => int(at::<Int8Type>(a, i)),
        DataType::Int16 => int(at::<Int16Type>(a, i)),
        DataType::Int32 => int(at::<Int32Type>(a, i)),
        DataType::Int64 => int(at::<Int64Type>(a, i)),
        DataType::UInt8 => int(at::<UInt8Type>(a, i)),
        DataType::UInt16 => int(at::<UInt16Type>(a, i)),
        DataType::UInt32 => int(at::<UInt32Type>(a, i)),
        DataType::UInt64 => {
            let v = at::<UInt64Type>(a, i);
            i64::try_from(v).map_or_else(|_| text(v.to_string()), int)
        }
        DataType::Float16 => real(single(at::<Float16Type>(a, i).to_f32())),
        DataType::Float32 => real(single(at::<Float32Type>(a, i))),
        DataType::Float64 => real(at::<Float64Type>(a, i)),
        DataType::Decimal32(..) => decimal(a.as_primitive::<Decimal32Type>().value_as_string(i)),
        DataType::Decimal64(..) => decimal(a.as_primitive::<Decimal64Type>().value_as_string(i)),
        DataType::Decimal128(..) => decimal(a.as_primitive::<Decimal128Type>().value_as_string(i)),
        DataType::Decimal256(..) => decimal(a.as_primitive::<Decimal256Type>().value_as_string(i)),
        DataType::Date32 => {
            let v = at::<Date32Type>(a, i);
            or_number(date(v), v.into())
        }
        DataType::Time32(u) => {
            let v = i64::from(match u {
                TimeUnit::Second => at::<Time32SecondType>(a, i),
                _ => at::<Time32MillisecondType>(a, i),
            });
            or_number(time(v, u), v)
        }
        DataType::Time64(u) => {
            let v = match u {
                TimeUnit::Nanosecond => at::<Time64NanosecondType>(a, i),
                _ => at::<Time64MicrosecondType>(a, i),
            };
            or_number(time(v, u), v)
        }
        DataType::Timestamp(u, _) => {
            let v = match u {
                TimeUnit::Second => at::<TimestampSecondType>(a, i),
                TimeUnit::Millisecond => at::<TimestampMillisecondType>(a, i),
                TimeUnit::Microsecond => at::<TimestampMicrosecondType>(a, i),
                TimeUnit::Nanosecond => at::<TimestampNanosecondType>(a, i),
            };
            or_number(timestamp(v, u), v)
        }
        DataType::Interval(IntervalUnit::DayTime) => {
            let v = at::<IntervalDayTimeType>(a, i);
            // The parquet crate reads an interval's days and milliseconds but not its months.
            text(format!(
                "{} days {} ms (months not read)",
                v.days, v.milliseconds as u32
            ))
        }
        DataType::Utf8 => {
            ToSqlOutput::Borrowed(ValueRef::Text(a.as_string::<i32>().value(i).as_bytes()))
        }
        DataType::Utf8View => {
            ToSqlOutput::Borrowed(ValueRef::Text(a.as_string_view().value(i).as_bytes()))
        }
        DataType::Binary => bytes(a.as_binary::<i32>().value(i), how),
        DataType::BinaryView => bytes(a.as_binary_view().value(i), how),
        DataType::FixedSizeBinary(_) => bytes(a.as_fixed_size_binary().value(i), how),
        _ => {
            let mut s = String::new();
            json(&mut s, a, i);
            text(s)
        }
    }
}

fn quoted(out: &mut String, s: &str) {
    out.push_str(&serde_json::Value::from(s).to_string());
}

fn items(out: &mut String, a: &dyn Array) {
    out.push('[');
    for i in 0..a.len() {
        if i > 0 {
            out.push(',');
        }
        json(out, a, i);
    }
    out.push(']');
}

/// Row `i` of `a` as JSON, a struct's fields in the file's order.
fn json(out: &mut String, a: &dyn Array, i: usize) {
    if a.is_null(i) {
        out.push_str("null");
        return;
    }
    match a.data_type() {
        DataType::Boolean => out.push_str(if a.as_boolean().value(i) {
            "true"
        } else {
            "false"
        }),
        DataType::Struct(fields) => {
            out.push('{');
            for (n, (f, c)) in fields.iter().zip(a.as_struct().columns()).enumerate() {
                if n > 0 {
                    out.push(',');
                }
                quoted(out, f.name());
                out.push(':');
                json(out, c, i);
            }
            out.push('}');
        }
        DataType::List(_) => items(out, &a.as_list::<i32>().value(i)),
        DataType::LargeList(_) => items(out, &a.as_list::<i64>().value(i)),
        DataType::FixedSizeList(..) => items(out, &a.as_fixed_size_list().value(i)),
        DataType::Map(..) => {
            let entries = a.as_map().value(i);
            let (keys, values) = (entries.column(0), entries.column(1));
            out.push('{');
            for n in 0..entries.len() {
                if n > 0 {
                    out.push(',');
                }
                // JSON's names are text.
                let mut key = String::new();
                json(&mut key, keys, n);
                if key.starts_with('"') {
                    out.push_str(&key);
                } else {
                    quoted(out, &key);
                }
                out.push(':');
                json(out, values, n);
            }
            out.push('}');
        }
        DataType::Union(..) | DataType::Dictionary(..) => {
            quoted(out, "(a type Ferry can't show)");
        }
        _ => match value(a, i, Bytes::Name) {
            ToSqlOutput::Owned(Value::Integer(v)) => {
                let _ = write!(out, "{v}");
            }
            // JSON has no infinity.
            ToSqlOutput::Owned(Value::Real(v)) if v.is_finite() => {
                let _ = write!(out, "{v}");
            }
            ToSqlOutput::Owned(Value::Real(v)) => quoted(out, &v.to_string()),
            ToSqlOutput::Owned(Value::Text(s)) => quoted(out, &s),
            ToSqlOutput::Borrowed(ValueRef::Text(b)) => quoted(out, &String::from_utf8_lossy(b)),
            ToSqlOutput::Borrowed(ValueRef::Blob(b)) => {
                let mut hex = String::with_capacity(b.len().saturating_mul(2));
                for b in b {
                    let _ = write!(hex, "{b:02x}");
                }
                quoted(out, &hex);
            }
            _ => out.push_str("null"),
        },
    }
}

/// A column's type as Ferry shows it.
pub fn type_name(t: &DataType, how: Bytes) -> String {
    let mut s = String::new();
    name(&mut s, t, how);
    if s.len() > TYPE_MAX {
        let mut end = TYPE_MAX;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push('…');
    }
    s
}

fn name(out: &mut String, t: &DataType, how: Bytes) {
    // Cut there anyway: a file may nest thousands.
    if out.len() > TYPE_MAX {
        return;
    }
    let field = |out: &mut String, f: &Field| name(out, f.data_type(), Bytes::Plain);
    let _ = match t {
        DataType::Boolean => write!(out, "BOOLEAN"),
        DataType::Float16 => write!(out, "FLOAT16"),
        DataType::Float32 => write!(out, "FLOAT"),
        DataType::Float64 => write!(out, "DOUBLE"),
        DataType::Decimal32(p, s)
        | DataType::Decimal64(p, s)
        | DataType::Decimal128(p, s)
        | DataType::Decimal256(p, s) => write!(out, "DECIMAL({p},{s})"),
        DataType::Date32 => write!(out, "DATE"),
        DataType::Time32(_) | DataType::Time64(_) => write!(out, "TIME"),
        DataType::Timestamp(_, None) => write!(out, "TIMESTAMP"),
        DataType::Timestamp(_, Some(_)) => write!(out, "TIMESTAMP UTC"),
        DataType::Interval(_) => write!(out, "INTERVAL"),
        DataType::Utf8 | DataType::Utf8View => write!(out, "STRING"),
        DataType::Binary | DataType::BinaryView if how == Bytes::Name => write!(out, "ENUM"),
        DataType::Binary | DataType::BinaryView => write!(out, "BYTES"),
        DataType::FixedSizeBinary(16) if how == Bytes::Uuid => write!(out, "UUID"),
        DataType::FixedSizeBinary(n) => write!(out, "BYTES({n})"),
        DataType::List(f) | DataType::LargeList(f) | DataType::FixedSizeList(f, _) => {
            out.push_str("LIST<");
            field(out, f);
            write!(out, ">")
        }
        DataType::Map(f, _) => {
            out.push_str("MAP<");
            if let DataType::Struct(kv) = f.data_type() {
                for (i, f) in kv.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    field(out, f);
                }
            }
            write!(out, ">")
        }
        DataType::Struct(fields) => {
            out.push_str("STRUCT<");
            for (i, f) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                if out.len() > TYPE_MAX {
                    break;
                }
                let _ = write!(out, "{}: ", f.name());
                field(out, f);
            }
            write!(out, ">")
        }
        t => write!(out, "{}", t.to_string().to_uppercase()),
    };
}

/// The type SQLite compares the column's values by. The name Ferry shows wouldn't do: SQLite
/// reads "TIMESTAMP" as a number's, and compares `'2026'` with it as one.
pub fn affinity(t: &DataType, how: Bytes) -> &'static str {
    match t {
        DataType::Boolean
        | DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32 => "INTEGER",
        DataType::Float16 | DataType::Float32 | DataType::Float64 => "REAL",
        DataType::UInt64
        | DataType::Decimal32(..)
        | DataType::Decimal64(..)
        | DataType::Decimal128(..)
        | DataType::Decimal256(..) => "NUMERIC",
        DataType::Binary | DataType::BinaryView | DataType::FixedSizeBinary(_)
            if how == Bytes::Plain =>
        {
            "BLOB"
        }
        _ => "TEXT",
    }
}

/// Whether some of the column's numbers may be text, as they have more digits than one holds: to
/// be sorted among the numbers rather than after them.
pub fn long_numbers(t: &DataType) -> bool {
    match t {
        DataType::UInt64 => true,
        DataType::Decimal32(p, _)
        | DataType::Decimal64(p, _)
        | DataType::Decimal128(p, _)
        | DataType::Decimal256(p, _) => usize::from(*p) > EXACT,
        _ => false,
    }
}
