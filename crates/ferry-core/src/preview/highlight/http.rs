//! Colours for HTTP request files (`.http`, `.rest`), as `ferry_request` reads them: `###` lines,
//! variables, request lines, headers, bodies and scripts. Bodies and scripts are coloured by the
//! grammar of what they hold (JSON, XML, GraphQL, Lua...), and so are a multipart body's parts. Which part a line is in follows from
//! the lines above it, so the state between lines says that.

use syntect::parsing::SyntaxSet;

use super::{Code, Kind, Kinds, cut, push};

pub(super) type Runs = Vec<(u8, u32)>;

/// `{{name}}`, wherever a variable is filled in.
pub(super) const VAR: Kind = Kind::Function;
/// What marks a part of the file: a script's `<` and braces, `[form]`, a multipart boundary.
pub(super) const MARK: Kind = Kind::Keyword;

/// Where the next line is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum At {
    /// Before a request line.
    #[default]
    Top,
    /// After it: more of the query, then headers.
    Headers,
    /// In a body, with nothing of it seen yet.
    BodyStart,
    /// In a body its own grammar colours, or one without a grammar.
    Body,
    /// In a body of `key = value` lines.
    Form,
    /// In the headers of a multipart body's part.
    PartHeaders,
    /// After them, with nothing of the part seen yet.
    PartStart,
    /// In a Lua script, with this many braces open.
    Lua { depth: usize },
    /// In a JavaScript script, up to `%}`.
    Js,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct State {
    at: At,
    /// What the request's method or Content-Type says its body is: an extension that picks a
    /// grammar, or "form".
    body: Option<&'static str>,
    /// The body's or script's grammar.
    code: Option<Code>,
    /// In a multipart body: the line between its parts.
    boundary: Option<String>,
}

impl State {
    /// Colours the next line, with or without its break.
    pub(super) fn line(&mut self, line: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        let l = unbroken(line);
        match self.at {
            At::Lua { .. } | At::Js => self.script(l, ss, kinds, runs),
            // These end any part of a request.
            _ if l.starts_with("###") => {
                *self = State::default();
                metadata(l, runs);
            }
            _ if l.starts_with('>') => self.script_start(l, ss, kinds, runs),
            At::Top => self.top(l, ss, kinds, runs),
            At::Headers => self.header(l, ss, kinds, runs),
            _ => self.body(l, ss, kinds, runs),
        }
        push(runs, Kind::Plain, line.len() - l.len());
    }

    fn top(&mut self, l: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        let t = l.trim_start();
        if t.starts_with("###") {
            metadata(l, runs);
        } else if is_comment(t) || t.starts_with("--") {
            push(runs, Kind::Comment, l.len());
        } else if l.starts_with('<') {
            self.script_start(l, ss, kinds, runs);
        } else if !variable(l, runs) {
            let method = l.len()
                - l.trim_start_matches(|c: char| c.is_ascii_alphabetic())
                    .len();
            let rest = &l[method..];
            if method == 0 || !rest.starts_with([' ', '\t']) {
                push(runs, Kind::Plain, l.len());
                return;
            }
            push(runs, Kind::Keyword, method);
            url(rest, runs);
            self.at = At::Headers;
            self.body = match l[..method].to_ascii_uppercase().as_str() {
                "GRAPHQL" | "GQL" => Some("graphql"),
                "GRPC" => Some("json"),
                _ => None,
            };
        }
    }

    fn header(&mut self, l: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        let t = l.trim_start();
        if t.is_empty() {
            push(runs, Kind::Plain, l.len());
            self.at = At::BodyStart;
        } else if is_comment(t) {
            push(runs, Kind::Comment, l.len());
        } else if t.starts_with(['?', '&']) {
            url(l, runs);
        } else if t.starts_with(['{', '[', '<']) {
            // A body needs no blank line before it when it starts as one.
            self.at = At::BodyStart;
            self.body(l, ss, kinds, runs);
        } else if variable(l, runs) {
            // Such a line is read as a blank one, which ends the headers.
            self.at = At::BodyStart;
        } else if let Some((name, value)) = name_and_value(l, runs) {
            if name.eq_ignore_ascii_case("content-type") && self.body.is_none() {
                self.body = content(value);
            }
        } else {
            push(runs, Kind::Plain, l.len());
        }
    }

