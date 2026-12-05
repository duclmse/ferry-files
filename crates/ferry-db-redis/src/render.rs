//! Redis replies as the grid shows them.

use ferry_db_protocol::export::Val;
use ferry_db_protocol::{sniff, Cell, Full, CUT};
use redis::Value;

/// A value, turned into what the grid shows.
#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Null,
    Int(String),
    Num(String),
    Text(String),
    Bytes(Vec<u8>),
}

impl V {
    pub fn cell(&self) -> Cell {
        match self {
            V::Null => Cell::Null,
            V::Int(v) => Cell::Int { v: v.clone() },
            V::Num(v) => Cell::Float { v: v.clone() },
            V::Text(s) => Cell::text(s),
            V::Bytes(b) => Cell::bytes(b),
        }
    }

    pub fn full(&self) -> Full {
        match self {
            V::Null => Full::text(""),
            V::Int(s) | V::Num(s) | V::Text(s) => Full::text(s),
            V::Bytes(b) => Full::bytes(b),
        }
    }

    pub fn val(self) -> Val {
        match self {
            V::Null => Val::Null,
            V::Int(s) | V::Num(s) => Val::Num(s),
            V::Text(s) => Val::Text(s),
            V::Bytes(b) => Val::Bytes(b),
        }
    }
}

/// Bytes as text when they are text.
pub fn bytes(b: &[u8]) -> V {
    match std::str::from_utf8(b) {
        Ok(s) => V::Text(s.to_string()),
        Err(_) => V::Bytes(b.to_vec()),
    }
}

/// A float as Redis writes it, with ".0" on a whole one so it reads as a float.
fn num(f: f64) -> String {
    let s = f.to_string();
    if s.bytes().all(|c| c.is_ascii_digit() || c == b'-') {
        s + ".0"
    } else {
        s
    }
}

/// A reply that isn't a list of things, as one value. A list is written out as JSON.
pub fn scalar(v: &Value) -> V {
    match v {
        Value::Nil => V::Null,
        Value::Int(i) => V::Int(i.to_string()),
        Value::BulkString(b) => bytes(b),
        Value::SimpleString(s) => V::Text(s.clone()),
        Value::Okay => V::Text("OK".into()),
        Value::Double(f) => V::Num(num(*f)),
        Value::Boolean(b) => V::Int(if *b { "1" } else { "0" }.into()),
        Value::VerbatimString { text, .. } => V::Text(text.clone()),
        Value::BigNumber(n) => V::Int(String::from_utf8_lossy(n).into_owned()),
        Value::Attribute { data, .. } => scalar(data),
        Value::ServerError(e) => V::Text(match e.details() {
            Some(d) => format!("{} {d}", e.code()),
            None => e.code().to_string(),
        }),
        Value::Array(_) | Value::Set(_) | Value::Map(_) | Value::Push { .. } => V::Text(json(v)),
        // A kind of reply newer than this driver.
        other => V::Text(format!("{other:?}")),
    }
}

fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Text in JSON: bytes that aren't text are written as \xHH, as redis-cli shows them.
pub fn json_bytes(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => quoted(s),
        Err(_) => {
            let s: String = b
                .iter()
                .map(|&c| {
                    if c.is_ascii_graphic() || c == b' ' {
                        (c as char).to_string()
                    } else {
                        format!("\\x{c:02x}")
                    }
                })
                .collect();
            quoted(&s)
        }
    }
}

