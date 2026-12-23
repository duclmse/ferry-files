//! `###` metadata lines of a `.http` request entry.
//!
//! ```text
//! ### Free-text description
//! ### @name login            (or the legacy form: ### @param name login)
//! ### #tag1 #tag2
//! ```
//!
//! [`crate::client_parser`] finds the `###` lines; this module interprets the
//! text after `###`.

use std::collections::{HashMap, HashSet};

/// One interpreted `###` line.
#[derive(Debug, PartialEq, Clone)]
pub enum MetadataSegment<'a> {
    Description(&'a str),
    Param { name: &'a str, value: &'a str },
    Hashtag(&'a str),
}

/// The metadata block in front of a request.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Metadata<'a> {
    pub description: Vec<&'a str>,
    pub hashtags: HashSet<&'a str>,
    pub params: HashMap<&'a str, &'a str>,
}

impl<'a> Metadata<'a> {
    /// Add the segments of one `###` line (a later `@name` wins).
    pub fn add(&mut self, segments: Vec<MetadataSegment<'a>>) {
        for seg in segments {
            match seg {
                MetadataSegment::Description(d) => self.description.push(d),
                MetadataSegment::Param { name, value } => {
                    self.params.insert(name, value);
                }
                MetadataSegment::Hashtag(t) => {
                    self.hashtags.insert(t);
                }
            }
        }
    }

    /// `true` when no `###` line contributed anything.
    pub fn is_empty(&self) -> bool {
        self.description.is_empty() && self.hashtags.is_empty() && self.params.is_empty()
    }
}

/// Split off the first run of spaces/tabs; `None` if `s` does not start with one.
fn after_spaces(s: &str) -> Option<&str> {
    let rest = s.trim_start_matches([' ', '\t']);
    (rest.len() < s.len()).then_some(rest)
}

/// `@param name value` or `@name value`. Both become `Param { name, value }`.
///
/// The legacy form is tried first so that `@param foo bar` yields name `foo`,
/// not `param`.
pub(crate) fn parse_param(text: &str) -> Option<MetadataSegment<'_>> {
    let body = text.strip_prefix('@')?;
    if let Some(rest) = body.strip_prefix("param").and_then(after_spaces) {
        let name_len = rest.find(char::is_whitespace).unwrap_or(rest.len());
        if name_len > 0
            && let Some(value) = after_spaces(&rest[name_len..])
        {
            return Some(MetadataSegment::Param {
                name: &rest[..name_len],
                value: value.trim(),
            });
        }
    }
    let name_len = body
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(body.len());
    if name_len == 0 {
        return None;
    }
    let value = after_spaces(&body[name_len..])?;
    Some(MetadataSegment::Param {
        name: &body[..name_len],
        value: value.trim(),
    })
}

/// `#tag [#tag ...]` (ASCII letters and digits). `None` if any word is not a tag.
fn parse_hashtags(text: &str) -> Option<Vec<MetadataSegment<'_>>> {
    let mut tags = Vec::new();
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Some(tags);
        }
        let body = rest.strip_prefix('#')?;
        let len = body
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(body.len());
        if len == 0 {
            return None;
        }
        tags.push(MetadataSegment::Hashtag(&body[..len]));
        rest = &body[len..];
    }
}

/// Interpret the text of one `###` line (everything after `###`).
///
/// Only `@name value` / `@param name value` and `#tag [#tag...]` filling the
/// whole line are directives; anything else (including `@` / `#` mid-text,
/// e.g. `contact a@b.com` or `/@user/posts`) is a free-text description.
pub fn parse_line_text(text: &str) -> Vec<MetadataSegment<'_>> {
    let text = text.trim();
    if text.is_empty() || text.chars().all(|c| c == '#') {
        return vec![];
    }
    if text.starts_with('@')
        && let Some(seg) = parse_param(text)
    {
        return vec![seg];
    }
    if text.starts_with('#')
        && let Some(tags) = parse_hashtags(text)
    {
        return tags;
    }
    vec![MetadataSegment::Description(text)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(lines: &[&'static str]) -> Metadata<'static> {
        let mut md = Metadata::default();
        for l in lines {
            md.add(parse_line_text(l));
        }
        md
    }

    #[test]
    fn description_param_and_hashtags() {
        let md = block(&[
            "something to describe request",
            "the description is on multiple lines",
            "@param host http://localhost:80",
            "#hashtag",
        ]);
        assert_eq!(
            md.description,
            vec![
                "something to describe request",
                "the description is on multiple lines"
            ]
        );
        assert_eq!(md.params.get("host"), Some(&"http://localhost:80"));
        assert!(md.hashtags.contains("hashtag"));
    }

    #[test]
    fn param_forms() {
        assert_eq!(
            parse_param("@param name value here"),
            Some(MetadataSegment::Param {
                name: "name",
                value: "value here"
            })
        );
        assert_eq!(
            parse_param("@name login"),
            Some(MetadataSegment::Param {
                name: "name",
                value: "login"
            })
        );
        // `@param x` has no value: the short form takes over (`param` = `x`).
        assert_eq!(
            parse_param("@param x"),
            Some(MetadataSegment::Param {
                name: "param",
                value: "x"
            })
        );
        assert_eq!(parse_param("@name"), None);
        assert_eq!(parse_param("@a:b c"), None);
    }

    #[test]
    fn hashtags_and_fallback_to_description() {
        assert_eq!(
            parse_line_text("#auth #json"),
            vec![
                MetadataSegment::Hashtag("auth"),
                MetadataSegment::Hashtag("json")
            ]
        );
        assert_eq!(
            parse_line_text("#a#b"),
            vec![MetadataSegment::Hashtag("a"), MetadataSegment::Hashtag("b")]
        );
        assert_eq!(
            parse_line_text("#a-b"),
            vec![MetadataSegment::Description("#a-b")]
        );
        assert_eq!(
            parse_line_text("contact a@b.com"),
            vec![MetadataSegment::Description("contact a@b.com")]
        );
        assert!(parse_line_text("  ").is_empty());
        assert!(parse_line_text("####").is_empty());
    }

    #[test]
    fn later_param_wins() {
        let md = block(&["@name a", "@name b"]);
        assert_eq!(md.params.get("name"), Some(&"b"));
    }
}