    fn body(&mut self, l: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        let t = l.trim();
        if self.at == At::BodyStart {
            if t.is_empty() {
                push(runs, Kind::Plain, l.len());
                return;
            }
            self.at = At::Body;
            if t.starts_with("[form]") || t.starts_with("[form-urlencoded]") {
                self.at = At::Form;
                push(runs, MARK, l.len());
                return;
            } else if t.starts_with("--") {
                self.boundary = Some(t.to_string());
            } else if self.body == Some("form") {
                self.at = At::Form;
            } else if !is_file(t) {
                self.sniff(t, ss);
            }
        }
        if let Some(b) = &self.boundary
            && let Some(end) = t.strip_prefix(b.as_str())
            && matches!(end, "" | "--")
        {
            push(runs, MARK, l.len());
            // After the last one there is nothing more to send.
            self.at = if end.is_empty() {
                At::PartHeaders
            } else {
                At::Body
            };
            self.body = None;
            self.code = None;
            return;
        }
        if self.at == At::PartStart && !t.is_empty() {
            self.at = At::Body;
            if !is_file(t) {
                self.sniff(t, ss);
            }
        }
        if self.code.is_none() && is_file(t) {
            file(l, runs);
            return;
        }
        match self.at {
            At::Form if t.starts_with('#') => push(runs, Kind::Comment, l.len()),
            At::Form => form(l, runs),
            At::PartHeaders if t.is_empty() => {
                push(runs, Kind::Plain, l.len());
                self.at = At::PartStart;
            }
            At::PartHeaders => match name_and_value(l, runs) {
                Some((name, value)) if name.eq_ignore_ascii_case("content-type") => {
                    self.body = content(value).filter(|is| *is != "form");
                }
                Some(_) => {}
                None => push(runs, Kind::Plain, l.len()),
            },
            _ => body_line(&mut self.code, self.body, l, ss, kinds, runs),
        }
    }

    /// Picks the grammar of a body that starts with `t`.
    fn sniff(&mut self, t: &str, ss: &SyntaxSet) {
        self.body = self.body.or(match t.as_bytes().first() {
            Some(b'{' | b'[') => Some("json"),
            Some(b'<') => Some("xml"),
            _ => None,
        });
        self.code = self.body.and_then(|x| grammar(ss, x));
    }

    /// A script's first line: `< {`, `> {%` or a file's name.
    fn script_start(&mut self, l: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        *self = State::default();
        let rest = l[1..].trim_start_matches([' ', '\t']);
        let (open, at, lang) = if rest.starts_with("{%") {
            (2, At::Js, "js")
        } else if rest.starts_with('{') {
            (1, At::Lua { depth: 1 }, "lua")
        } else {
            file(l, runs);
            return;
        };
        self.at = at;
        self.code = grammar(ss, lang);
        let code = l.len() - rest.len() + open;
        push(runs, MARK, code);
        self.script(&l[code..], ss, kinds, runs);
    }

    fn script(&mut self, l: &str, ss: &SyntaxSet, kinds: &mut Kinds, runs: &mut Runs) {
        // The script ends where the parser ends it: it counts the braces in strings too.
        let end = match &mut self.at {
            At::Lua { depth } => l
                .bytes()
                .position(|b| {
                    match b {
                        b'{' => *depth += 1,
                        b'}' => *depth -= 1,
                        _ => {}
                    }
                    *depth == 0
                })
                .map(|i| (i, 1)),
            _ => l.find("%}").map(|i| (i, 2)),
        };
        let Some((end, close)) = end else {
            code_line(&mut self.code, l, ss, kinds, runs);
            return;
        };
        code_line(&mut self.code, &l[..end], ss, kinds, runs);
        push(runs, MARK, close);
        push(runs, Kind::Plain, l.len() - end - close);
        *self = State::default();
    }
}

