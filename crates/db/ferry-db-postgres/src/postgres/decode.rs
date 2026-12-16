//! Values as PostgreSQL sends them in binary, as the text the grid shows.

use super::*;

// Type oids, from pg_type.dat.
pub(super) const BOOL: u32 = 16;

pub(super) const BYTEA: u32 = 17;

pub(super) const CHAR: u32 = 18;

pub(super) const NAME: u32 = 19;

pub(super) const INT8: u32 = 20;

pub(super) const INT2: u32 = 21;

pub(super) const INT4: u32 = 23;

pub(super) const TEXT: u32 = 25;

pub(super) const OID: u32 = 26;

pub(super) const TID: u32 = 27;

pub(super) const XID: u32 = 28;

pub(super) const CID: u32 = 29;

pub(super) const JSON: u32 = 114;

pub(super) const XML: u32 = 142;

pub(super) const POINT: u32 = 600;

pub(super) const CIDR: u32 = 650;

pub(super) const FLOAT4: u32 = 700;

pub(super) const FLOAT8: u32 = 701;

pub(super) const UNKNOWN: u32 = 705;

pub(super) const MACADDR8: u32 = 774;

pub(super) const MONEY: u32 = 790;

pub(super) const MACADDR: u32 = 829;

pub(super) const INET: u32 = 869;

pub(super) const BPCHAR: u32 = 1042;

pub(super) const VARCHAR: u32 = 1043;

pub(super) const DATE: u32 = 1082;

pub(super) const TIME: u32 = 1083;

pub(super) const TIMESTAMP: u32 = 1114;

pub(super) const TIMESTAMPTZ: u32 = 1184;

pub(super) const INTERVAL: u32 = 1186;

pub(super) const TIMETZ: u32 = 1266;

pub(super) const NUMERIC: u32 = 1700;

pub(super) const RECORD: u32 = 2249;

pub(super) const VOID: u32 = 2278;

pub(super) const UUID: u32 = 2950;

pub(super) const PG_LSN: u32 = 3220;

pub(super) const JSONB: u32 = 3802;

pub(super) fn value(ty: &Type, raw: Option<&[u8]>) -> V {
    match raw {
        None => V::Null,
        Some(b) => decode(ty, b).unwrap_or_else(|| V::Bytes(b.to_vec())),
    }
}

pub(super) fn be<const N: usize>(b: &[u8]) -> Option<[u8; N]> {
    b.try_into().ok()
}

