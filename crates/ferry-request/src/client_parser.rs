//! Hand-written parser for `.http` / `.rest` request collections.
//!
//! The format is line-oriented:
//!
//! ```text
//! ### description / @name value / #tag   metadata (any number of lines)
//! < pre-script                           optional pre-request script
//! METHOD URL [HTTP/x.y]                  request line
//!     ?key=value                         optional query continuation lines
//!     &key=value
//! Name: value                            headers, up to a blank line
//!
//! body                                   up to `>`, `###` or end of file
//! > post-script                          optional post-response script
//! ```
//!
//! Scripts are `{% js/ts %}`, `{ lua }` or a file name. Comment lines (`#` or
//! `//`) are allowed between metadata, scripts, query continuation lines and
//! headers. Input that does not fit is reported as a [`ParseError`] with a
//! 1-based line number instead of being reinterpreted as body text.

use std::fmt;
use std::ops::Range;

use crate::http_request::{
    Body, FormField, FormFieldValue, Headers, HttpRequest, MultipartPart, PartContent,
    RequestEntry, RequestLine, Script, Url, UrlSegment,
};
use crate::metadata::{parse_line_text, Metadata};

/// A syntax error in a `.http` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// 1-based line number where the problem was found.
    pub line: usize,
    /// What is wrong, and usually how to fix it.
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

type PResult<T> = Result<T, ParseError>;

fn err<T>(line: usize, message: impl Into<String>) -> PResult<T> {
    Err(ParseError {
        line,
        message: message.into(),
    })
}

/// Line cursor over the source. Lines exclude `\n` and a trailing `\r`.
struct Cursor<'a> {
    src: &'a str,
    /// Byte offset of the start of the next line.
    pos: usize,
    /// 1-based number of the next line.
    line: usize,
}

impl<'a> Cursor<'a> {
    fn new(src: &'a str) -> Self {
        Cursor {
            src,
            pos: 0,
            line: 1,
        }
    }

    fn peek(&self) -> Option<&'a str> {
        if self.pos >= self.src.len() {
            return None;
        }
        let rest = &self.src[self.pos..];
        let line = rest.find('\n').map_or(rest, |i| &rest[..i]);
        Some(line.strip_suffix('\r').unwrap_or(line))
    }

    /// Consume the next line, returning it and its line number.
    fn next(&mut self) -> Option<(&'a str, usize)> {
        let line = self.peek()?;
        let n = self.line;
        self.seek_line_end(self.pos);
        Some((line, n))
    }

    /// Move to the start of the line after the one containing byte `at`.
    fn seek_line_end(&mut self, at: usize) {
        let rest = &self.src[self.pos..];
        let end = match self.src[at..].find('\n') {
            Some(i) => at + i + 1,
            None => self.src.len(),
        };
        self.line += rest[..end - self.pos].matches('\n').count();
        self.pos = end;
    }

    /// Byte offset of `s`, which must be a subslice of the source.
    fn offset_of(&self, s: &str) -> usize {
        s.as_ptr() as usize - self.src.as_ptr() as usize
    }
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// `#` / `//` comment (not a `###` metadata line).
fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("//") || (t.starts_with('#') && !t.starts_with("###"))
}

/// Lines allowed between metadata lines: blank, comments and Lua-style `--`
/// comments used by collections shared with the server.
fn is_metadata_filler(line: &str) -> bool {
    is_blank(line) || is_comment(line) || line.trim_start().starts_with("--")
}

fn metadata_text(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix("###")
}

/// Parse a request collection.
pub fn request_collection(input: &str) -> Result<Vec<RequestEntry<'_>>, ParseError> {
    Ok(request_collection_with_spans(input)?
        .into_iter()
        .map(|(e, _)| e)
        .collect())
}