/// A line without its break.
pub(super) fn unbroken(line: &str) -> &str {
    let l = line.strip_suffix('\n').unwrap_or(line);
    l.strip_suffix('\r').unwrap_or(l)
}

/// Colours `l`, a line of a script, with its grammar if there is one.
pub(super) fn code_line(
    code: &mut Option<Code>,
    l: &str,
    ss: &SyntaxSet,
    kinds: &mut Kinds,
    runs: &mut Runs,
) {
    if let Some(c) = code
        && c.line(&format!("{l}\n"), ss, kinds, runs)
    {
        cut(runs, 1);
    } else {
        push(runs, Kind::Plain, l.len());
    }
}

/// Colours `l`, a line of a body in language `lang`, with its grammar and its variables.
pub(super) fn body_line(
    code: &mut Option<Code>,
    lang: Option<&str>,
    l: &str,
    ss: &SyntaxSet,
    kinds: &mut Kinds,
    runs: &mut Runs,
) {
    let mut own = Runs::new();
    code_line(code, &without_vars(l), ss, kinds, &mut own);
    if lang == Some("json") {
        json_keys(l, &mut own);
    }
    with_vars(l, &own, runs);
}

pub(super) fn grammar(ss: &SyntaxSet, ext: &str) -> Option<Code> {
    ss.find_syntax_by_extension(ext).map(Code::new)
}

pub(super) fn is_comment(t: &str) -> bool {
    t.starts_with('#') || t.starts_with("//")
}

/// What a Content-Type's body is, as `State::body`.
fn content(value: &str) -> Option<&'static str> {
    let v = value.to_ascii_lowercase();
    [
        ("json", "json"),
        ("graphql", "graphql"),
        ("html", "html"),
        ("xml", "xml"),
        ("javascript", "js"),
        ("yaml", "yaml"),
        ("form", "form"),
    ]
    .iter()
    .find(|(says, _)| v.contains(says))
    .map(|(_, is)| *is)
}

/// Whether a body's line names a file to send: `< a.json`, `<./a.json`; `<a>` is markup.
fn is_file(t: &str) -> bool {
    t.strip_prefix('<').is_some_and(|p| {
        !p.trim().is_empty()
            && (p.starts_with(char::is_whitespace)
                || ["./", "../", "/", "~/"].iter().any(|s| p.starts_with(s)))
    })
}

/// `< file` or `> file`.
fn file(l: &str, runs: &mut Runs) {
    let mark = l.len() - l.trim_start().len() + 1;
    push(runs, MARK, mark);
    text(&l[mark..], Kind::Str, runs);
}

/// A `###` line: `@name value`, `#tag`s or a description.
fn metadata(l: &str, runs: &mut Runs) {
    let t = l.trim_start().trim_start_matches('#').trim_start();
    let marks = l.len() - t.len();
    push(runs, Kind::Heading, marks);
    if t.starts_with('#') {
        push(runs, Kind::Type, t.len());
        return;
    }
    let mut words = t.splitn(2, [' ', '\t']);
    let name = words.next().unwrap_or("");
    if name.len() > 1 && name.starts_with('@') && words.next().is_some() {
        push(runs, Kind::Attr, name.len());
        push(runs, Kind::Heading, t.len() - name.len());
    } else {
        push(runs, Kind::Heading, t.len());
    }
}

/// Colours `@name = value`; false when the line isn't that.
fn variable(l: &str, runs: &mut Runs) -> bool {
    let Some((name, value)) = l
        .trim_start()
        .strip_prefix('@')
        .and_then(|r| r.split_once('='))
    else {
        return false;
    };
    let n = name.trim();
    if n.is_empty()
        || !n
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return false;
    }
    push(runs, Kind::Attr, l.len() - value.len() - 1);
    push(runs, Kind::Plain, 1);
    text(value, Kind::Str, runs);
    true
}

