//! A file or folder as Ferry lists it, the "/a/b" paths it goes by on every device, and the
//! order names are listed in.

use serde::Serialize;
use std::cmp::Ordering;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub size: u64,
    pub mtime: i64,
    /// Marked hidden by the system (macOS UF_HIDDEN, the Windows hidden attribute), apart from a
    /// leading dot.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

impl Entry {
    /// Whether it's hidden: a dot name, or marked hidden by the system.
    pub fn is_hidden(&self) -> bool {
        self.hidden || self.name.starts_with('.')
    }
}

pub fn dirname(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => path[..i].into(),
    }
}

pub fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Compares names as people read them, for names already lowercased: "file 9" before "file 10".
/// Equal when they only differ in case (or not at all).
pub fn natural_lower(a: &str, b: &str) -> Ordering {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    loop {
        match (x.get(i), y.get(j)) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let end = |s: &[u8], from: usize| {
                    from + s[from..].iter().take_while(|c| c.is_ascii_digit()).count()
                };
                let (ei, ej) = (end(x, i), end(y, j));
                let (m, n) = (strip_zeros(&x[i..ei]), strip_zeros(&y[j..ej]));
                let o = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if o != Ordering::Equal {
                    return o;
                }
                (i, j) = (ei, ej);
            }
            _ => {
                let (c, d) = (a[i..].chars().next(), b[j..].chars().next());
                let o = c.cmp(&d);
                if o != Ordering::Equal {
                    return o;
                }
                i += c.map_or(1, char::len_utf8);
                j += d.map_or(1, char::len_utf8);
            }
        }
    }
}

fn strip_zeros(s: &[u8]) -> &[u8] {
    let z = s.iter().take_while(|c| **c == b'0').count();
    &s[z..]
}

/// Compares names as people read them: ignoring case, numbers by value ("file 9" before
/// "file 10"), and names differing only in case in a fixed order.
pub fn name_order(a: &str, b: &str) -> Ordering {
    natural_lower(&a.to_lowercase(), &b.to_lowercase()).then_with(|| a.cmp(b))
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// The order `Device::listdir` gives: folders first, then by name (`name_order`: ignoring
/// case, numbers by value).
pub fn sort_listing(entries: &mut [Entry]) {
    entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| name_order(&a.name, &b.name)));
}