/// A value of type `ty` in Postgres's binary format, as text the way Postgres writes it. None
/// when the type isn't one known here, or the bytes aren't what it should be.
pub(super) fn decode(ty: &Type, b: &[u8]) -> Option<V> {
    let text = |b: &[u8]| String::from_utf8(b.to_vec()).ok();
    Some(match ty.oid() {
        BOOL => V::Text(if *b.first()? != 0 { "true" } else { "false" }.into()),
        INT2 => V::Int(i16::from_be_bytes(be(b)?).to_string()),
        INT4 => V::Int(i32::from_be_bytes(be(b)?).to_string()),
        INT8 => V::Int(i64::from_be_bytes(be(b)?).to_string()),
        OID | XID | CID => V::Int(u32::from_be_bytes(be(b)?).to_string()),
        FLOAT4 => V::Num(float(f32::from_be_bytes(be(b)?) as f64, || {
            f32::from_be_bytes(be(b).unwrap_or_default()).to_string()
        })),
        FLOAT8 => {
            let f = f64::from_be_bytes(be(b)?);
            V::Num(float(f, || f.to_string()))
        }
        NUMERIC => V::Num(numeric(b)?),
        MONEY => {
            let c = i64::from_be_bytes(be(b)?);
            let sign = if c < 0 { "-" } else { "" };
            let c = c.unsigned_abs();
            V::Num(format!("{sign}{}.{:02}", c / 100, c % 100))
        }
        TEXT | VARCHAR | BPCHAR | NAME | UNKNOWN | JSON | XML => V::Text(text(b)?),
        JSONB => V::Text(text(b.strip_prefix(&[1])?)?),
        CHAR => V::Text(text(b)?),
        BYTEA => V::Bytes(b.to_vec()),
        UUID => {
            let h = hex(b);
            if h.len() != 32 {
                return None;
            }
            V::Text(format!(
                "{}-{}-{}-{}-{}",
                &h[..8],
                &h[8..12],
                &h[12..16],
                &h[16..20],
                &h[20..]
            ))
        }
        DATE => V::Text(date(i32::from_be_bytes(be(b)?))),
        TIME => V::Text(time(i64::from_be_bytes(be(b)?))),
        TIMETZ => {
            let us = i64::from_be_bytes(be(&b[..8.min(b.len())])?);
            // Seconds west of UTC.
            let zone = -i32::from_be_bytes(be(b.get(8..12)?)?);
            V::Text(format!("{}{}", time(us), offset(zone)))
        }
        TIMESTAMP => V::Text(timestamp(i64::from_be_bytes(be(b)?), "")),
        TIMESTAMPTZ => V::Text(timestamp(i64::from_be_bytes(be(b)?), "+00")),
        INTERVAL => V::Text(interval(
            i64::from_be_bytes(be(b.get(..8)?)?),
            i32::from_be_bytes(be(b.get(8..12)?)?),
            i32::from_be_bytes(be(b.get(12..16)?)?),
        )),
        INET | CIDR => V::Text(inet(b, ty.oid() == CIDR)?),
        MACADDR | MACADDR8 => {
            if b.len() != 6 && b.len() != 8 {
                return None;
            }
            V::Text(
                b.iter()
                    .map(|x| format!("{x:02x}"))
                    .collect::<Vec<_>>()
                    .join(":"),
            )
        }
        TID => {
            let block = u32::from_be_bytes(be(b.get(..4)?)?);
            let off = u16::from_be_bytes(be(b.get(4..6)?)?);
            V::Text(format!("({block},{off})"))
        }
        POINT => {
            let x = f64::from_be_bytes(be(b.get(..8)?)?);
            let y = f64::from_be_bytes(be(b.get(8..16)?)?);
            V::Text(format!("({x},{y})"))
        }
        PG_LSN => {
            let l = u64::from_be_bytes(be(b)?);
            V::Text(format!("{:X}/{:X}", l >> 32, l & 0xffff_ffff))
        }
        VOID => V::Text(String::new()),
        RECORD => V::Text(record(b, None)?),
        _ => match ty.kind() {
            Kind::Domain(inner) => return decode(inner, b),
            Kind::Enum(_) => V::Text(text(b)?),
            Kind::Array(elem) => V::Text(array(elem, b)?),
            Kind::Composite(fields) => {
                let types: Vec<Type> = fields.iter().map(|f| f.type_().clone()).collect();
                V::Text(record(b, Some(&types))?)
            }
            // Another type: many (citext, …) are sent as their text. Anything else is bytes.
            Kind::Simple => {
                let s = std::str::from_utf8(b).ok()?;
                if s.chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
                {
                    return None;
                }
                V::Text(s.to_string())
            }
            _ => return None,
        },
    })
}

/// A float as Postgres writes it: NaN, Infinity, -Infinity, or the shortest form that reads back.
pub(super) fn float(f: f64, shortest: impl FnOnce() -> String) -> String {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        shortest()
    }
}

pub(super) fn hex(b: &[u8]) -> String {
    b.iter()
        .fold(String::with_capacity(b.len() * 2), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })
}