/// Colours `Name: value` and gives the two; None, with nothing coloured, when it isn't that.
pub(super) fn name_and_value<'a>(l: &'a str, runs: &mut Runs) -> Option<(&'a str, &'a str)> {
    let (name, value) = l.split_once(':')?;
    if name.is_empty() || name.contains([' ', '\t', '"', '<', '>', '[', ']', '(', ')', ',']) {
        return None;
    }
    push(runs, Kind::Attr, name.len());
    push(runs, Kind::Plain, 1);
    text(value, Kind::Str, runs);
    Some((name, value))
}

/// An address and its query, or one of the query's own lines, then `HTTP/1.1` if it's there.
pub(super) fn url(s: &str, runs: &mut Runs) {
    let kept = s.trim_end();
    let version = kept
        .rfind([' ', '\t'])
        .map(|i| i + 1)
        .filter(|i| kept[*i..].starts_with("HTTP/"))
        .unwrap_or(s.len());
    let address = &s[..version];
    let query = address.find('?').unwrap_or_else(|| {
        if address.trim_start().starts_with('&') {
            0
        } else {
            address.len()
        }
    });
    text(&address[..query], Kind::Url, runs);
    pairs(&address[query..], runs);
    push(runs, Kind::Number, s.len() - version);
}

/// `a=1&b=2`, with the `?` before it if there is one.
fn pairs(s: &str, runs: &mut Runs) {
    for pair in s.split_inclusive('&') {
        let (p, and) = match pair.strip_suffix('&') {
            Some(p) => (p, 1),
            None => (pair, 0),
        };
        let start = p.len() - p.trim_start().trim_start_matches('?').len();
        push(runs, Kind::Plain, start);
        let (name, value) = p[start..].split_once('=').unwrap_or((&p[start..], ""));
        text(name, Kind::Attr, runs);
        push(
            runs,
            Kind::Plain,
            p.len() - start - name.len() - value.len(),
        );
        text(value, Kind::Str, runs);
        push(runs, Kind::Plain, and);
    }
}

/// A form's line: `key = value`, `key: value` or `a=1&b=2`.
pub(super) fn form(l: &str, runs: &mut Runs) {
    if let Some((name, value)) = l.split_once(" = ") {
        text(name, Kind::Attr, runs);
        push(runs, Kind::Plain, 3);
        text(value, Kind::Str, runs);
    } else if l.contains('=') {
        pairs(l, runs);
    } else if let Some((name, value)) = l.split_once(':') {
        text(name, Kind::Attr, runs);
        push(runs, Kind::Plain, 1);
        text(value, Kind::Str, runs);
    } else {
        text(l, Kind::Plain, runs);
    }
}

/// The `{{variables}}` in `s`.
fn vars(s: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![];
    let mut at = 0;
    while let Some(open) = s[at..].find("{{").map(|i| at + i) {
        let Some(close) = s[open + 2..].find("}}").map(|i| open + 2 + i) else {
            break;
        };
        let name = s[open + 2..close].trim();
        // JSON's own braces can come in twos: `{"a":{"b":{}}}`.
        if name.is_empty() || name.contains(['{', '}', '"', ':']) {
            at = open + 1;
        } else {
            out.push(open..close + 2);
            at = close + 2;
        }
    }
    out
}

/// `s` in `kind`, with its variables in theirs.
pub(super) fn text(s: &str, kind: Kind, runs: &mut Runs) {
    with_vars(s, &[(kind as u8, s.len() as u32)], runs);
}

/// Adds `own`, the runs of `s`, to `runs` with the variables of `s` coloured over them.
fn with_vars(s: &str, own: &[(u8, u32)], runs: &mut Runs) {
    let vars = vars(s);
    let mut at = 0;
    for &(kind, n) in own {
        let end = at + n as usize;
        while at < end {
            // Each step ends where the run does, or where a variable starts or ends.
            let var = vars.iter().find(|v| v.end > at);
            let (to, inside) = match var {
                Some(v) if v.start <= at => (v.end.min(end), true),
                Some(v) => (v.start.min(end), false),
                None => (end, false),
            };
            let n = (to - at) as u32;
            let k = if inside { VAR as u8 } else { kind };
            match runs.last_mut() {
                Some((last, m)) if *last == k => *m += n,
                _ => runs.push((k, n)),
            }
            at = to;
        }
    }
}