/// Byte ranges of one request's parts in the source, for rewriting a request
/// in place without touching its metadata, scripts or neighbours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestSpans {
    /// The request line plus any `?` / `&` continuation lines.
    pub line: Range<usize>,
    /// Header lines, including the blank line that ends them.
    pub headers: Range<usize>,
    /// Body lines up to the post-script, the next `###` or the end of the
    /// file, trailing blank lines included. Empty when there is no body.
    pub body: Range<usize>,
}

/// [`request_collection`] plus where each request sits in `input`.
pub fn request_collection_with_spans(
    input: &str,
) -> Result<Vec<(RequestEntry<'_>, RequestSpans)>, ParseError> {
    let mut cur = Cursor::new(input);
    let mut entries = Vec::new();
    loop {
        let mut metadata = Metadata::default();
        loop {
            match cur.peek() {
                // Trailing metadata with no request after it is allowed.
                None => return Ok(entries),
                Some(l) => {
                    if let Some(text) = metadata_text(l) {
                        metadata.add(parse_line_text(text));
                    } else if !is_metadata_filler(l) {
                        break;
                    }
                    cur.next();
                }
            }
        }
        entries.push(request_entry(&mut cur, metadata)?);
    }
}

/// Skip blank and comment lines.
fn skip_filler(cur: &mut Cursor<'_>) {
    while cur.peek().is_some_and(|l| is_blank(l) || is_comment(l)) {
        cur.next();
    }
}

fn request_entry<'a>(
    cur: &mut Cursor<'a>,
    metadata: Metadata<'a>,
) -> PResult<(RequestEntry<'a>, RequestSpans)> {
    let pre_script = if cur.peek().is_some_and(|l| l.starts_with('<')) {
        let s = script(cur, '<')?;
        skip_filler(cur);
        Some(s)
    } else {
        None
    };

    let (request, spans) = http_request(cur)?;

    let post_script = if cur.peek().is_some_and(|l| l.starts_with('>')) {
        Some(script(cur, '>')?)
    } else {
        None
    };

    let entry = RequestEntry {
        metadata,
        pre_script,
        request,
        post_script,
    };
    Ok((entry, spans))
}

fn http_request<'a>(cur: &mut Cursor<'a>) -> PResult<(HttpRequest<'a>, RequestSpans)> {
    let start = cur.pos;
    let request_line = request_line(cur)?;
    let line_end = cur.pos;
    let (headers, has_body) = headers(cur)?;
    let headers_end = cur.pos;
    let raw_body = if has_body { body(cur) } else { None };
    let body = coerce_body_by_content_type(&headers, raw_body.map(interpret_body));
    let spans = RequestSpans {
        line: start..line_end,
        headers: line_end..headers_end,
        body: headers_end..cur.pos,
    };
    let request = HttpRequest {
        request_line,
        headers,
        body,
    };
    Ok((request, spans))
}

/// Split a trailing `HTTP/x.y` token off `s`.
fn split_version(s: &str) -> (&str, Option<&str>) {
    if let Some(i) = s.rfind([' ', '\t']) {
        let last = &s[i + 1..];
        if let Some(v) = last.strip_prefix("HTTP/")
            && !v.is_empty()
            && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        {
            return (s[..i].trim_end(), Some(last));
        }
    }
    (s, None)
}

/// Byte index of the first whitespace outside a `{{ ... }}` placeholder.
fn bare_whitespace(s: &str) -> Option<usize> {
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with("{{")
            && let Some(close) = s[i + 2..].find("}}")
        {
            i += 2 + close + 2;
            continue;
        }
        let c = s[i..].chars().next().unwrap_or(' ');
        if c.is_whitespace() {
            return Some(i);
        }
        i += c.len_utf8();
    }
    None
}