/// numeric: its digits in base 10000, a weight (the power of 10000 of the first), a sign and
/// the number of decimal digits after the point.
pub(super) fn numeric(b: &[u8]) -> Option<String> {
    let u16_at = |i: usize| Some(u16::from_be_bytes(be(b.get(i..i + 2)?)?));
    let ndigits = u16_at(0)? as usize;
    let weight = u16_at(2)? as i16 as i32;
    let sign = u16_at(4)?;
    let dscale = u16_at(6)? as usize;
    match sign {
        0xC000 => return Some("NaN".into()),
        0xD000 => return Some("Infinity".into()),
        0xF000 => return Some("-Infinity".into()),
        _ => {}
    }
    let digits = (0..ndigits)
        .map(|i| u16_at(8 + i * 2))
        .collect::<Option<Vec<u16>>>()?;
    let digit = |k: i32| {
        if k >= 0 {
            digits.get(k as usize).copied().unwrap_or(0)
        } else {
            0
        }
    };
    let mut s = String::new();
    if sign == 0x4000 {
        s.push('-');
    }
    if weight < 0 {
        s.push('0');
    } else {
        for k in 0..=weight {
            if k == 0 {
                let _ = write!(s, "{}", digit(k));
            } else {
                let _ = write!(s, "{:04}", digit(k));
            }
        }
    }
    if dscale > 0 {
        let mut frac = String::new();
        let mut k = weight + 1;
        while frac.len() < dscale {
            let _ = write!(frac, "{:04}", digit(k));
            k += 1;
        }
        frac.truncate(dscale);
        s.push('.');
        s.push_str(&frac);
    }
    Some(s)
}

/// Days since 1970-01-01 as a year, month and day (Howard Hinnant's `civil_from_days`).
pub(super) fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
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

/// Days between 1970-01-01 and Postgres's epoch, 2000-01-01.
pub(super) const EPOCH_DAYS: i64 = 10_957;

pub(super) const DAY_US: i64 = 86_400_000_000;

/// A date as "YYYY-MM-DD", and the years before 1 as "… BC". The day after is the time's part.
pub(super) fn ymd(days: i64) -> (String, bool) {
    let (y, m, d) = civil(days + EPOCH_DAYS);
    if y > 0 {
        (format!("{y:04}-{m:02}-{d:02}"), false)
    } else {
        (format!("{:04}-{m:02}-{d:02}", 1 - y), true)
    }
}

pub(super) fn date(days: i32) -> String {
    match days {
        i32::MAX => "infinity".into(),
        i32::MIN => "-infinity".into(),
        d => {
            let (s, bc) = ymd(d as i64);
            if bc {
                format!("{s} BC")
            } else {
                s
            }
        }
    }
}

/// Microseconds as "HH:MM:SS", with the fraction when there is one.
pub(super) fn time(us: i64) -> String {
    let secs = us.div_euclid(1_000_000);
    let frac = us.rem_euclid(1_000_000);
    let mut s = format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60);
    if frac != 0 {
        let f = format!("{frac:06}");
        s.push('.');
        s.push_str(f.trim_end_matches('0'));
    }
    s
}

/// A UTC offset in seconds as "+HH", "+HH:MM" or "+HH:MM:SS".
pub(super) fn offset(secs: i32) -> String {
    let sign = if secs < 0 { '-' } else { '+' };
    let a = secs.unsigned_abs();
    let mut s = format!("{sign}{:02}", a / 3600);
    if !a.is_multiple_of(3600) {
        let _ = write!(s, ":{:02}", a / 60 % 60);
        if !a.is_multiple_of(60) {
            let _ = write!(s, ":{:02}", a % 60);
        }
    }
    s
}

pub(super) fn timestamp(us: i64, zone: &str) -> String {
    match us {
        i64::MAX => "infinity".into(),
        i64::MIN => "-infinity".into(),
        us => {
            let (d, bc) = ymd(us.div_euclid(DAY_US));
            let t = time(us.rem_euclid(DAY_US));
            format!("{d} {t}{zone}{}", if bc { " BC" } else { "" })
        }
    }
}

/// An interval as Postgres writes it by default: "1 year 2 mons 3 days 04:05:06".
pub(super) fn interval(us: i64, days: i32, months: i32) -> String {
    let mut parts: Vec<String> = Vec::new();
    let unit = |n: i64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let (y, m) = (months / 12, months % 12);
    if y != 0 {
        parts.push(unit(y.into(), "year", "years"));
    }
    if m != 0 {
        parts.push(unit(m.into(), "mon", "mons"));
    }
    if days != 0 {
        parts.push(unit(days.into(), "day", "days"));
    }
    if us != 0 || parts.is_empty() {
        let sign = if us < 0 { "-" } else { "" };
        parts.push(format!("{sign}{}", time(us.unsigned_abs() as i64)));
    }
    parts.join(" ")
}

