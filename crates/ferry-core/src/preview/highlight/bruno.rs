//! Colours for Bruno's `.bru` files, as `ferry_request` reads them: sections (`headers { … }`) of
//! `name: value` lines, or of a body, script or notes, coloured by the grammar of what they hold.

use syntect::parsing::SyntaxSet;

use super::http::{MARK, Runs, body_line, code_line, grammar, is_comment, text, unbroken, url};
use super::{Code, Kind, Kinds, push};

/// What a section holds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holds {
    /// `name: value` lines.
    Pairs,
    /// Names alone, in `[ … ]`: an environment's `vars:secret`.
    Names,
    /// A body or notes, in the language of this extension.
    Body(&'static str),
    Script,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct State {
    /// The section the next line is in, and how many braces are open in it.
    section: Option<(Holds, usize)>,
    code: Option<Code>,
}

impl State {
    /// Colours the next line, with or without its break.
    pub(super) fn line(&mut self, line: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        let l = unbroken(line);
        if self.section.is_some() {
            self.inside(l, ss, kinds, runs);
        } else if let Some(open) = l.find(['{', '[']).filter(|i| !l[..*i].trim().is_empty()) {
            let name = l[..open].trim();
            push(runs, Kind::Keyword, open);
            push(runs, MARK, 1);
            let holds = match name {
                _ if l[open..].starts_with('[') => Holds::Names,
                "body" | "body:json" | "body:graphql:vars" => Holds::Body("json"),
                "body:xml" => Holds::Body("xml"),
                "body:graphql" => Holds::Body("graphql"),
                "docs" => Holds::Body("md"),
                "body:text" | "body:file" | "body:sparql" => Holds::Body("txt"),
                "test" | "tests" => Holds::Script,
                n if n.starts_with("script") => Holds::Script,
                _ => Holds::Pairs,
            };
            self.section = Some((holds, 1));
            self.code = match holds {
                Holds::Script => grammar(ss, "js"),
                Holds::Body("txt") => None,
                Holds::Body(lang) => grammar(ss, lang),
                _ => None,
            };
            self.inside(&l[open + 1..], ss, kinds, runs);
        } else {
            push(runs, Kind::Plain, l.len());
        }
        push(runs, Kind::Plain, line.len() - l.len());
    }

    fn inside(&mut self, l: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        let Some((holds, depth)) = &mut self.section else {
            return;
        };
        let holds = *holds;
        let close = match holds {
            Holds::Names => l.find(']'),
            _ => closes(l, depth),
        };
        let own = &l[..close.unwrap_or(l.len())];
        match holds {
            // A brace alone on its line has nothing before it to colour.
            _ if own.trim().is_empty() && close.is_some() => push(runs, Kind::Plain, own.len()),
            Holds::Pairs => pair(own, runs),
            Holds::Names => push(runs, Kind::Attr, own.len()),
            Holds::Script => code_line(&mut self.code, own, ss, kinds, runs),
            Holds::Body("md") => {
                // Bruno indents the notes; in Markdown that would mean something.
                let notes = own.strip_prefix("  ").unwrap_or(own);
                push(runs, Kind::Plain, own.len() - notes.len());
                body_line(&mut self.code, Some("md"), notes, ss, kinds, runs);
            }
            Holds::Body(lang) => body_line(&mut self.code, Some(lang), own, ss, kinds, runs),
        }
        if let Some(at) = close {
            push(runs, MARK, 1);
            push(runs, Kind::Plain, l.len() - at - 1);
            *self = State::default();
        }
    }
}

/// Where `l` closes the section, with `depth` braces open before it. As the reader counts them,
/// those in quotes on one line don't count.
fn closes(l: &str, depth: &mut usize) -> Option<usize> {
    let mut quote = None;
    let mut escaped = false;
    for (i, b) in l.bytes().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => *depth += 1,
            b'}' => {
                *depth -= 1;
                if *depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// `name: value`; one after `~` is turned off.
fn pair(l: &str, runs: &mut Runs) {
    let t = l.trim_start();
    if is_comment(t) || t.starts_with('~') {
        push(runs, Kind::Comment, l.len());
    } else if let Some((name, value)) = l.split_once(':') {
        text(name, Kind::Attr, runs);
        push(runs, Kind::Plain, 1);
        if name.trim() == "url" {
            url(value, runs);
        } else {
            text(value, Kind::Str, runs);
        }
    } else {
        text(l, Kind::Plain, runs);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Kind;
    use super::super::tests::{has, lines_of};

    #[test]
    fn sections_are_coloured_as_what_they_hold() {
        let l = lines_of(
            "a.bru",
            r#"meta {
  name: Make one
}

post {
  url: {{host}}/users?a=1
}

headers {
  X-A: b
  ~X-Off: c
}

body:json {
  {
    "id": {{id}},
    "s": "}"
  }
}

script:post-response {
  if (a) { b("c"); }
}

docs {
  # Title
}

vars:secret [
  token
]

meta {}
get {
"#,
        );
        has(&l[0], Kind::Keyword, "meta {");
        has(&l[1], Kind::Attr, "name");
        has(&l[1], Kind::Str, "Make one");
        has(&l[2], Kind::Keyword, "}");
        has(&l[5], Kind::Function, "{{host}}");
        has(&l[5], Kind::Url, "/users");
        has(&l[5], Kind::Attr, "a");
        has(&l[10], Kind::Comment, "~X-Off: c");
        has(&l[15], Kind::Attr, "\"id\"");
        has(&l[15], Kind::Function, "{{id}}");
        has(&l[16], Kind::Str, "\"}\"");
        has(&l[18], Kind::Keyword, "}");
        has(&l[21], Kind::Keyword, "if");
        has(&l[21], Kind::Str, "\"c\"");
        has(&l[22], Kind::Keyword, "}");
        has(&l[25], Kind::Heading, "# Title");
        has(&l[29], Kind::Attr, "token");
        has(&l[32], Kind::Keyword, "meta {}");
        has(&l[33], Kind::Keyword, "get {");
    }
}