fn request_line<'a>(cur: &mut Cursor<'a>) -> PResult<RequestLine<'a>> {
    let Some((line, n)) = cur.next() else {
        return err(
            cur.line,
            "expected a request line `METHOD URL [HTTP/version]`",
        );
    };
    if line.starts_with('>') {
        return err(
            n,
            "unexpected `>` script: a request has at most one post-response script, \
             and it must follow the request",
        );
    }
    let method_len = line
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(line.len());
    let after = &line[method_len..];
    if method_len == 0 || !after.starts_with([' ', '\t']) {
        return err(
            n,
            format!(
                "expected a request line `METHOD URL [HTTP/version]`, found `{}`",
                line.trim()
            ),
        );
    }
    let method = &line[..method_len];
    let (url, mut http_version) = split_version(after.trim());
    if url.is_empty() {
        return err(n, format!("missing URL after `{method}`"));
    }
    if let Some(i) = bare_whitespace(url) {
        return err(
            n,
            format!(
                "unexpected `{}` after the URL; encode spaces as %20",
                url[i..].trim()
            ),
        );
    }

    // `?` / `&` continuation lines (IntelliJ style multi-line query strings).
    let mut extra: Vec<&'a str> = Vec::new();
    while let Some(l) = cur.peek() {
        let t = l.trim();
        if t.starts_with('?') || t.starts_with('&') {
            let (piece, v) = split_version(t);
            if let Some(i) = bare_whitespace(piece) {
                return err(
                    cur.line,
                    format!(
                        "unexpected `{}` in query continuation; encode spaces as %20",
                        piece[i..].trim()
                    ),
                );
            }
            if v.is_some() {
                http_version = v;
            }
            extra.push(piece);
        } else if !is_comment(l) {
            break;
        }
        cur.next();
    }

    let mut url = segment_url(url);
    if let Url::Segments { query_params, .. } = &mut url {
        for piece in extra {
            push_segments(piece, query_params);
        }
    }
    Ok(RequestLine {
        method,
        url,
        http_version,
    })
}

/// Parse headers. Returns the headers and whether a body may follow (the
/// header block ended with a blank line or a body-looking line).
fn headers<'a>(cur: &mut Cursor<'a>) -> PResult<(Headers<'a>, bool)> {
    let mut out = Vec::new();
    while let Some(l) = cur.peek() {
        if is_blank(l) {
            cur.next();
            return Ok((Headers(out), true));
        }
        if l.starts_with('>') || l.starts_with("###") {
            return Ok((Headers(out), false));
        }
        if is_comment(l) {
            cur.next();
            continue;
        }
        if l.trim_start().starts_with(['{', '[', '<']) {
            // Body without the separating blank line.
            return Ok((Headers(out), true));
        }
        let key_len = l
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(c, ':' | '"' | '<' | '>' | '[' | ']' | '(' | ')' | ',')
            })
            .unwrap_or(l.len());
        match l[key_len..].strip_prefix(':') {
            Some(value) if key_len > 0 => {
                out.push((&l[..key_len], value.trim()));
                cur.next();
            }
            _ => {
                return err(
                    cur.line,
                    format!(
                        "invalid header `{}`: expected `Name: value` (put a blank line \
                         between the headers and the body)",
                        l.trim()
                    ),
                );
            }
        }
    }
    Ok((Headers(out), false))
}

/// Body lines up to a `>` script, a `###` separator or the end of input.
fn body(cur: &mut Cursor<'_>) -> Option<String> {
    let start = cur.pos;
    let mut end = start;
    while let Some(l) = cur.peek() {
        if l.starts_with('>') || l.starts_with("###") {
            break;
        }
        end = cur.pos + l.len();
        cur.next();
    }
    let raw = cur.src[start..end].trim();
    if raw.is_empty() {
        return None;
    }
    Some(if raw.contains('\r') {
        raw.lines().collect::<Vec<_>>().join("\n")
    } else {
        raw.to_owned()
    })
}

