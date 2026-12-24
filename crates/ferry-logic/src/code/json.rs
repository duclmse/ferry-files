//! JSON, with the comments and trailing commas settings files have. Keys keep their order and
//! numbers their digits, which reading it into values would lose.

use super::{Layout, line_of};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Open,
    Close,
    Comma,
    Colon,
    /// A string, number, true, false or null.
    Value,
    /// `// …`, which ends its line.
    LineComment,
    BlockComment,
}

#[derive(Clone, Copy)]
struct Tok<'a> {
    kind: Kind,
    text: &'a str,
    at: usize,
    /// Line breaks before it.
    breaks: usize,
}

impl Tok<'_> {
    fn is_comment(&self) -> bool {
        matches!(self.kind, Kind::LineComment | Kind::BlockComment)
    }
}

/// A list of plain values is kept on one line up to this many characters.
const SHORT: usize = 80;

/// Lays `text` out, a value a line. `lines`: the file is JSON Lines, a whole value on each line,
/// and stays so.
pub fn format(text: &str, layout: &Layout, lines: bool) -> Result<String, String> {
    let toks = read(text)?;
    if lines {
        return Ok(on_lines(&toks, ", ", ": "));
    }
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    // The kind before, and whether the line has to end first.
    let mut prev: Option<Kind> = None;
    let mut ended = false;
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        if t.kind == Kind::Comma {
            // Written after its value (below), before any comment.
            i += 1;
            continue;
        }
        if t.kind == Kind::Close {
            depth = depth.saturating_sub(1);
        }
        let next_line = match prev {
            None => false,
            Some(Kind::Colon) => ended,
            Some(Kind::BlockComment) => ended || t.breaks > 0 || t.kind == Kind::Close,
            Some(_) if t.is_comment() => ended || t.breaks > 0,
            Some(_) => t.kind != Kind::Colon || ended,
        };
        if next_line {
            // A blank line between entries is kept, one at most.
            if t.breaks > 1 && !matches!(prev, Some(Kind::Open)) && t.kind != Kind::Close {
                out.push('\n');
            }
            layout.line(&mut out, depth);
        } else if prev.is_some() && (t.is_comment() || prev == Some(Kind::BlockComment)) {
            out.push(' ');
        }
        ended = t.kind == Kind::LineComment;
        let mut last = t.kind;
        let mut end = i;
        match t.kind {
            Kind::Open => match short_list(&toks[i..]) {
                Some((list, n)) if list.chars().count() <= SHORT => {
                    out.push_str(&list);
                    end = i + n - 1;
                    last = Kind::Close;
                }
                _ => {
                    out.push_str(t.text);
                    depth += 1;
                }
            },
            Kind::Colon => {
                out.push(':');
                if !toks.get(i + 1).is_some_and(Tok::is_comment) {
                    out.push(' ');
                }
            }
            _ => out.push_str(t.text),
        }
        if matches!(last, Kind::Value | Kind::Close) && comma_after(&toks[end + 1..]) {
            out.push(',');
        }
        prev = Some(last);
        i = end + 1;
    }
    Ok(ended_as(out, text))
}

/// `text` without the white space, comments and trailing commas. JSON Lines keeps its lines.
pub fn minify(text: &str) -> Result<String, String> {
    Ok(on_lines(&read(text)?, ",", ":"))
}

/// Each value at the top on a line of its own, without comments.
fn on_lines(toks: &[Tok], comma: &str, colon: &str) -> String {
    let toks: Vec<Tok> = toks.iter().filter(|t| !t.is_comment()).copied().collect();
    let mut out = String::new();
    let mut depth = 0;
    for (i, t) in toks.iter().enumerate() {
        if depth == 0 && i > 0 {
            out.push('\n');
        }
        match t.kind {
            Kind::Open => depth += 1,
            Kind::Close => depth -= 1,
            Kind::Comma => {
                if comma_after(&toks[i..]) {
                    out.push_str(comma);
                }
                continue;
            }
            Kind::Colon => {
                out.push_str(colon);
                continue;
            }
            _ => {}
        }
        // The break above is for a value that starts, not the bracket that ends one.
        out.push_str(t.text);
    }
    out
}

