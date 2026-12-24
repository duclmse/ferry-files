//! Colours for `.flow` files, as `api::flow` reads them: blocks (`step login { … }`), `name: value`
//! lines and comments; or the same as JSON.

use syntect::parsing::SyntaxSet;

use super::http::{MARK, Runs, body_line, grammar, is_comment, text, unbroken};
use super::{Code, Kind, Kinds, push};

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct State {
    /// Something of the file was seen, so it's known which of the two it is.
    begun: bool,
    /// JSON's grammar, when the file is JSON.
    json: Option<Code>,
}

impl State {
    /// Colours the next line, with or without its break.
    pub(super) fn line(&mut self, line: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        let l = unbroken(line);
        if !self.begun && !l.trim().is_empty() {
            self.begun = true;
            if l.trim_start().starts_with('{') {
                self.json = grammar(ss, "json");
            }
        }
        if self.json.is_some() {
            body_line(&mut self.json, Some("json"), l, ss, kinds, runs);
        } else if is_comment(l.trim_start()) {
            push(runs, Kind::Comment, l.len());
        } else {
            pieces(l, runs);
        }
        push(runs, Kind::Plain, line.len() - l.len());
    }
}

/// The blocks opened and closed on a line, and its `name: value`.
fn pieces(mut l: &str, runs: &mut Runs) {
    loop {
        let t = l.trim_start();
        push(runs, Kind::Plain, l.len() - t.len());
        l = t;
        if l.is_empty() {
            return;
        }
        if let Some(rest) = l.strip_prefix('}') {
            push(runs, MARK, 1);
            l = rest;
            continue;
        }
        let colon = l.find(':');
        match l.find('{') {
            // A block, as the reader tells them: `host: {{base}}` is a value.
            Some(open) if colon.is_none_or(|c| open < c) => {
                let word = l[..open].find([' ', '\t']).unwrap_or(open);
                push(runs, Kind::Keyword, word);
                push(runs, Kind::Type, open - word);
                push(runs, MARK, 1);
                l = &l[open + 1..];
            }
            _ => {
                let Some(colon) = colon else {
                    text(l, Kind::Plain, runs);
                    return;
                };
                let (name, value) = (&l[..colon], &l[colon + 1..]);
                push(runs, Kind::Attr, name.len());
                push(runs, Kind::Plain, 1);
                let end = value_end(value);
                let kind = if name.trim() == "depends_on" {
                    Kind::Type
                } else {
                    Kind::Str
                };
                text(&value[..end], kind, runs);
                l = &value[end..];
            }
        }
    }
}

/// Where a value ends: at the brace that closes the block it's in, or with its line.
fn value_end(value: &str) -> usize {
    let mut depth = 0usize;
    for (i, b) in value.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' if depth == 0 => return i,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    value.len()
}

#[cfg(test)]
mod tests {
    use super::super::Kind;
    use super::super::tests::{has, lines_of};

    #[test]
    fn blocks_values_and_comments() {
        let l = lines_of(
            "a.flow",
            "# signs up\nflow { name: Sign up }\nenv {\n  url: {{base}}/x\n}\nstep one {\n  depends_on: [two, three]\n  capture { id: res.body.id }\n}\n",
        );
        has(&l[0], Kind::Comment, "# signs up");
        has(&l[1], Kind::Keyword, "flow");
        has(&l[1], Kind::Attr, "name");
        has(&l[1], Kind::Str, "Sign up");
        has(&l[1], Kind::Keyword, "}");
        has(&l[3], Kind::Function, "{{base}}");
        has(&l[3], Kind::Str, "/x");
        has(&l[5], Kind::Type, "one");
        has(&l[6], Kind::Type, "[two, three]");
        has(&l[7], Kind::Keyword, "capture");
        has(&l[7], Kind::Str, "res.body.id");
    }

    #[test]
    fn one_written_as_json() {
        let l = lines_of("a.flow", "\n{\n  \"name\": \"{{who}} x\",\n  \"n\": 1\n}\n");
        has(&l[2], Kind::Attr, "\"name\"");
        has(&l[2], Kind::Function, "{{who}}");
        has(&l[3], Kind::Number, "1");
    }
}