/// Parse a `<` / `>` script starting at the current line.
fn script<'a>(cur: &mut Cursor<'a>, marker: char) -> PResult<Script<'a>> {
    let line = cur.peek().unwrap_or_default();
    let n = cur.line;
    let rest = line[marker.len_utf8()..].trim_start_matches([' ', '\t']);
    let start = cur.offset_of(rest);
    let src = cur.src;

    let (script, close_end) = if rest.starts_with("{%") {
        let content_start = start + 2;
        let Some(close) = src[content_start..].find("%}") else {
            return err(n, format!("unclosed `{marker} {{%` script: missing `%}}`"));
        };
        let close = content_start + close;
        (Script::Inline(src[content_start..close].trim()), close + 2)
    } else if rest.starts_with('{') {
        let content_start = start + 1;
        let mut depth = 1usize;
        let mut close = None;
        for (i, b) in src.as_bytes()[content_start..].iter().enumerate() {
            match b {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(content_start + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else {
            return err(
                n,
                format!("unclosed `{marker} {{` Lua script: missing `}}`"),
            );
        };
        (
            Script::LuaInline(src[content_start..close].trim()),
            close + 1,
        )
    } else {
        let name = rest.trim();
        if name.is_empty() {
            return err(n, format!("missing script after `{marker}`"));
        }
        cur.next();
        return Ok(Script::File(name));
    };

    let tail_end = src[close_end..]
        .find('\n')
        .map_or(src.len(), |i| close_end + i);
    let tail = src[close_end..tail_end].trim();
    if !tail.is_empty() {
        let close_line = n + src[start..close_end].matches('\n').count();
        return err(
            close_line,
            format!("unexpected `{tail}` after the end of the script"),
        );
    }
    cur.seek_line_end(close_end);
    Ok(script)
}

/// Append the `Text` / `Variable` segments of `s` to `out`. Only a valid
/// `{{ name }}` (letters, digits, `_`) becomes a `Variable`; anything else,
/// such as `{{$uuid}}`, stays literal text.
fn push_segments<'a>(s: &'a str, out: &mut Vec<UrlSegment<'a>>) {
    let mut text_start = 0;
    let mut i = 0;
    while let Some(open) = s[i..].find("{{") {
        let open = i + open;
        let inner_start = open + 2;
        let Some(close) = s[inner_start..].find("}}") else {
            break;
        };
        let close = inner_start + close;
        let name = s[inner_start..close].trim_matches([' ', '\t']);
        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            if text_start < open {
                out.push(UrlSegment::Text(&s[text_start..open]));
            }
            out.push(UrlSegment::Variable(name));
            text_start = close + 2;
            i = text_start;
        } else {
            i = inner_start;
        }
    }
    if text_start < s.len() {
        out.push(UrlSegment::Text(&s[text_start..]));
    }
}

/// Split a URL into host (up to the first `/` or `?`), path (up to `?`) and
/// query segments.
fn segment_url(url: &str) -> Url<'_> {
    let host_end = url.find(['/', '?']).unwrap_or(url.len());
    let path_end = url[host_end..]
        .find('?')
        .map_or(url.len(), |i| host_end + i);
    let mut host = Vec::new();
    let mut path = Vec::new();
    let mut query_params = Vec::new();
    push_segments(&url[..host_end], &mut host);
    push_segments(&url[host_end..path_end], &mut path);
    push_segments(&url[path_end..], &mut query_params);
    Url::Segments {
        host,
        path,
        query_params,
    }
}

impl<'a> From<&'a str> for Url<'a> {
    fn from(val: &'a str) -> Self {
        segment_url(val)
    }
}

