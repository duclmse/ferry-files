//! JavaScript made small: its comments and white space only. No name is changed and nothing is
//! worked out, so it's bigger than a bundler's. The line breaks a statement may end at stay, and
//! what comes out is parsed again and compared with what went in.

use crate::preview::highlight::{grammar, parse};
use ferry_logic::code::line_of;
use tree_sitter::Node;

/// A part written as it is.
struct Part<'a> {
    at: std::ops::Range<usize>,
    kind: &'a str,
    /// The white space before it is text (between JSX elements).
    shown: bool,
}

pub fn minify(text: &str) -> Result<String, String> {
    let read = |s: &str| parse(grammar("a.js")?, s, None);
    let cant = "Can't read this as JavaScript.";
    let tree = read(text).ok_or(cant)?;
    if let Some(n) = wrong(tree.root()) {
        return Err(format!(
            "Line {}: this doesn't read as JavaScript.",
            line_of(text, n.start_byte())
        ));
    }
    let mut parts = vec![];
    collect(tree.root(), text, &mut parts);
    let mut out = String::with_capacity(text.len());
    let mut prev: Option<&Part> = None;
    for p in &parts {
        let s = &text[p.at.clone()];
        if let Some(before) = prev {
            let gap = &text[before.at.end..p.at.start];
            let last = &text[before.at.clone()];
            if p.shown {
                out.push_str(gap);
            } else if breaks(gap) && !joins(before.kind, last, s) {
                out.push('\n');
            } else if !gap.is_empty() && apart(before.kind, last, s) {
                out.push(' ');
            }
        }
        out.push_str(s);
        prev = Some(p);
    }
    let again = read(&out).ok_or(cant)?;
    if shape(tree.root(), text) != shape(again.root(), &out) {
        return Err(
            "Can't take this code's white space out without changing what it does. It's as it was."
                .into(),
        );
    }
    Ok(out)
}

/// The first part of the tree that didn't parse.
fn wrong(root: Node) -> Option<Node> {
    let mut at = root;
    if !at.has_error() {
        return None;
    }
    // Down to the innermost part with the error, a loop, as code can nest deeply.
    loop {
        if at.is_error() || at.is_missing() {
            return Some(at);
        }
        let mut c = at.walk();
        let next = at
            .children(&mut c)
            .find(|n| n.has_error() || n.is_error() || n.is_missing());
        match next {
            Some(n) => at = n,
            None => return Some(at),
        }
    }
}

/// Goes through a tree in order, `f` saying whether to go into a node.
fn each<'a>(root: Node<'a>, mut f: impl FnMut(Node<'a>, Option<&'a str>) -> bool) {
    let mut c = root.walk();
    let mut up: Vec<&'a str> = vec![];
    loop {
        let n = c.node();
        if f(n, up.last().copied()) && c.goto_first_child() {
            up.push(n.kind());
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return;
            }
            up.pop();
        }
    }
}

/// Whether what's in a node is its text, not to be taken apart.
fn is_text(kind: &str) -> bool {
    matches!(kind, "string" | "template_string" | "regex" | "jsx_text")
}

/// A comment that stays: a licence.
fn stays(comment: &str) -> bool {
    comment.starts_with("/*")
        && (comment.starts_with("/*!")
            || comment.contains("@license")
            || comment.contains("@preserve"))
}

fn is_comment(kind: &str) -> bool {
    matches!(kind, "comment" | "html_comment")
}

fn collect<'a>(root: Node<'a>, text: &str, out: &mut Vec<Part<'a>>) {
    each(root, |n, up| {
        let at = n.byte_range();
        if is_comment(n.kind()) {
            if !stays(&text[at.clone()]) {
                return false;
            }
        } else if n.child_count() > 0 && !is_text(n.kind()) {
            return true;
        }
        // A semicolon the parser put in has no bytes.
        if !at.is_empty() {
            let shown = up == Some("jsx_element")
                || out.last().is_some_and(|p| p.kind == "jsx_text")
                || n.kind() == "jsx_text";
            out.push(Part {
                at,
                kind: n.kind(),
                shown,
            });
        }
        false
    });
    // An element's first part comes with its own parent: its gap is the element's.
    mark_elements(root, out);
}