/// A reply as JSON.
pub fn json(v: &Value) -> String {
    match v {
        Value::Nil => "null".into(),
        Value::Int(i) => i.to_string(),
        Value::Double(f) if f.is_finite() => num(*f),
        Value::Double(f) => quoted(&f.to_string()),
        Value::Boolean(b) => b.to_string(),
        Value::BulkString(b) => json_bytes(b),
        Value::Array(items) | Value::Set(items) | Value::Push { data: items, .. } => {
            let parts: Vec<String> = items.iter().map(json).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Map(pairs) => {
            let parts: Vec<String> = pairs
                .iter()
                .map(|(k, v)| format!("{}: {}", key_text(k), json(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Attribute { data, .. } => json(data),
        other => match scalar(other) {
            V::Int(s) => s,
            V::Num(s) => s,
            V::Text(s) => quoted(&s),
            V::Bytes(b) => json_bytes(&b),
            V::Null => "null".into(),
        },
    }
}

/// A map's key, which JSON writes as a string.
fn key_text(k: &Value) -> String {
    match k {
        Value::BulkString(b) => json_bytes(b),
        Value::SimpleString(s) => quoted(s),
        other => quoted(&json(other)),
    }
}

/// The start of a string value read with GETRANGE, as the grid shows it: `len` is its whole
/// length.
pub fn string_head(head: &[u8], len: usize) -> Cell {
    let text = match std::str::from_utf8(head) {
        Ok(s) => Some(s),
        // Cut inside a character: the part before it.
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&head[..e.valid_up_to()]).ok(),
        Err(_) => None,
    };
    match text {
        Some(s) if len > s.len() => Cell::Text {
            v: s.to_string(),
            len: Some(len),
        },
        Some(s) => Cell::text(s),
        None => Cell::Bytes {
            len,
            mime: sniff(head).map(Into::into),
        },
    }
}

/// How many bytes of a string the grid reads.
pub const HEAD: usize = CUT;

/// The elements of a reply that's a list (or a map, as its pairs), else none.
pub fn items(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(items) | Value::Set(items) | Value::Push { data: items, .. } => items.clone(),
        Value::Map(pairs) => pairs
            .iter()
            .flat_map(|(k, v)| [k.clone(), v.clone()])
            .collect(),
        Value::Attribute { data, .. } => items(data),
        _ => Vec::new(),
    }
}

/// Pairs from a reply that's a flat list (RESP2's HGETALL, ZRANGE … WITHSCORES), a list of
/// pairs (RESP3's ZRANGE … WITHSCORES) or a map (RESP3's HGETALL).
pub fn pairs(v: &Value) -> Vec<(Value, Value)> {
    match v {
        Value::Map(p) => p.clone(),
        Value::Attribute { data, .. } => pairs(data),
        _ => {
            let all = items(v);
            if all
                .iter()
                .all(|x| matches!(x, Value::Array(p) if p.len() == 2))
                && !all.is_empty()
            {
                all.into_iter()
                    .filter_map(|x| match x {
                        Value::Array(mut p) => {
                            let b = p.pop()?;
                            let a = p.pop()?;
                            Some((a, b))
                        }
                        _ => None,
                    })
                    .collect()
            } else {
                all.chunks(2)
                    .filter(|c| c.len() == 2)
                    .map(|c| (c[0].clone(), c[1].clone()))
                    .collect()
            }
        }
    }
}

/// A collection's value as JSON: `{"field": "value"}` for a hash, `[["member", 1.5]]` for a
/// sorted set, a list for the rest. `more` adds a last "…" to say that isn't all of it.
pub fn collection(kind: &str, reply: &Value, more: bool) -> String {
    let mut parts: Vec<String> = match kind {
        "hash" => pairs(reply)
            .iter()
            .map(|(k, v)| format!("{}: {}", key_text(k), json(v)))
            .collect(),
        "zset" => pairs(reply)
            .iter()
            .map(|(m, s)| format!("[{}, {}]", json(m), score(s)))
            .collect(),
        _ => items(reply).iter().map(json).collect(),
    };
    if more {
        parts.push("…".into());
    }
    if kind == "hash" {
        format!("{{{}}}", parts.join(", "))
    } else {
        format!("[{}]", parts.join(", "))
    }
}

/// A sorted set's score, which RESP2 sends as text.
fn score(v: &Value) -> String {
    match v {
        Value::BulkString(b) => {
            let s = String::from_utf8_lossy(b);
            match s.parse::<f64>() {
                Ok(f) if f.is_finite() => num(f),
                _ => quoted(&s),
            }
        }
        other => json(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bulk(s: &str) -> Value {
        Value::BulkString(s.as_bytes().to_vec())
    }

    #[test]
    fn replies_are_written_as_json() {
        let v = Value::Array(vec![bulk("a\"b"), Value::Int(2), Value::Nil]);
        assert_eq!(json(&v), r#"["a\"b", 2, null]"#);
        let m = Value::Map(vec![(bulk("f"), bulk("v"))]);
        assert_eq!(json(&m), r#"{"f": "v"}"#);
        assert_eq!(json_bytes(b"\xffa"), r#""\\xffa""#);
        assert_eq!(json_bytes(b"\x00a"), r#""\u0000a""#);
        assert_eq!(scalar(&Value::Double(2.0)), V::Num("2.0".into()));
    }

    #[test]
    fn collections_read_the_same_from_either_protocol() {
        let resp2 = Value::Array(vec![bulk("m"), bulk("1.5"), bulk("n"), bulk("2")]);
        let resp3 = Value::Array(vec![
            Value::Array(vec![bulk("m"), Value::Double(1.5)]),
            Value::Array(vec![bulk("n"), Value::Double(2.0)]),
        ]);
        assert_eq!(
            collection("zset", &resp2, false),
            r#"[["m", 1.5], ["n", 2.0]]"#
        );
        assert_eq!(
            collection("zset", &resp3, true),
            r#"[["m", 1.5], ["n", 2.0], …]"#
        );
        let h2 = Value::Array(vec![bulk("f"), bulk("v")]);
        let h3 = Value::Map(vec![(bulk("f"), bulk("v"))]);
        assert_eq!(
            collection("hash", &h2, false),
            collection("hash", &h3, false)
        );
        assert_eq!(
            collection("list", &Value::Array(vec![bulk("x")]), false),
            r#"["x"]"#
        );
    }

    #[test]
    fn a_string_s_head_is_shown_cut() {
        assert_eq!(string_head(b"abc", 3), Cell::text("abc"));
        assert_eq!(
            string_head(b"ab\xc3", 10),
            Cell::Text {
                v: "ab".into(),
                len: Some(10)
            }
        );
        assert!(matches!(
            string_head(b"\xff\xfe", 2),
            Cell::Bytes { len: 2, .. }
        ));
    }
}
