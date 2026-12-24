//! CSS: rules and declarations, their values as they were typed but for white space. Not SCSS or
//! Less, whose `//` comments and nested interpolation this doesn't read.

use super::{Layout, line_of};

/// A part of a style sheet, in order.
struct Item {
    what: What,
    /// Line breaks before it.
    breaks: usize,
}

enum What {
    Comment(String),
    /// What a block's `{` comes after: a selector, or `@media …`.
    Open(String),
    /// A block's end; `false`: the block is empty.
    Close(bool),
    /// A declaration, or an `@import …`.
    Line(String),
}

/// Lays `s` out, a declaration a line.
pub fn format(s: &str, layout: &Layout) -> Result<String, String> {
    let items = read(s, false)?;
    let mut out = String::with_capacity(s.len() * 2);
    let mut depth = 0usize;
    // A line of a value or selector that goes on is this much further in.
    let put = |out: &mut String, text: &str, depth: usize| {
        for (i, line) in split(text).into_iter().enumerate() {
            if i > 0 {
                layout.line(out, depth);
            }
            out.push_str(line);
        }
    };
    let mut prev: Option<&What> = None;
    for it in &items {
        if let What::Close(filled) = it.what {
            depth = depth.saturating_sub(1);
            if filled {
                layout.line(&mut out, depth);
            }
            out.push('}');
            prev = Some(&it.what);
            continue;
        }
        let beside = matches!(it.what, What::Comment(_)) && it.breaks == 0;
        match prev {
            None => {}
            Some(_) if beside => out.push(' '),
            Some(p) => {
                let blank = match p {
                    What::Open(_) => false,
                    What::Close(_) => true,
                    _ => it.breaks > 1,
                };
                if blank {
                    out.push('\n');
                }
                layout.line(&mut out, depth);
            }
        }
        match &it.what {
            What::Comment(c) => out.push_str(c),
            What::Open(sel) => {
                put(&mut out, sel, depth);
                if !sel.is_empty() {
                    out.push(' ');
                }
                out.push('{');
                depth += 1;
            }
            What::Line(l) => {
                put(&mut out, l, depth + 1);
                out.push(';');
            }
            What::Close(_) => {}
        }
        prev = Some(&it.what);
    }
    if s.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

/// `s` without the white space and comments; `/*! … */` (a licence) stays.
pub fn minify(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    for it in read(s, true)? {
        match it.what {
            What::Comment(c) if c.starts_with("/*!") => out.push_str(&c),
            What::Comment(_) => {}
            What::Open(sel) => {
                out.push_str(&sel);
                out.push('{');
            }
            What::Line(l) => {
                out.push_str(&l);
                out.push(';');
            }
            What::Close(_) => {
                if out.ends_with(';') {
                    out.pop();
                }
                out.push('}');
            }
        }
    }
    Ok(out)
}

/// `text` at the line breaks that aren't in a string or a comment.
fn split(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let (mut from, mut i) = (0, 0);
    while i < text.len() {
        if text.as_bytes()[i] == b'\n' {
            out.push(&text[from..i]);
            from = i + 1;
        }
        i = piece(text, i).unwrap_or(i + 1);
    }
    out.push(&text[from..]);
    out
}

/// Where the piece at `i` ends: a string, a comment, an address in `url(…)`, an escape or a
/// character. The error says what isn't closed.
fn piece(s: &str, i: usize) -> Result<usize, String> {
    let rest = &s[i..];
    let c = rest.chars().next().map_or(1, char::len_utf8);
    let b = rest.as_bytes();
    match b[0] {
        b'\\' => Ok(i + 1 + rest[1..].chars().next().map_or(0, char::len_utf8)),
        q @ (b'"' | b'\'') => {
            let mut j = 1;
            while j < b.len() && b[j] != b'\n' {
                match b[j] {
                    b'\\' => j += 2,
                    c if c == q => return Ok(i + j + 1),
                    _ => j += 1,
                }
            }
            Err(format!(
                "Line {}: this text has no closing quote.",
                line_of(s, i)
            ))
        }
        b'/' if b.get(1) == Some(&b'*') => match rest[2..].find("*/") {
            Some(n) => Ok(i + n + 4),
            None => Err(format!(
                "Line {}: this comment has no closing */.",
                line_of(s, i)
            )),
        },
        b'u' | b'U'
            if b.len() > 4
                && b[..4].eq_ignore_ascii_case(b"url(")
                && !s[..i].ends_with(|c: char| c.is_alphanumeric() || "-_".contains(c))
                && !rest[4..].trim_start().starts_with(['"', '\'']) =>
        {
            let mut j = 4;
            while j < b.len() {
                match b[j] {
                    b'\\' => j += 2,
                    b')' => return Ok(i + j + 1),
                    _ => j += 1,
                }
            }
            Err(format!("Line {}: this “(” is never closed.", line_of(s, i)))
        }
        _ => Ok(i + c),
    }
}

fn read(s: &str, small: bool) -> Result<Vec<Item>, String> {
    let mut out: Vec<Item> = vec![];
    // Where each open block starts, and whether something is in it.
    let mut open: Vec<(usize, bool)> = vec![];
    let (mut i, mut breaks) = (0, 0);
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.as_bytes()[0];
        if c.is_ascii_whitespace() || c == b';' {
            breaks += usize::from(c == b'\n');
            i += 1;
            continue;
        }
        let from = i;
        let what = if rest.starts_with("/*") {
            i = piece(s, i)?;
            What::Comment(s[from..i].to_string())
        } else if c == b'}' {
            i += 1;
            let Some((_, filled)) = open.pop() else {
                return Err(format!(
                    "Line {}: this “}}” closes nothing.",
                    line_of(s, from)
                ));
            };
            What::Close(filled)
        } else {
            // Up to the ; or } that ends it or the { of its block. A custom property's value may
            // have braces itself.
            let custom = rest.starts_with("--");
            let mut nest: Vec<usize> = vec![];
            let mut block = false;
            while i < s.len() {
                match s.as_bytes()[i] {
                    b'(' | b'[' => nest.push(i),
                    b'{' if custom || !nest.is_empty() => nest.push(i),
                    c @ (b')' | b']' | b'}') if !nest.is_empty() => {
                        let own = match s.as_bytes()[nest[nest.len() - 1]] {
                            b'(' => b')',
                            b'[' => b']',
                            _ => b'}',
                        };
                        if c == own {
                            nest.pop();
                        } else if c == b'}' {
                            // The rule ends with its bracket open.
                            break;
                        }
                    }
                    b'{' => {
                        block = true;
                        break;
                    }
                    b';' | b'}' if nest.is_empty() => break,
                    _ => {}
                }
                i = piece(s, i)?;
            }
            if let Some(&at) = nest.last() {
                return Err(format!(
                    "Line {}: this “{}” is never closed.",
                    line_of(s, at),
                    &s[at..at + 1]
                ));
            }
            let text = s[from..i].trim_end();
            if block {
                open.push((from, false));
                i += 1;
                What::Open(prelude(text, small))
            } else {
                What::Line(declaration(text, small))
            }
        };
        // A block has something in it once anything but its own start is read.
        let own = usize::from(matches!(what, What::Open(_)));
        if !matches!(what, What::Close(_))
            && let Some(n) = open.len().checked_sub(1 + own)
        {
            open[n].1 = true;
        }
        out.push(Item { what, breaks });
        breaks = 0;
    }
    match open.last() {
        Some((at, _)) => Err(format!(
            "Line {}: the “{{” of this rule is never closed.",
            line_of(s, *at)
        )),
        None => Ok(out),
    }
}

