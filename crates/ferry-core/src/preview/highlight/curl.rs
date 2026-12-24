//! Colours for `.curl` files: curl commands as a shell reads them. Each word's colour says what
//! it is to curl (an option, a header, the address), and a quoted JSON body has JSON's colours.

use ferry_request::adapters::curl::{long_takes_value, short_takes_value};
use syntect::parsing::SyntaxSet;

use super::http::{MARK, Runs, body_line, grammar, name_and_value, text, unbroken, url};
use super::{Code, Kind, Kinds, push};

/// What the next word is, from the option before it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Next {
    /// An option, or the address.
    #[default]
    Any,
    Method,
    Header,
    Data,
    /// Another option's value.
    Value,
    /// The address, given by `--url`.
    Url,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Quote {
    Single,
    /// `$'…'`, where `\'` is no end.
    Ansi,
    Double,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct State {
    /// In a command, which goes on over lines that end in `\` or inside quotes.
    command: bool,
    next: Next,
    /// Part of the next word was read: quotes may start and end inside a word.
    begun: bool,
    quote: Option<Quote>,
    /// JSON's grammar, in a quoted body.
    json: Option<Code>,
}

impl State {
    /// Colours the next line, with or without its break.
    pub(super) fn line(&mut self, line: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        let l = unbroken(line);
        self.words(l, ss, kinds, runs);
        push(runs, Kind::Plain, line.len() - l.len());
    }

    fn words(&mut self, l: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        let mut at = 0;
        if !self.command {
            let t = l.trim_start();
            let is_curl = t
                .strip_prefix("curl")
                .is_some_and(|r| r.is_empty() || r.starts_with(char::is_whitespace));
            if !is_curl {
                let kind = if t.starts_with('#') {
                    Kind::Comment
                } else {
                    Kind::Plain
                };
                push(runs, kind, l.len());
                return;
            }
            at = l.len() - t.len() + 4;
            push(runs, Kind::Plain, at - 4);
            push(runs, MARK, 4);
            self.command = true;
        }
        while at < l.len() {
            let rest = &l[at..];
            at += if let Some(q) = self.quote {
                self.quoted(rest, q, ss, kinds, runs)
            } else if rest.trim_end() == "\\" {
                // The command goes on in the next line.
                push(runs, Kind::Plain, rest.len());
                self.end_word();
                return;
            } else if rest.starts_with(char::is_whitespace) {
                let n = rest.len() - rest.trim_start().len();
                push(runs, Kind::Plain, n);
                self.end_word();
                n
            } else if let Some((q, n)) = opens(rest) {
                self.quote = Some(q);
                self.begun = true;
                push(runs, self.kind(), n);
                let body = &rest[n..];
                if self.next == Next::Data
                    && q != Quote::Double
                    && body.trim_start().starts_with(['{', '['])
                {
                    self.json = grammar(ss, "json");
                }
                n
            } else {
                self.bare(rest, runs)
            };
        }
        if self.quote.is_none() {
            *self = State::default();
        }
    }

    fn end_word(&mut self) {
        if self.begun {
            self.begun = false;
            self.next = Next::Any;
        }
    }

    /// What's in quotes `q`, and the quote that ends it if it's on this line. Gives its length.
    fn quoted(
        &mut self,
        s: &str,
        q: Quote,
        ss: &SyntaxSet,
        kinds: &mut Kinds,
        runs: &mut Runs,
    ) -> usize {
        let end = ends(s, q);
        let own = &s[..end.unwrap_or(s.len())];
        if self.json.is_some() {
            body_line(&mut self.json, Some("json"), own, ss, kinds, runs);
        } else {
            self.value(own, runs);
        }
        if end.is_none() {
            return s.len();
        }
        push(runs, self.kind(), 1);
        self.quote = None;
        self.json = None;
        own.len() + 1
    }

    /// A word, or part of one, outside quotes. Gives its length.
    fn bare(&mut self, s: &str, runs: &mut Runs) -> usize {
        let mut end = s.len();
        let mut escaped = false;
        for (i, c) in s.char_indices() {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c.is_whitespace() || matches!(c, '\'' | '"') || s[i..].starts_with("$'") {
                end = i;
                break;
            }
        }
        let word = &s[..end];
        if self.begun || self.next != Next::Any || !word.starts_with('-') {
            self.begun = true;
            self.value(word, runs);
            return end;
        }
        if let Some(long) = word.strip_prefix("--") {
            // `--name=value`, which Ferry reads though curl doesn't.
            let name = long.split('=').next().unwrap_or(long);
            push(runs, Kind::Attr, 2 + name.len());
            if long_takes_value(name) {
                self.next = after(name);
            }
            if let Some(value) = long[name.len()..].strip_prefix('=') {
                push(runs, Kind::Plain, 1);
                self.begun = true;
                self.value(value, runs);
            }
            return end;
        }
        // Letters may share a dash, and the last one's value may follow it: `-sXPOST`.
        for (i, c) in word.char_indices().skip(1) {
            if short_takes_value(c) {
                self.next = after(match c {
                    'X' => "request",
                    'H' => "header",
                    'd' => "data",
                    _ => "",
                });
                let value = &word[i + c.len_utf8()..];
                push(runs, Kind::Attr, word.len() - value.len());
                self.begun = !value.is_empty();
                self.value(value, runs);
                return end;
            }
        }
        push(runs, Kind::Attr, word.len());
        end
    }

    /// Colours (part of) the word as what it is.
    fn value(&self, s: &str, runs: &mut Runs) {
        match self.next {
            Next::Any | Next::Url => url(s, runs),
            Next::Header if name_and_value(s, runs).is_some() => {}
            _ => text(s, self.kind(), runs),
        }
    }

    fn kind(&self) -> Kind {
        match self.next {
            Next::Any | Next::Url => Kind::Url,
            Next::Method => Kind::Keyword,
            _ => Kind::Str,
        }
    }
}

/// What follows the option `--name`, one that takes a value.
fn after(name: &str) -> Next {
    match name {
        "request" => Next::Method,
        "header" | "proxy-header" => Next::Header,
        "url" => Next::Url,
        "json" => Next::Data,
        n if n.starts_with("data") => Next::Data,
        _ => Next::Value,
    }
}

/// The quote `s` starts with, and its length.
fn opens(s: &str) -> Option<(Quote, usize)> {
    if s.starts_with("$'") {
        Some((Quote::Ansi, 2))
    } else if s.starts_with('\'') {
        Some((Quote::Single, 1))
    } else {
        s.starts_with('"').then_some((Quote::Double, 1))
    }
}

/// Where in `s` the quote it's in ends.
fn ends(s: &str, q: Quote) -> Option<usize> {
    let mut escaped = false;
    s.bytes().position(|b| {
        if escaped {
            escaped = false;
            return false;
        }
        escaped = b == b'\\' && q != Quote::Single;
        b == if q == Quote::Double { b'"' } else { b'\'' }
    })
}

#[cfg(test)]
mod tests {
    use super::super::Kind;
    use super::super::tests::{has, lines_of};

    #[test]
    fn each_word_is_coloured_as_what_it_is_to_curl() {
        let l = lines_of(
            "a.curl",
            r#"# makes one
curl -sSXPOST 'https://a.test/x?b=1' \
  -H "Accept: {{kind}}" --compressed \
  -o out.json --data-raw '{
    "id": {{id}}, "n": 2
  }'
curl --request PUT --header 'A: b' -d "it's \"on\"" https://b.test
not a command
"#,
        );
        has(&l[0], Kind::Comment, "# makes one");
        has(&l[1], Kind::Keyword, "curl");
        has(&l[1], Kind::Attr, "-sSX");
        has(&l[1], Kind::Keyword, "POST");
        has(&l[1], Kind::Url, "'https://a.test/x");
        has(&l[1], Kind::Attr, "b");
        has(&l[2], Kind::Attr, "Accept");
        has(&l[2], Kind::Function, "{{kind}}");
        has(&l[2], Kind::Attr, "--compressed");
        has(&l[3], Kind::Str, "out.json");
        // The body goes on inside its quotes, over lines.
        has(&l[4], Kind::Attr, "\"id\"");
        has(&l[4], Kind::Function, "{{id}}");
        has(&l[4], Kind::Number, "2");
        has(&l[5], Kind::Str, "'");
        has(&l[6], Kind::Keyword, "curl");
        has(&l[6], Kind::Keyword, "PUT");
        has(&l[6], Kind::Attr, "A");
        has(&l[6], Kind::Str, r#""it's \"on\"""#);
        has(&l[6], Kind::Url, "https://b.test");
        assert_eq!(l[7], [(Kind::Plain, "not a command".to_string())]);
    }
}
