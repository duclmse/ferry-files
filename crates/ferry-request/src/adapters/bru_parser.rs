//! Hand-written parser for the Bruno `.bru` file format.
//!
//! The `.bru` format consists of named sections delimited by balanced braces:
//!
//! ```text
//! meta {
//!   name: Get User
//!   seq: 1
//! }
//!
//! get {
//!   url: https://api.example.com/users/{{id}}
//! }
//!
//! headers {
//!   Authorization: Bearer {{token}}
//! }
//! ```
//!
//! # Entry points
//!
//! - [`parse_sections`] - split a `.bru` file into `(name, content)` sections
//! - [`parse_kv`] - parse `key: value` lines from a section's body

// --- Public types ------------------------------------------------------------

/// A raw section parsed from a `.bru` file.
#[derive(Debug, Clone)]
pub struct BruSection {
    pub name: String,
    pub content: String,
}

// --- Sections ----------------------------------------------------------------

/// The text between the brace `input` begins with and its match, and what follows that. Braces may
/// nest, as in JSON bodies. `None` when `input` begins with no brace, or it's never closed.
fn balanced_braces(input: &str) -> Option<(&str, &str)> {
    let inner = input.strip_prefix('{')?;
    let mut depth = 1usize;
    // Braces inside string literals (`"}"`, `'{'`) are ignored.  Strings are
    // line-bounded so a stray apostrophe in prose cannot hide later braces.
    let mut quote: Option<u8> = None;
    let mut escaped = false;

    // Every byte looked for is ASCII, so none is part of another character.
    for (at, b) in inner.bytes().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q || b == b'\n' {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&inner[..at], &inner[at + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// One section, `name { ... }`, and what follows it. The name and its brace are on one line;
/// blank space before them is skipped.
fn section(input: &str) -> Option<(BruSection, &str)> {
    let input = input.trim_start_matches([' ', '\t', '\r', '\n']);
    let (name, _) = input.split_at(input.find(['{', '\n', '\r'])?);
    let (content, rest) = balanced_braces(&input[name.len()..])?;
    let name = name.trim();
    (!name.is_empty()).then(|| {
        let section = BruSection {
            name: name.to_string(),
            content: content.to_string(),
        };
        (section, rest)
    })
}

/// Parse a full `.bru` file into a list of raw sections.
///
/// The first text that isn't a section ends the list: it and what follows are
/// ignored.
pub fn parse_sections(mut input: &str) -> Vec<BruSection> {
    let mut sections = Vec::new();
    while let Some((section, rest)) = section(input) {
        sections.push(section);
        input = rest;
    }
    sections
}

// --- Key-value lines ---------------------------------------------------------

/// Parse `key: value` lines from a section's raw body content.
///
/// Skips blank lines, comments (`//`, `#`), disabled lines (`~`) and lines with
/// no key. The first `:` ends the key, so a value may have more of them.
pub fn parse_kv(content: &str) -> Vec<(String, String)> {
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("//") && !l.starts_with(['#', '~']))
        .filter_map(|l| l.split_once(':'))
        .map(|(key, value)| (key.trim_end().to_string(), value.trim_start().to_string()))
        .filter(|(key, _)| !key.is_empty())
        .collect()
}

// --- Tests -------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_section() {
        let input = "meta {\n  name: Test\n  seq: 1\n}\n";
        let sections = parse_sections(input);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].name, "meta");
        assert!(sections[0].content.contains("name: Test"));
    }

    #[test]
    fn section_with_colon_in_name() {
        let input = "body:json {\n  {\"key\": \"value\"}\n}\n";
        let sections = parse_sections(input);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].name, "body:json");
    }

    #[test]
    fn nested_braces_in_content() {
        let input = "body:json {\n  {\"a\": {\"b\": 1}}\n}\n";
        let sections = parse_sections(input);
        assert_eq!(sections.len(), 1);
        assert!(sections[0].content.contains("\"b\": 1"));
    }

    #[test]
    fn multiple_sections() {
        let input = "meta {\n  name: A\n}\n\nget {\n  url: https://example.com\n}\n";
        let sections = parse_sections(input);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].name, "meta");
        assert_eq!(sections[1].name, "get");
    }

    #[test]
    fn kv_skips_comments_and_disabled() {
        let content = "  // a comment\n  # another comment\n  ~disabled: val\n  active: yes\n";
        let kv = parse_kv(content);
        assert_eq!(kv, vec![("active".to_string(), "yes".to_string())]);
    }

    #[test]
    fn kv_value_with_colon() {
        // URL values contain ':' - should not split on the second colon
        let content = "  url: https://api.example.com/path\n";
        let kv = parse_kv(content);
        assert_eq!(kv.len(), 1);
        assert_eq!(kv[0].0, "url");
        assert_eq!(kv[0].1, "https://api.example.com/path");
    }

    #[test]
    fn balanced_braces_nested() {
        let input = "{ outer { inner } end }rest";
        let (content, rest) = balanced_braces(input).unwrap();
        assert_eq!(content, " outer { inner } end ");
        assert_eq!(rest, "rest");
    }

    #[test]
    fn balanced_braces_unmatched_is_none() {
        let input = "{ unclosed";
        assert!(balanced_braces(input).is_none());
    }

    #[test]
    fn text_that_is_no_section_ends_the_list() {
        let names = |s| -> Vec<String> { parse_sections(s).into_iter().map(|s| s.name).collect() };
        assert_eq!(names("a {\n}\nstray\nb {\n}\n"), ["a"]);
        assert_eq!(names("a {\n}\n{\n}\nb {\n}\n"), ["a"]);
        assert_eq!(names("a {}\r\n\r\nb {\r\n}"), ["a", "b"]);
        assert!(names("").is_empty() && names("a").is_empty() && names("a {").is_empty());
    }

    #[test]
    fn kv_reads_crlf_empty_values_and_a_last_line_without_an_end() {
        let kv = parse_kv("  a: 1\r\n\r\n  b:\r\nno colon\r\n: no key\r\n\tc : é: x ");
        let want = [("a", "1"), ("b", ""), ("c", "é: x")];
        assert_eq!(kv, want.map(|(k, v)| (k.to_string(), v.to_string())));
    }
}