/// The text ends with a line break if it did.
fn ended_as(mut out: String, text: &str) -> String {
    if text.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Whether a comma comes next that isn't a trailing one, comments aside.
fn comma_after(toks: &[Tok]) -> bool {
    let mut rest = toks.iter().filter(|t| !t.is_comment());
    rest.next().is_some_and(|t| t.kind == Kind::Comma)
        && rest.next().is_some_and(|t| t.kind != Kind::Close)
}

/// The list or object `toks` starts with on one line, and its number of tokens: when it's empty,
/// or a list of values alone.
fn short_list(toks: &[Tok]) -> Option<(String, usize)> {
    if toks.get(1)?.kind == Kind::Close {
        return Some((format!("{}{}", toks[0].text, toks[1].text), 2));
    }
    if toks[0].text != "[" {
        return None;
    }
    let mut out = String::from("[");
    for (i, t) in toks.iter().enumerate().skip(1) {
        match t.kind {
            Kind::Value => out.push_str(t.text),
            Kind::Comma if comma_after(&toks[i..]) => out.push_str(", "),
            Kind::Comma => {}
            Kind::Close => {
                out.push(']');
                return Some((out, i + 1));
            }
            _ => return None,
        }
        if out.len() > SHORT * 4 {
            return None;
        }
    }
    None
}

/// The tokens of `text`, checked to be JSON: one value, or several after each other.
fn read(text: &str) -> Result<Vec<Tok<'_>>, String> {
    let toks = tokens(text)?;
    check(text, &toks)?;
    Ok(toks)
}

fn tokens(text: &str) -> Result<Vec<Tok<'_>>, String> {
    let b = text.as_bytes();
    let mut out = vec![];
    let (mut i, mut breaks) = (0, 0);
    while i < b.len() {
        let start = i;
        let kind = match b[i] {
            b'\n' => {
                breaks += 1;
                i += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                i += 1;
                continue;
            }
            b'{' | b'[' => Kind::Open,
            b'}' | b']' => Kind::Close,
            b',' => Kind::Comma,
            b':' => Kind::Colon,
            b'"' => {
                i += 1;
                loop {
                    match b.get(i) {
                        Some(b'"') => break,
                        Some(b'\\') => i += 2,
                        None | Some(b'\n') => {
                            return Err(format!(
                                "Line {}: this text has no closing \".",
                                line_of(text, start)
                            ));
                        }
                        Some(_) => i += 1,
                    }
                }
                Kind::Value
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i += text[i..].find('\n').unwrap_or(text.len() - i);
                i -= 1;
                Kind::LineComment
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let Some(n) = text[i + 2..].find("*/") else {
                    return Err(format!(
                        "Line {}: this comment has no closing */.",
                        line_of(text, start)
                    ));
                };
                i += 2 + n + 1;
                Kind::BlockComment
            }
            _ => {
                let n = text[i..]
                    .find(|c: char| c.is_whitespace() || "{}[],:\"/".contains(c))
                    .unwrap_or(text.len() - i);
                // A character no value starts with (a lone /) is a word of its own.
                let word = &text[i..i + n.max(text[i..].chars().next().map_or(1, char::len_utf8))];
                if !matches!(word, "true" | "false" | "null") && !is_number(word) {
                    let short: String = word.chars().take(30).collect();
                    return Err(format!(
                        "Line {}: “{short}” isn't JSON. Text and names need double quotes.",
                        line_of(text, start)
                    ));
                }
                i += word.len() - 1;
                Kind::Value
            }
        };
        i += 1;
        out.push(Tok {
            kind,
            text: text[start..i].trim_end_matches('\r'),
            at: start,
            breaks,
        });
        breaks = 0;
    }
    Ok(out)
}

/// Whether `s` is a number as JSON writes them.
fn is_number(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (s, exp) = match s.split_once(['e', 'E']) {
        Some((s, e)) => (s, Some(e)),
        None => (s, None),
    };
    let (whole, part) = match s.split_once('.') {
        Some((w, p)) => (w, Some(p)),
        None => (s, None),
    };
    digits(whole)
        && (whole == "0" || !whole.starts_with('0'))
        && part.is_none_or(digits)
        && exp.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)))
}