/// What comes before a block, a selector a line.
fn prelude(text: &str, small: bool) -> String {
    let text = squeeze(text, small);
    if small || text.starts_with('@') {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let (mut i, mut nest) = (0, 0i32);
    while i < text.len() {
        let end = piece(&text, i).unwrap_or(i + 1);
        let part = &text[i..end];
        match part {
            "(" | "[" => nest += 1,
            ")" | "]" => nest -= 1,
            _ => {}
        }
        out.push_str(part);
        i = end;
        if nest == 0 && part == "," {
            out.push('\n');
            i += text[i..].len() - text[i..].trim_start().len();
        }
    }
    out
}

fn declaration(text: &str, small: bool) -> String {
    let Some((name, value)) = text.split_once(':').filter(|_| !text.starts_with('@')) else {
        return squeeze(text, small);
    };
    let name = name.trim_end();
    // What a custom property holds may be read by a script: as it was typed.
    if name.starts_with("--") {
        let value = value.trim();
        let gap = if small && !value.is_empty() { "" } else { " " };
        return format!("{name}:{gap}{value}");
    }
    let gap = if small { "" } else { " " };
    format!("{name}:{gap}{}", squeeze(value.trim(), small))
}

/// `text` with one space where it had white space (or, laid out, one line break where it had
/// some), and none inside brackets or before a comma. `small`: without its comments too.
fn squeeze(text: &str, small: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    // White space, and a comment left out, since the last piece.
    let (mut gap, mut cut) = (None, false);
    let mut last = "";
    while i < text.len() {
        let c = text.as_bytes()[i];
        if c.is_ascii_whitespace() {
            let new = c == b'\n' && !small || gap == Some('\n');
            gap = Some(if new { '\n' } else { ' ' });
            i += 1;
            continue;
        }
        let end = piece(text, i).unwrap_or(i + 1);
        let part = &text[i..end];
        i = end;
        if small && part.starts_with("/*") {
            cut = true;
            continue;
        }
        let tight = matches!(last, "" | "(" | "[") || matches!(part, ")" | "]" | ",");
        if last == "," {
            if gap == Some('\n') {
                out.push('\n');
            } else if !small {
                out.push(' ');
            }
        } else if let Some(g) = gap.filter(|_| !tight) {
            out.push(g);
        } else if cut && !tight {
            // Two words a comment kept apart.
            out.push_str("/**/");
        }
        (gap, cut) = (None, false);
        last = part;
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(s: &str) -> String {
        let out = format(s, &Layout::of(s, "")).unwrap();
        assert_eq!(format(&out, &Layout::of(&out, "")).unwrap(), out);
        out
    }

    const SHEET: &str = "/*! keep */@import url(a;b,c.css);\na , b:hover>c:is(d , e){color:red;margin:0  1px ;/* why */}\n\
        @media ( min-width:1px ) and (x){.a::after{content:\"a ; } \\\" b\"}.b{}}\n\
        :root{--x:{ a: b };--empty: ;--s: 1  2}\
        p{width:calc( 1px + 2px );font:a,\n  b;&:hover{color:blue}}";

    #[test]
    fn rules_are_laid_out() {
        assert_eq!(
            fmt(SHEET),
            "/*! keep */\n@import url(a;b,c.css);\na,\nb:hover>c:is(d, e) {\n  color: red;\n  \
             margin: 0 1px; /* why */\n}\n\n@media (min-width:1px) and (x) {\n  .a::after {\n    \
             content: \"a ; } \\\" b\";\n  }\n\n  .b {}\n}\n\n:root {\n  --x: { a: b };\n  \
             --empty: ;\n  --s: 1  2;\n}\n\np {\n  width: calc(1px + 2px);\n  font: a,\n    b;\n  \
             &:hover {\n    color: blue;\n  }\n}"
        );
    }

    #[test]
    fn rules_are_made_small() {
        assert_eq!(
            minify(SHEET).unwrap(),
            "/*! keep */@import url(a;b,c.css);a,b:hover>c:is(d,e){color:red;margin:0 1px}@media \
             (min-width:1px) and (x){.a::after{content:\"a ; } \\\" b\"}.b{}}:root{--x:{ a: b \
             };--empty: ;--s:1  2}p{width:calc(1px + 2px);font:a,b;&:hover{color:blue}}"
        );
        assert_eq!(minify("a /* x */ :hover{b:c}").unwrap(), "a :hover{b:c}");
        assert_eq!(minify("a{b:c/**/d}").unwrap(), "a{b:c/**/d}");
        assert_eq!(minify(&fmt(SHEET)).unwrap(), minify(SHEET).unwrap());
    }

    #[test]
    fn what_isnt_closed_names_its_line() {
        for (s, says) in [
            ("a {\n b: c", "Line 1: the “{” of this rule"),
            ("a{}\n}", "Line 2: this “}” closes nothing."),
            ("a{\nb: \"c\n}", "Line 2: this text has no closing quote."),
            ("a{\nb: f(1;}", "Line 2: this “(” is never closed."),
            ("\n/* é", "Line 2: this comment"),
            ("a{b:\\", "never closed"),
        ] {
            let e = minify(s).unwrap_err();
            assert!(e.contains(says), "{s}: {e}");
        }
    }
}