/// Classify a raw body string into the appropriate [`Body`] variant.
fn interpret_body(raw: String) -> Body {
    let trimmed = raw.trim();
    // Single-line `< path` → file reference body
    if !trimmed.contains('\n')
        && let Some(path) = trimmed.strip_prefix('<')
        && !path.trim().is_empty()
        // `< path` (JetBrains) or an explicit relative/absolute path (`<./x`);
        // markup such as `<root/>` is a raw body.
        && (path.starts_with(char::is_whitespace)
            || path.starts_with("./")
            || path.starts_with("../")
            || path.starts_with('/')
            || path.starts_with("~/"))
    {
        return Body::File(path.trim().to_string());
    }
    // First non-empty line starts with `--` → try multipart
    if trimmed.starts_with("--")
        && let Some(mp) = parse_multipart_body(trimmed)
    {
        return mp;
    }
    // `[form]` block → multipart/form-data shorthand
    if trimmed.starts_with("[form]") {
        return parse_form_block(trimmed);
    }
    // `[form-urlencoded]` block → application/x-www-form-urlencoded shorthand
    if trimmed.starts_with("[form-urlencoded]") {
        return parse_form_urlencoded_block(trimmed);
    }
    Body::Raw(raw)
}

/// Parse a multipart/form-data body (the `--boundary` block format).
///
/// Returns `None` if the text doesn't look like valid multipart, so the
/// caller can fall back to `Body::Raw`.
fn parse_multipart_body(raw: &str) -> Option<Body> {
    let lines: Vec<&str> = raw.lines().collect();

    // First line must be `--{boundary}`
    let boundary = lines.first()?.trim().strip_prefix("--")?.trim().to_string();
    if boundary.is_empty() || boundary.ends_with("--") {
        return None;
    }

    let part_marker = format!("--{}", boundary);
    let end_marker = format!("--{}--", boundary);

    let mut parts: Vec<MultipartPart> = Vec::new();
    let mut i = 1usize; // skip the first boundary line

    loop {
        if i >= lines.len() {
            break;
        }
        let l = lines[i].trim_end_matches('\r').trim();
        if l == end_marker {
            break;
        }

        // Parse this part's headers (up to the first blank line).
        let mut headers: Vec<(String, String)> = Vec::new();
        while i < lines.len() {
            let l = lines[i].trim_end_matches('\r');
            if l.trim().is_empty() {
                i += 1;
                break;
            }
            if let Some(colon) = l.find(": ") {
                headers.push((l[..colon].to_string(), l[colon + 2..].to_string()));
            }
            i += 1;
        }

        // Parse this part's content (until the next boundary or end marker).
        let mut content_lines: Vec<&str> = Vec::new();
        while i < lines.len() {
            let l = lines[i].trim_end_matches('\r');
            if l.trim() == part_marker || l.trim() == end_marker {
                break;
            }
            content_lines.push(l);
            i += 1;
        }

        let content_str = content_lines.join("\n").trim().to_string();
        let content = if let Some(path) = content_str.strip_prefix("< ") {
            PartContent::File(path.trim().to_string())
        } else {
            PartContent::Text(content_str)
        };

        parts.push(MultipartPart { headers, content });

        // Advance past the part separator (if present) before the next part.
        if i < lines.len() && lines[i].trim_end_matches('\r').trim() == part_marker {
            i += 1;
        }
    }

    if parts.is_empty() {
        None
    } else {
        Some(Body::Multipart { boundary, parts })
    }
}

/// Split `value[; attr1=v1[; attr2=v2]]` into `(value, attrs)`.
///
/// The first `; ` (semicolon-space) marks the boundary between the value and its
/// attributes. Attribute values may be quoted with `"`.
fn split_value_and_attrs(s: &str) -> (String, Vec<(String, String)>) {
    let Some(semi) = s.find("; ") else {
        return (s.to_string(), vec![]);
    };
    let value = s[..semi].to_string();
    let attrs = s[semi + 2..]
        .split("; ")
        .filter_map(|part| {
            let eq = part.find('=')?;
            let key = part[..eq].trim().to_string();
            let val = part[eq + 1..].trim().trim_matches('"').to_string();
            if key.is_empty() {
                None
            } else {
                Some((key, val))
            }
        })
        .collect();
    (value, attrs)
}

