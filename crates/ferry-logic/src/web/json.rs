//! The JSON the page is answered with, written by hand: serde_json was a tenth of the module
//! for what is only ever written, never read.

use std::fmt::{self, Write};

/// A JSON value. A number is kept as its own type writes it, so an `f32` stays as short as
/// it was read (`8.43`, not `8.430000305175781`).
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(&'static str, Json)>),
}

/// An object: `obj! { "key" => value, … }`, each value anything that converts into `Json`.
macro_rules! obj {
    ($($k:literal => $v:expr),* $(,)?) => {
        $crate::web::json::Json::Obj(vec![$(($k, $crate::web::json::Json::from($v))),*])
    };
}
pub(crate) use obj;

impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Json::Null => f.write_str("null"),
            Json::Bool(b) => write!(f, "{b}"),
            Json::Num(n) => f.write_str(n),
            Json::Str(s) => string(f, s),
            Json::Arr(a) => {
                f.write_char('[')?;
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    write!(f, "{v}")?;
                }
                f.write_char(']')
            }
            Json::Obj(o) => {
                f.write_char('{')?;
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    string(f, k)?;
                    write!(f, ":{v}")?;
                }
                f.write_char('}')
            }
        }
    }
}

fn string(f: &mut fmt::Formatter<'_>, s: &str) -> fmt::Result {
    f.write_char('"')?;
    let mut plain = 0;
    for (i, c) in s.char_indices() {
        let esc = match c {
            '"' => "\\\"",
            '\\' => "\\\\",
            '\n' => "\\n",
            '\r' => "\\r",
            '\t' => "\\t",
            c if c < ' ' => "",
            _ => continue,
        };
        f.write_str(&s[plain..i])?;
        if esc.is_empty() {
            write!(f, "\\u{:04x}", c as u32)?;
        } else {
            f.write_str(esc)?;
        }
        plain = i + c.len_utf8();
    }
    f.write_str(&s[plain..])?;
    f.write_char('"')
}

macro_rules! whole_numbers {
    ($($t:ty),*) => {$(
        impl From<$t> for Json {
            fn from(n: $t) -> Json {
                Json::Num(n.to_string())
            }
        }
    )*};
}
whole_numbers!(u16, u32, u64, usize, i64);

macro_rules! fractions {
    ($($t:ty),*) => {$(
        impl From<$t> for Json {
            /// JSON has no infinities or NaN: they're null.
            fn from(n: $t) -> Json {
                if n.is_finite() {
                    Json::Num(n.to_string())
                } else {
                    Json::Null
                }
            }
        }
    )*};
}
fractions!(f32, f64);

impl From<bool> for Json {
    fn from(b: bool) -> Json {
        Json::Bool(b)
    }
}

impl From<String> for Json {
    fn from(s: String) -> Json {
        Json::Str(s)
    }
}

impl From<&str> for Json {
    fn from(s: &str) -> Json {
        Json::Str(s.into())
    }
}

impl From<&String> for Json {
    fn from(s: &String) -> Json {
        Json::Str(s.clone())
    }
}

impl<T: Into<Json>> From<Option<T>> for Json {
    fn from(o: Option<T>) -> Json {
        o.map_or(Json::Null, Into::into)
    }
}

impl<T: Into<Json>> From<Vec<T>> for Json {
    fn from(v: Vec<T>) -> Json {
        Json::Arr(v.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<Json> + Clone> From<&[T]> for Json {
    fn from(v: &[T]) -> Json {
        Json::Arr(v.iter().cloned().map(Into::into).collect())
    }
}

impl<T: Into<Json>, const N: usize> From<[T; N]> for Json {
    fn from(v: [T; N]) -> Json {
        Json::Arr(v.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<Json>> FromIterator<T> for Json {
    fn from_iter<I: IntoIterator<Item = T>>(it: I) -> Json {
        Json::Arr(it.into_iter().map(Into::into).collect())
    }
}

/// `j` read back by serde_json, for tests to compare with `json!`.
#[cfg(test)]
pub fn parsed(j: &Json) -> serde_json::Value {
    serde_json::from_str(&j.to_string()).expect("valid JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn writes_what_serde_json_reads_back() {
        let j = obj! {
            "s" => "a\"b\\c\nd\u{1}é",
            "n" => vec![Json::from(1u64), (-2i64).into(), 8.43f32.into(), 0.5f64.into(), f64::NAN.into()],
            "o" => Some(true),
            "z" => None::<bool>,
            "e" => Json::Arr(vec![]),
        };
        assert_eq!(
            j.to_string(),
            r#"{"s":"a\"b\\c\nd\u0001é","n":[1,-2,8.43,0.5,null],"o":true,"z":null,"e":[]}"#
        );
        assert_eq!(
            parsed(&j),
            json!({"s": "a\"b\\c\nd\u{1}é", "n": [1, -2, 8.43, 0.5, null], "o": true, "z": null, "e": []})
        );
    }
}