/// Marks the parts that start a child of a JSX element, before which white space is text.
fn mark_elements(root: Node, parts: &mut [Part]) {
    let mut starts = vec![];
    each(root, |n, up| {
        if up == Some("jsx_element") && !is_comment(n.kind()) {
            starts.push(n.start_byte());
        }
        true
    });
    for s in starts {
        if let Ok(i) = parts.binary_search_by_key(&s, |p| p.at.start) {
            parts[i].shown = true;
        }
    }
}

fn breaks(gap: &str) -> bool {
    gap.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
}

/// Whether the line break between these can go: no statement ends there for want of a semicolon.
fn joins(kind: &str, last: &str, next: &str) -> bool {
    if kind == "hash_bang_line" || kind == "jsx_text" {
        return false;
    }
    matches!(last, "{" | "(" | "[" | "," | ";") || matches!(next, "}" | ")" | "]" | "," | ";")
}

/// Whether these would read as something else with nothing between them.
fn apart(kind: &str, last: &str, next: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || !c.is_ascii() || "_$#@\\".contains(c);
    let sign = |c: char| "+-*/<>=&|!?%^~:.".contains(c);
    let (Some(a), Some(b)) = (last.chars().next_back(), next.chars().next()) else {
        return false;
    };
    // What starts with a slash here is a regex or a division: only these would join it.
    let sign = |a, b| sign(a) && sign(b) && (b != '/' || "/*<".contains(a));
    word(a) && word(b)
        || sign(a, b)
        || a.is_ascii_digit() && b == '.'
        // A letter after /x/ would be one of its flags.
        || kind == "regex" && word(b)
}

/// The tree's nodes and their text, without what may go: the same before and after.
fn shape<'a>(root: Node<'a>, text: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut out = vec![];
    each(root, |n, _| {
        if is_comment(n.kind()) || n.kind() == ";" && n.byte_range().is_empty() {
            return false;
        }
        let leaf = n.child_count() == 0 || is_text(n.kind());
        out.push((n.kind(), if leaf { &text[n.byte_range()] } else { "" }));
        !leaf
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_keeps_what_it_does() {
        let is = |s: &str, want: &str| assert_eq!(minify(s).unwrap(), want, "{s}");
        is(
            "// a\nfunction  f ( a , b ) {\n  // b\n  return a  +  b ; /* c */\n}\n",
            "function f(a,b){return a+b;}",
        );
        // Lines that end a statement stay lines.
        is("let a = 1\nlet b = a\n\n\n++b\n", "let a=1\nlet b=a\n++b");
        is(
            "function f() {\n  return\n  1\n}",
            "function f(){return\n1}",
        );
        is("a = b /* x\n */ (c)", "a=b\n(c)");
        // What would read as something else.
        is("a + +b - -c; a - b", "a+ +b- -c;a-b");
        is(
            "x = 1 .toFixed(); y = /a b/ in z",
            "x=1 .toFixed();y=/a b/ in z",
        );
        is("a ? .5 : 1", "a? .5:1");
        is(
            "s = 'a  // b' + `x  ${ a  +  b }  y`",
            "s='a  // b'+`x  ${ a  +  b }  y`",
        );
        is(
            "typeof x; async () => { await  y }",
            "typeof x;async()=>{await y}",
        );
        is("/*! MIT */\nlet a = 1 // b", "/*! MIT */\nlet a=1");
        is("#!/usr/bin/env node\nlet a", "#!/usr/bin/env node\nlet a");
        is(
            "class A { #x = 1\n  get\n  y() {} }",
            "class A{#x=1\nget\ny(){}}",
        );
        is("", "");
    }

    #[test]
    fn jsx_keeps_its_text() {
        let s = "const a = <p  id = \"x\">one  {b} {c}\n  <i>two</i> <b/>\n</p> ;";
        let out = minify(s).unwrap();
        assert!(
            out.contains(">one  {b} {c}\n  <i>two</i> <b/>\n</p>"),
            "{out}"
        );
    }

    #[test]
    fn what_doesnt_parse_is_left() {
        let e = minify("let a = 1;\nlet = = 2;\n").unwrap_err();
        assert!(e.starts_with("Line 2:"), "{e}");
    }
}