/// Parse `key = value[; attr=v]*` lines into [`FormField`] entries.
/// Blank lines and lines starting with `#` are skipped.
fn parse_form_field_lines(text: &str) -> Vec<FormField> {
    let mut fields: Vec<FormField> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(eq) = line.find(" = ") {
            let name = line[..eq].trim().to_string();
            let rest = line[eq + 3..].trim();
            let (val_str, attrs) = split_value_and_attrs(rest);
            let value = if let Some(path) = val_str.strip_prefix("< ") {
                FormFieldValue::File(path.trim().to_string())
            } else {
                FormFieldValue::Text(val_str)
            };
            if !name.is_empty() {
                fields.push(FormField { name, value, attrs });
            }
        }
    }
    fields
}

/// Parse `key = value` lines into `(name, value)` tuples for `FormUrlEncoded`.
fn parse_urlencoded_field_lines(text: &str) -> Vec<(String, String)> {
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(eq) = line.find(" = ") {
            let name = line[..eq].trim().to_string();
            let value = line[eq + 3..].trim().to_string();
            if !name.is_empty() {
                fields.push((name, value));
            }
        }
    }
    fields
}

/// Parse a `[form]` shorthand body into `Body::Form`.
fn parse_form_block(raw: &str) -> Body {
    let text = raw.lines().skip(1).collect::<Vec<_>>().join("\n");
    Body::Form {
        fields: parse_form_field_lines(&text),
    }
}

/// Parse a `[form-urlencoded]` shorthand body into `Body::FormUrlEncoded`.
fn parse_form_urlencoded_block(raw: &str) -> Body {
    let text = raw.lines().skip(1).collect::<Vec<_>>().join("\n");
    Body::FormUrlEncoded {
        fields: parse_urlencoded_field_lines(&text),
    }
}

/// Returns true when `text` contains at least one `key = value` form field line.
fn looks_like_form_fields(text: &str) -> bool {
    text.lines().any(|line| {
        let t = line.trim();
        !t.is_empty() && !t.starts_with('#') && t.contains(" = ")
    })
}

/// Returns true when `text` looks like YAML-style multipart fields using colon
/// separators (`key: value` or `key:` array headers).
///
/// Distinguished from JSON/XML bodies and from `key = value` form fields.
fn looks_like_yaml_multipart(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') || trimmed.starts_with('<') {
        return false;
    }
    trimmed.lines().any(|line| {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with('-') {
            return false;
        }
        if let Some(pos) = t.find(':') {
            let key = &t[..pos];
            !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '[' || c == ']')
        } else {
            false
        }
    })
}