fn check(text: &str, toks: &[Tok]) -> Result<(), String> {
    #[derive(PartialEq, Clone, Copy)]
    enum Want {
        /// A value; `true`: or the list's end.
        Value(bool),
        /// A name, or the object's end.
        Name,
        Colon,
        /// A comma, or the end.
        Next,
    }
    let mut open: Vec<Tok> = vec![];
    let mut want = Want::Value(false);
    let wrong = |t: &Tok, what: &str| {
        let short: String = t.text.chars().take(30).collect();
        Err(format!(
            "Line {}: {what} should come before “{short}”.",
            line_of(text, t.at)
        ))
    };
    for t in toks.iter().filter(|t| !t.is_comment()) {
        if t.kind == Kind::Close {
            let Some(o) = open.pop() else {
                return Err(format!(
                    "Line {}: this “{}” closes nothing.",
                    line_of(text, t.at),
                    t.text
                ));
            };
            if (o.text == "{") != (t.text == "}") {
                return Err(format!(
                    "Line {}: “{}” doesn't close the “{}” of line {}.",
                    line_of(text, t.at),
                    t.text,
                    o.text,
                    line_of(text, o.at)
                ));
            }
            match want {
                Want::Value(false) => return wrong(t, "a value"),
                Want::Colon => return wrong(t, "a colon and a value"),
                _ => {}
            }
        } else {
            match (want, t.kind) {
                (Want::Value(_), Kind::Open) => {
                    open.push(*t);
                    want = if t.text == "{" {
                        Want::Name
                    } else {
                        Want::Value(true)
                    };
                    continue;
                }
                (Want::Value(_), Kind::Value) => {}
                (Want::Value(_), _) => return wrong(t, "a value"),
                (Want::Name, Kind::Value) if t.text.starts_with('"') => {
                    want = Want::Colon;
                    continue;
                }
                (Want::Name, _) => return wrong(t, "a name in double quotes"),
                (Want::Colon, Kind::Colon) => {
                    want = Want::Value(false);
                    continue;
                }
                (Want::Colon, _) => return wrong(t, "a colon"),
                (Want::Next, Kind::Comma) => {
                    want = match open.last() {
                        Some(o) if o.text == "{" => Want::Name,
                        _ => Want::Value(true),
                    };
                    continue;
                }
                (Want::Next, _) => return wrong(t, "a comma"),
            }
        }
        // A value has ended.
        want = if open.is_empty() {
            Want::Value(false)
        } else {
            Want::Next
        };
    }
    match open.last() {
        Some(o) => Err(format!(
            "Line {}: this “{}” is never closed.",
            line_of(text, o.at),
            o.text
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(s: &str) -> String {
        let out = format(s, &Layout::of(s, ""), false).unwrap();
        let again = format(&out, &Layout::of(&out, ""), false).unwrap();
        assert_eq!(again, out, "laid out already");
        out
    }

    #[test]
    fn json_is_laid_out_as_it_was_typed() {
        assert_eq!(
            fmt(
                r#"{"b":1.0,"a":[1,2,3],"c":{},"d":[],"e":[{"x":null},"\"]"],"big":12345678901234567890}"#
            ),
            "{\n  \"b\": 1.0,\n  \"a\": [1, 2, 3],\n  \"c\": {},\n  \"d\": [],\n  \"e\": [\n    {\n      \
             \"x\": null\n    },\n    \"\\\"]\"\n  ],\n  \"big\": 12345678901234567890\n}"
        );
        assert_eq!(fmt("[1]\n"), "[1]\n");
        assert_eq!(fmt("\"a\""), "\"a\"");
        assert_eq!(fmt(""), "");
        let long = format!("[{}1]", "1000000000,".repeat(9));
        assert_eq!(fmt(&long).lines().count(), 12);
    }

    #[test]
    fn comments_and_blank_lines_are_kept() {
        let s = "// top\r\n{\r\n\"a\":1, // one\r\n\r\n\r\n/* two */ \"b\": /* x */ 2 // end\r\n, \"c\": [ // in\n1,],\n// last\n}";
        assert_eq!(
            fmt(s),
            "// top\n{\n  \"a\": 1, // one\n\n  /* two */ \"b\": /* x */ 2, // end\n  \"c\": [ // \
             in\n    1\n  ]\n  // last\n}"
        );
        assert_eq!(minify(s).unwrap(), r#"{"a":1,"b":2,"c":[1]}"#);
    }

    #[test]
    fn json_lines_stay_lines() {
        let s = "{\"a\": 1}\n{\"a\": [1, 2]}\n\n3\n";
        assert_eq!(minify(s).unwrap(), "{\"a\":1}\n{\"a\":[1,2]}\n3");
        assert_eq!(
            format(s, &Layout::of(s, ""), true).unwrap(),
            "{\"a\": 1}\n{\"a\": [1, 2]}\n3"
        );
    }

    #[test]
    fn a_selection_keeps_its_place() {
        let l = Layout::of("{\"a\":{\"b\":1}}", "    ");
        assert_eq!(
            format("{\"a\":{\"b\":1}}", &l, false).unwrap(),
            "{\n      \"a\": {\n        \"b\": 1\n      }\n    }"
        );
    }

    #[test]
    fn what_isnt_json_names_its_line() {
        for (s, says) in [
            ("{\n\"a\" 1}", "Line 2: a colon should come before “1”."),
            ("{\n\"a\": 1\n\"b\": 2}", "Line 3: a comma"),
            ("[\n1", "Line 1: this “[” is never closed."),
            ("[1}", "Line 1: “}” doesn't close the “[” of line 1."),
            ("[1]]", "Line 1: this “]” closes nothing."),
            ("{a: 1}", "Line 1: “a” isn't JSON."),
            ("[01]", "“01” isn't JSON"),
            ("[1, /]", "“/” isn't JSON"),
            ("{\"a\": \"b\n\"}", "Line 1: this text has no closing \"."),
            ("{\"a\": }", "a value should come before “}”."),
            ("[,]", "a value should come before “,”."),
            ("\"\\", "no closing"),
            ("/* é", "no closing */"),
        ] {
            let e = minify(s).unwrap_err();
            assert!(e.contains(says), "{s}: {e}");
        }
    }
}
