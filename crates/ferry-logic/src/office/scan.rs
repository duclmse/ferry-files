//! A small pull scanner for the XML of Office files: tags and text one after another, without
//! building anything, so a sheet of millions of cells reads in one pass. Names come without their
//! prefix (`w:p` is `p`). It trusts the XML to be well formed, as Office writes it, and skips
//! what it doesn't understand.

use crate::books::xml::{local, unescape};

pub enum Ev<'a> {
    Open {
        name: &'a str,
        /// The attributes as written: read them with `attr`.
        attrs: &'a str,
        empty: bool,
    },
    Close(&'a str),
    /// Text as written (entities not decoded).
    Text(&'a str),
    /// Text from a CDATA section: used as it is.
    Raw(&'a str),
}

pub struct Scan<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Scan<'a> {
    pub fn new(s: &'a str) -> Scan<'a> {
        Scan { s, i: 0 }
    }
}

impl<'a> Iterator for Scan<'a> {
    type Item = Ev<'a>;

    fn next(&mut self) -> Option<Ev<'a>> {
        let s = self.s;
        loop {
            if self.i >= s.len() {
                return None;
            }
            let rest = &s[self.i..];
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                self.i += end;
                return Some(Ev::Text(&rest[..end]));
            }
            // Comments, instructions and declarations are skipped.
            let skip =
                |pat: &str, from: usize| rest[from..].find(pat).map(|k| k + from + pat.len());
            if rest.starts_with("<!--") {
                self.i += skip("-->", 4).unwrap_or(rest.len());
                continue;
            }
            if let Some(body) = rest.strip_prefix("<![CDATA[") {
                let end = body.find("]]>").unwrap_or(body.len());
                self.i += 9 + end + 3.min(body.len() - end);
                return Some(Ev::Raw(&body[..end]));
            }
            if rest.starts_with("<?") {
                self.i += skip("?>", 2).unwrap_or(rest.len());
                continue;
            }
            if rest.starts_with("<!") {
                self.i += skip(">", 2).unwrap_or(rest.len());
                continue;
            }
            // A tag ends at the first `>` outside quotes.
            let mut quote = None;
            let mut end = rest.len();
            for (k, b) in rest.bytes().enumerate().skip(1) {
                match (quote, b) {
                    (None, b'"' | b'\'') => quote = Some(b),
                    (Some(q), b) if b == q => quote = None,
                    (None, b'>') => {
                        end = k;
                        break;
                    }
                    _ => {}
                }
            }
            self.i += (end + 1).min(rest.len());
            let inner = &rest[1..end.max(1)];
            if let Some(name) = inner.strip_prefix('/') {
                return Some(Ev::Close(local(name.trim())));
            }
            let (inner, empty) = match inner.strip_suffix('/') {
                Some(i) => (i, true),
                None => (inner, false),
            };
            let cut = inner
                .find(|c: char| c.is_whitespace())
                .unwrap_or(inner.len());
            return Some(Ev::Open {
                name: local(&inner[..cut]),
                attrs: &inner[cut..],
                empty,
            });
        }
    }
}

/// The value of the attribute `key` (its prefix not counted: `r:id` is `id`) in a tag's
/// attributes, entities decoded.
pub fn attr(attrs: &str, key: &str) -> Option<String> {
    let mut rest = attrs;
    loop {
        rest = rest.trim_start();
        let eq = rest.find('=')?;
        let name = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let q = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let body = &after[1..];
        let close = body.find(q)?;
        if local(name) == key {
            return Some(unescape(&body[..close]));
        }
        rest = &body[close + 1..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_tags_text_and_attributes() {
        let xml = r#"<?xml version="1.0"?><a:x k="1 > 0" w:val='q&amp;'><y/>t&lt;<!-- c --></a:x>"#;
        let mut it = Scan::new(xml);
        match it.next() {
            Some(Ev::Open { name, attrs, empty }) => {
                assert_eq!((name, empty), ("x", false));
                assert_eq!(attr(attrs, "k").as_deref(), Some("1 > 0"));
                assert_eq!(attr(attrs, "val").as_deref(), Some("q&"));
                assert_eq!(attr(attrs, "nope"), None);
            }
            _ => panic!("open"),
        }
        assert!(matches!(
            it.next(),
            Some(Ev::Open {
                name: "y",
                empty: true,
                ..
            })
        ));
        assert!(matches!(it.next(), Some(Ev::Text("t&lt;"))));
        assert!(matches!(it.next(), Some(Ev::Close("x"))));
        assert!(it.next().is_none());
    }
}