/// `l` with digits for its variables: `{"id": {{id}}}` is no JSON until they're filled in, and
/// its braces would put the grammar off for the lines below.
fn without_vars(l: &str) -> String {
    let mut out = String::with_capacity(l.len());
    let mut at = 0;
    for v in vars(l) {
        out.push_str(&l[at..v.start]);
        out.extend(std::iter::repeat_n('1', v.len()));
        at = v.end;
    }
    out.push_str(&l[at..]);
    out
}

/// Names a JSON object's keys apart from its strings, as in a JSON file: this grammar gives both
/// one scope.
fn json_keys(l: &str, runs: &mut Runs) {
    let mut at = 0;
    for (k, n) in runs {
        at += *n as usize;
        if *k == Kind::Str as u8 && l[at..].trim_start().starts_with(':') {
            *k = Kind::Attr as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{has, lines_of};
    use super::super::{Kind, LineState, colour, colour_lines, first_state};

    const FILE: &str = r#"@host = https://a.test

### Makes a user
### @name New user
### #users #smoke
# a comment
< { local x = {1}
  ferry.set("n", x) }
POST {{host}}/users?page=2
    &size={{n}} HTTP/1.1
Content-Type: application/json
// another

{
  "id": {{id}},
  "name": "a {{who}} b"
}
> {%
  client.log("hi");
%}

###
GET https://a.test/x
"#;

    fn lines(text: &str) -> Vec<Vec<(Kind, String)>> {
        lines_of("a.http", text)
    }

    #[test]
    fn each_part_has_its_colours() {
        let l = lines(FILE);
        has(&l[0], Kind::Attr, "@host");
        has(&l[0], Kind::Str, "https://a.test");
        has(&l[2], Kind::Heading, "### Makes a user");
        has(&l[3], Kind::Attr, "@name");
        has(&l[3], Kind::Heading, "New user");
        has(&l[4], Kind::Type, "#users #smoke");
        has(&l[5], Kind::Comment, "# a comment");
        // The script is Lua up to the brace that closes it.
        has(&l[6], Kind::Keyword, "< {");
        has(&l[6], Kind::Number, "1");
        has(&l[7], Kind::Str, "\"n\"");
        has(&l[7], Kind::Keyword, "}");
        has(&l[8], Kind::Keyword, "POST");
        has(&l[8], Kind::Function, "{{host}}");
        has(&l[8], Kind::Url, "/users");
        has(&l[8], Kind::Attr, "page");
        has(&l[8], Kind::Str, "2");
        has(&l[9], Kind::Attr, "size");
        has(&l[9], Kind::Function, "{{n}}");
        has(&l[9], Kind::Number, "HTTP/1.1");
        has(&l[10], Kind::Attr, "Content-Type");
        has(&l[10], Kind::Str, "application/json");
        has(&l[11], Kind::Comment, "// another");
        // A variable where JSON has a value doesn't put the lines below off.
        has(&l[14], Kind::Attr, "\"id\"");
        has(&l[14], Kind::Function, "{{id}}");
        has(&l[15], Kind::Attr, "\"name\"");
        has(&l[15], Kind::Str, "\"a");
        has(&l[15], Kind::Function, "{{who}}");
        has(&l[17], Kind::Keyword, "> {%");
        has(&l[18], Kind::Str, "\"hi\"");
        has(&l[19], Kind::Keyword, "%}");
        has(&l[22], Kind::Keyword, "GET");
        has(&l[22], Kind::Url, "https://a.test/x");
    }

    #[test]
    fn bodies_are_coloured_as_what_they_hold() {
        let l = lines("POST http://a\n\n<a b=\"c\">d</a>\n");
        has(&l[2], Kind::Tag, "a");
        let l = lines("GRAPHQL http://a\n\nquery Q { me }\n");
        has(&l[2], Kind::Keyword, "query");
        let l = lines("POST http://a\n\n< ./a.json\n");
        has(&l[2], Kind::Keyword, "<");
        has(&l[2], Kind::Str, "./a.json");
        let l = lines("POST http://a\n[form]\nname = Ann\nphoto = < a.png\n");
        has(&l[1], Kind::Keyword, "[form]");
        has(&l[2], Kind::Attr, "name");
        has(&l[2], Kind::Str, "Ann");
        let l = lines(
            "POST http://a\nContent-Type: application/x-www-form-urlencoded\n\na=1&b={{c}}\n",
        );
        has(&l[3], Kind::Attr, "b");
        has(&l[3], Kind::Function, "{{c}}");
        let l = lines(
            "POST http://a\nContent-Type: multipart/form-data; boundary=x\n\n--x\nContent-Type: text/plain\n\na: b\n--x--\n",
        );
        has(&l[3], Kind::Keyword, "--x");
        has(&l[4], Kind::Attr, "Content-Type");
        assert_eq!(l[6], [(Kind::Plain, "a: b".to_string())]);
        has(&l[7], Kind::Keyword, "--x--");
        // A part is what its Content-Type says, or what it starts as.
        let l = lines(
            "POST http://a\n\n--x\nContent-Type: application/json\n\n{\"a\":\n--1}\n--x\n\n<b>c</b>\n--x\n\n< d.png\n--x--\n",
        );
        has(&l[5], Kind::Attr, "\"a\"");
        has(&l[7], Kind::Keyword, "--x");
        has(&l[9], Kind::Tag, "b");
        has(&l[12], Kind::Str, "d.png");
        has(&l[13], Kind::Keyword, "--x--");
        // Text says nothing of itself, and closing braces aren't variables.
        let l = lines("POST http://a\n\nhello {there}\n###\nPOST http://a\n\n{\"a\":{\"b\":{}}}\n");
        assert_eq!(l[2], [(Kind::Plain, "hello {there}".to_string())]);
        assert!(l[6].iter().all(|(k, _)| *k != Kind::Function), "{:?}", l[6]);
    }

    /// The preview's pieces come out as the whole does, with Windows' line breaks too.
    #[test]
    fn a_piece_goes_on_from_the_one_before() {
        let flat = |runs: Option<Vec<(u8, u32)>>| -> Vec<u8> {
            runs.expect("coloured")
                .iter()
                .flat_map(|(k, n)| std::iter::repeat_n(*k, *n as usize))
                .collect()
        };
        for file in [FILE.to_string(), FILE.replace('\n', "\r\n")] {
            let whole = flat(colour("whole.http", "a.http", 0, &file, None).runs);
            assert_eq!(whole.len(), file.len());
            let at = file.find("  \"name\"").unwrap();
            let one = colour("cut.http", "a.http", 0, &file[..at], Some(at as u64));
            let two = colour("cut.http", "a.http", at as u64, &file[at..], None);
            assert_eq!([flat(one.runs), flat(two.runs)].concat(), whole);
        }
    }

    #[test]
    fn an_edit_colours_no_further_than_its_request() {
        let mut lines: Vec<String> = FILE.lines().map(String::from).collect();
        let first = first_state("a.http", "").expect("coloured");
        let all = colour_lines(first, &lines, &[], usize::MAX);
        let old: Vec<Option<LineState>> = all.after.iter().cloned().map(Some).collect();
        let again = |lines: &[String], i: usize| {
            colour_lines(all.after[i - 1].clone(), &lines[i..], &old[i..], 0)
        };
        lines[8] = "PUT {{host}}/users".into();
        let got = again(&lines, 8);
        assert!(got.met);
        assert_eq!(got.runs.len(), 1);
        // Another kind of body reaches the end of it.
        lines[10] = "Content-Type: text/xml".into();
        let got = again(&lines, 10);
        assert!(got.met);
        assert!(
            got.runs.len() > 1 && got.runs.len() <= 8,
            "{}",
            got.runs.len()
        );
    }
}