/// inet and cidr: a family, the prefix's bits, whether it's cidr, the address's length, then it.
pub(super) fn inet(b: &[u8], cidr: bool) -> Option<String> {
    let (family, bits, n) = (*b.first()?, *b.get(1)?, *b.get(3)? as usize);
    let addr = b.get(4..4 + n)?;
    let (s, full) = match family {
        2 => (
            std::net::Ipv4Addr::from(<[u8; 4]>::try_from(addr).ok()?).to_string(),
            32,
        ),
        3 => (
            std::net::Ipv6Addr::from(<[u8; 16]>::try_from(addr).ok()?).to_string(),
            128,
        ),
        _ => return None,
    };
    Some(if cidr || bits != full {
        format!("{s}/{bits}")
    } else {
        s
    })
}

/// An element of an array or a field of a row as text, for inside `{…}` or `(…)`.
pub(super) fn element_text(ty: &Type, b: Option<&[u8]>) -> Option<String> {
    Some(match value(ty, b) {
        V::Null => return None,
        V::Int(s) | V::Num(s) | V::Text(s) => s,
        V::Bytes(b) => format!("\\x{}", hex(&b)),
    })
}

/// `s` quoted as inside an array or a row, when it must be.
pub(super) fn quoted(s: &str, special: &[char]) -> String {
    if s.is_empty()
        || s.eq_ignore_ascii_case("NULL")
        || s.chars().any(|c| c.is_whitespace() || special.contains(&c))
    {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

/// An array: its dimensions, then each element, as "{1,2,NULL}" (nested for more dimensions).
pub(super) fn array(elem: &Type, b: &[u8]) -> Option<String> {
    let i32_at = |i: usize| Some(i32::from_be_bytes(be(b.get(i..i + 4)?)?));
    let ndim = i32_at(0)?;
    if ndim == 0 {
        return Some("{}".into());
    }
    if !(1..=6).contains(&ndim) {
        return None;
    }
    let dims = (0..ndim as usize)
        .map(|d| Some(i32_at(12 + d * 8)?.max(0) as usize))
        .collect::<Option<Vec<_>>>()?;
    let mut at = 12 + ndim as usize * 8;
    let total: usize = dims.iter().product();
    let mut items = Vec::with_capacity(total);
    for _ in 0..total {
        let len = i32_at(at)?;
        at += 4;
        if len < 0 {
            items.push("NULL".to_string());
        } else {
            let v = b.get(at..at + len as usize)?;
            at += len as usize;
            let s = element_text(elem, Some(v))?;
            items.push(quoted(&s, &['{', '}', ',', '"', '\\']));
        }
    }
    fn nest(dims: &[usize], items: &mut std::slice::Iter<'_, String>) -> String {
        let parts: Vec<String> = (0..dims[0])
            .map(|_| match dims.len() {
                1 => items.next().cloned().unwrap_or_default(),
                _ => nest(&dims[1..], items),
            })
            .collect();
        format!("{{{}}}", parts.join(","))
    }
    Some(nest(&dims, &mut items.iter()))
}

/// A row value: its fields, each with its type's oid, as "(1,abc,)".
pub(super) fn record(b: &[u8], types: Option<&[Type]>) -> Option<String> {
    let i32_at = |i: usize| Some(i32::from_be_bytes(be(b.get(i..i + 4)?)?));
    let n = i32_at(0)?.max(0) as usize;
    let mut at = 4;
    let mut parts = Vec::with_capacity(n);
    for i in 0..n {
        let oid = i32_at(at)? as u32;
        let len = i32_at(at + 4)?;
        at += 8;
        let ty = types
            .and_then(|t| t.get(i).cloned())
            .or_else(|| Type::from_oid(oid))
            .unwrap_or(Type::BYTEA);
        if len < 0 {
            parts.push(String::new());
        } else {
            let v = b.get(at..at + len as usize)?;
            at += len as usize;
            let s = element_text(&ty, Some(v))?;
            parts.push(quoted(&s, &['(', ')', ',', '"', '\\']));
        }
    }
    Some(format!("({})", parts.join(",")))
}