/// Parse a YAML-style multipart body into [`FormField`] entries.
///
/// Two patterns are supported:
/// - `key: value` - simple text or `< file` field.
/// - `key:` followed by indented list items (`    - prop: val …`) - produces one
///   `FormField` per list item; the `file` sub-property (or first sub-property)
///   becomes the field value and remaining sub-properties become attrs.
fn parse_yaml_multipart_body(text: &str) -> Vec<FormField> {
    let mut fields: Vec<FormField> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        i += 1;

        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
            continue;
        }

        let indent = line.len() - line.trim_start().len();

        // Bare array-field header: `name:` with no value after the colon.
        if !trimmed.contains(": ") && trimmed.ends_with(':') {
            let name = trimmed[..trimmed.len() - 1].trim().to_string();
            if name.is_empty() {
                continue;
            }
            // Collect list items indented deeper than this header line.
            while i < lines.len() {
                let item_line = lines[i];
                let item_trimmed = item_line.trim();
                let item_indent = item_line.len() - item_line.trim_start().len();
                if item_indent <= indent || !item_trimmed.starts_with("- ") {
                    break;
                }
                i += 1;

                // Parse the first sub-property from the `- key: value` line.
                let first_str = item_trimmed.strip_prefix("- ").unwrap_or("").trim();
                let mut sub_props: Vec<(String, String)> = Vec::new();
                if let Some(c) = first_str.find(": ") {
                    sub_props.push((
                        first_str[..c].trim().to_string(),
                        first_str[c + 2..].trim().to_string(),
                    ));
                } else if !first_str.contains(": ") && first_str.ends_with(':') {
                    sub_props.push((
                        first_str[..first_str.len() - 1].trim().to_string(),
                        String::new(),
                    ));
                }

                // Parse continuation sub-properties aligned past the `- `.
                while i < lines.len() {
                    let sub_line = lines[i];
                    let sub_trimmed = sub_line.trim();
                    let sub_indent = sub_line.len() - sub_line.trim_start().len();
                    if sub_trimmed.is_empty()
                        || sub_trimmed.starts_with("- ")
                        || sub_indent <= item_indent
                    {
                        break;
                    }
                    i += 1;
                    if let Some(c) = sub_trimmed.find(": ") {
                        sub_props.push((
                            sub_trimmed[..c].trim().to_string(),
                            sub_trimmed[c + 2..].trim().to_string(),
                        ));
                    }
                }

                // The `file` sub-property (or the first sub-property) becomes the value;
                // all remaining sub-properties become attrs.
                let value_key = sub_props
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("file"))
                    .map(|(k, _)| k.clone())
                    .or_else(|| sub_props.first().map(|(k, _)| k.clone()));

                if let Some(ref vk) = value_key {
                    let val_str = sub_props
                        .iter()
                        .find(|(k, _)| k == vk)
                        .map(|(_, v)| v.clone())
                        .unwrap_or_default();
                    let form_value = if let Some(path) = val_str.strip_prefix("< ") {
                        FormFieldValue::File(path.trim().to_string())
                    } else {
                        FormFieldValue::Text(val_str)
                    };
                    let attrs: Vec<(String, String)> =
                        sub_props.into_iter().filter(|(k, _)| k != vk).collect();
                    fields.push(FormField {
                        name: name.clone(),
                        value: form_value,
                        attrs,
                    });
                }
            }
        } else if let Some(colon) = trimmed.find(": ") {
            // Simple `key: value` field.
            let name = trimmed[..colon].trim().to_string();
            let value_str = trimmed[colon + 2..].trim();
            let value = if let Some(path) = value_str.strip_prefix("< ") {
                FormFieldValue::File(path.trim().to_string())
            } else {
                FormFieldValue::Text(value_str.to_string())
            };
            fields.push(FormField {
                name,
                value,
                attrs: vec![],
            });
        }
    }

    fields
}

/// When `Content-Type: multipart/form-data` (no boundary) or
/// `Content-Type: application/x-www-form-urlencoded` (or the shorthand
/// `form-urlencoded`) is present and the body looks like field lines,
/// coerce `Body::Raw` to the appropriate shorthand variant.
fn coerce_body_by_content_type(headers: &Headers<'_>, body: Option<Body>) -> Option<Body> {
    let ct = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_ascii_lowercase());
    let Some(ct) = ct else {
        return body;
    };

    match body {
        Some(Body::Raw(raw)) => {
            let trimmed = raw.trim();
            if ct.starts_with("multipart/form-data") && !ct.contains("boundary=") {
                if looks_like_form_fields(trimmed) {
                    Some(Body::Form {
                        fields: parse_form_field_lines(trimmed),
                    })
                } else if looks_like_yaml_multipart(trimmed) {
                    Some(Body::Form {
                        fields: parse_yaml_multipart_body(trimmed),
                    })
                } else {
                    Some(Body::Raw(raw))
                }
            } else if ct.starts_with("application/x-www-form-urlencoded") || ct == "form-urlencoded"
            {
                if looks_like_form_fields(trimmed) {
                    Some(Body::FormUrlEncoded {
                        fields: parse_urlencoded_field_lines(trimmed),
                    })
                } else {
                    Some(Body::Raw(raw))
                }
            } else {
                Some(Body::Raw(raw))
            }
        }
        other => other,
    }
}

#[cfg(test)]
#[path = "client_parser_tests.rs"]
mod tests;
