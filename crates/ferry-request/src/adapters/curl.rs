//! Curl import/export adapter.
//!
//! [`CurlAdapter::import`] parses a `curl` command string into a [`TestCase`].
//! [`CurlAdapter::export`] serializes a [`TestCase`] back to a `curl` command.
//! [`CurlAdapter::to_http`] is a convenience wrapper that converts a `curl`
//! command directly to `.http` entry format (used by the `from-curl` CLI
//! subcommand).

use base64::Engine as _;

use crate::protocol::ProtocolRequest;
use crate::types::{HttpRequest, TestCase};

// --- Error -------------------------------------------------------------------

/// Errors returned by [`CurlAdapter`].
#[derive(Debug, thiserror::Error)]
pub enum CurlError {
    /// The input string had no tokens.
    #[error("empty curl command")]
    Empty,

    /// Parsing succeeded but no URL could be found.
    #[error("no URL found in curl command")]
    NoUrl,
}

// --- Shell tokenizer ---------------------------------------------------------

/// Tokenize a shell-like string respecting quoting and `\` line continuations.
///
/// Handles:
/// - Single-quoted strings: no escaping inside
/// - ANSI-C quoted strings `$'...'`: `\n \t \r \\ \' \" \a \b \e \f \v`,
///   `\xHH`, `\uHHHH` and octal escapes
/// - Double-quoted strings: only `\"`, `\\`, `\$`, `` \` `` and backslash-newline
///   (LF or CRLF) are escapes; any other backslash is kept literally
/// - Bare `\` followed by a newline (LF or CRLF): line continuation (removed)
/// - Bare `\` followed by any other char: that character, unescaped
pub(crate) fn tokenize_shell(input: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    // True once a token has started, even if empty (e.g. `''`).
    let mut in_token = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_token = true;
                for c2 in chars.by_ref() {
                    if c2 == '\'' {
                        break;
                    }
                    current.push(c2);
                }
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                in_token = true;
                while let Some(c2) = chars.next() {
                    match c2 {
                        '\'' => break,
                        '\\' => ansi_c_escape(&mut chars, &mut current),
                        _ => current.push(c2),
                    }
                }
            }
            '"' => {
                in_token = true;
                while let Some(c2) = chars.next() {
                    if c2 == '"' {
                        break;
                    }
                    if c2 == '\\' {
                        match chars.peek().copied() {
                            Some(e @ ('"' | '\\' | '$' | '`')) => {
                                chars.next();
                                current.push(e);
                            }
                            Some('\n') => {
                                chars.next();
                            }
                            Some('\r') => {
                                chars.next();
                                if chars.peek() == Some(&'\n') {
                                    chars.next();
                                } else {
                                    current.push_str("\\\r");
                                }
                            }
                            _ => current.push('\\'),
                        }
                    } else {
                        current.push(c2);
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') => {}
                Some('\r') if chars.peek() == Some(&'\n') => {
                    chars.next();
                }
                Some(c2) => {
                    in_token = true;
                    current.push(c2);
                }
                None => {}
            },
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            _ => {
                in_token = true;
                current.push(c);
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    tokens
}

/// Decode one backslash escape inside `$'...'` (the `\` is already consumed).
fn ansi_c_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, out: &mut String) {
    let Some(e) = chars.next() else {
        out.push('\\');
        return;
    };
    match e {
        'n' => out.push('\n'),
        't' => out.push('\t'),
        'r' => out.push('\r'),
        'a' => out.push('\u{7}'),
        'b' => out.push('\u{8}'),
        'e' | 'E' => out.push('\u{1b}'),
        'f' => out.push('\u{c}'),
        'v' => out.push('\u{b}'),
        '\\' | '\'' | '"' | '?' => out.push(e),
        'x' | 'u' | 'U' => {
            let max = match e {
                'x' => 2,
                'u' => 4,
                _ => 8,
            };
            let mut hex = String::new();
            while hex.len() < max && chars.peek().is_some_and(|h| h.is_ascii_hexdigit()) {
                hex.push(chars.next().unwrap());
            }
            match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                Some(ch) => out.push(ch),
                None => {
                    out.push('\\');
                    out.push(e);
                    out.push_str(&hex);
                }
            }
        }
        '0'..='7' => {
            let mut oct = String::from(e);
            while oct.len() < 3 && chars.peek().is_some_and(|d| ('0'..='7').contains(d)) {
                oct.push(chars.next().unwrap());
            }
            match u32::from_str_radix(&oct, 8).ok().and_then(char::from_u32) {
                Some(ch) => out.push(ch),
                None => {
                    out.push('\\');
                    out.push_str(&oct);
                }
            }
        }
        other => {
            out.push('\\');
            out.push(other);
        }
    }
}

// --- Command-line options ----------------------------------------------------

/// What a curl command's options say of its request. The options it's read from are named with
/// each field; curl's others say nothing of the request, and are passed over.
#[derive(Debug, Default)]
struct CurlArgs {
    // -- Request control ------------------------------------------------------
    /// HTTP method: `-X METHOD`, `--request METHOD`. Without it, POST when there is a body,
    /// else GET.
    method: Option<String>,
    /// Request headers, `Name: value` each: `-H HEADER`, `--header HEADER`, repeatable.
    header: Vec<String>,
    /// Request body: `-d DATA`, `--data DATA`, `--data-raw`, `--data-binary`, `--data-ascii`,
    /// repeatable (the parts are joined with `&`).
    data: Vec<String>,
    /// Body data to URL-encode, `name=value`: `--data-urlencode DATA`, repeatable.
    data_urlencode: Vec<String>,
    /// JSON body: `--json DATA` (curl 7.82 and later). Implies POST, `Content-Type:
    /// application/json` and `Accept: application/json`.
    json_body: Option<String>,
    /// Multipart form fields, `name=value` or `name=@file`: `-F FIELD`, `--form FIELD`,
    /// repeatable.
    form: Vec<String>,

    // -- Auth and headers with an option of their own -------------------------
    /// Basic auth's `user:password`: `-u USER:PASS`, `--user USER:PASS`.
    user: Option<String>,
    /// `User-Agent` header: `-A AGENT`, `--user-agent AGENT`.
    user_agent: Option<String>,
    /// `Referer` header: `-e URL`, `--referer URL`.
    referer: Option<String>,
    /// `Cookie` header: `-b COOKIE`, `--cookie COOKIE`.
    cookie: Option<String>,

    // -- URL ------------------------------------------------------------------
    /// The URL given by name: `--url URL`.
    url_flag: Option<String>,
    /// What isn't an option or an option's value; the first is the URL.
    url_positional: Vec<String>,
}

/// Letters of curl's options that take a value and say nothing of the request: `-C` continue-at,
/// `-D` dump-header, `-E` cert, `-K` config, `-P` ftp-port, `-Q` quote, `-T` upload-file,
/// `-U` proxy-user, `-Y` speed-limit, `-c` cookie-jar, `-h` help, `-m` max-time, `-o` output,
/// `-r` range, `-t` telnet-option, `-w` write-out, `-x` proxy, `-y` speed-time, `-z` time-cond.
const SHORT_WITH_VALUE: &str = "CDEKPQTUYchmortwxyz";

/// curl's long options that take a value and say nothing of the request (`curl --help all`, 8.7.1).
/// Their value isn't the URL. An option not listed here or in [`CurlArgs::long`] takes none.
#[rustfmt::skip]
const LONG_WITH_VALUE: &[&str] = &[
    "abstract-unix-socket", "alt-svc", "aws-sigv4", "cacert", "capath", "cert", "cert-type",
    "ciphers", "config", "connect-timeout", "connect-to", "continue-at", "cookie-jar",
    "create-file-mode", "crlfile", "curves", "delegation", "dns-interface", "dns-ipv4-addr",
    "dns-ipv6-addr", "dns-servers", "doh-url", "dump-header", "egd-file", "engine",
    "etag-compare", "etag-save", "expect100-timeout", "form-string", "ftp-account",
    "ftp-alternative-to-user", "ftp-method", "ftp-port", "ftp-ssl-ccc-mode",
    "happy-eyeballs-timeout-ms", "haproxy-clientip", "hostpubmd5", "hostpubsha256", "hsts",
    "interface", "ipfs-gateway", "keepalive-time", "key", "key-type", "krb", "libcurl",
    "limit-rate", "local-port", "login-options", "mail-auth", "mail-from", "mail-rcpt",
    "max-filesize", "max-redirs", "max-time", "netrc-file", "noproxy", "oauth2-bearer", "output",
    "output-dir", "parallel-max", "pass", "pinnedpubkey", "preproxy", "proto", "proto-default",
    "proto-redir", "proxy", "proxy-cacert", "proxy-capath", "proxy-cert", "proxy-cert-type",
    "proxy-ciphers", "proxy-crlfile", "proxy-header", "proxy-key", "proxy-key-type", "proxy-pass",
    "proxy-pinnedpubkey", "proxy-service-name", "proxy-tls13-ciphers", "proxy-tlsauthtype",
    "proxy-tlspassword", "proxy-tlsuser", "proxy-user", "proxy1.0", "pubkey", "quote",
    "random-file", "range", "rate", "request-target", "resolve", "retry", "retry-delay",
    "retry-max-time", "sasl-authzid", "service-name", "socks4", "socks4a", "socks5",
    "socks5-gssapi-service", "socks5-hostname", "speed-limit", "speed-time", "stderr",
    "telnet-option", "tftp-blksize", "time-cond", "tls-max", "tls13-ciphers", "tlsauthtype",
    "tlspassword", "tlsuser", "trace", "trace-ascii", "trace-config", "unix-socket",
    "upload-file", "url-query", "variable", "write-out",
];

impl CurlArgs {
    /// Reads a command's arguments, those after `curl`, as curl does: an option's value is the
    /// next argument, whatever it looks like, or follows a short option's letter (`-XPOST`), and
    /// letters may share a dash (`-sSL`). `--name=value` is read too, which curl refuses.
    /// Options it doesn't know are passed over, and the last of one given twice counts.
    fn parse(args: &[String]) -> Self {
        let mut out = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                out.url_positional.extend(args.by_ref().cloned());
            } else if arg == "--next" {
                // Another request, with options of its own.
                break;
            } else if let Some(long) = arg.strip_prefix("--") {
                let (name, given) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value.to_string())),
                    None => (long, None),
                };
                if let Some(slot) = out.long(name) {
                    if let Some(value) = given.or_else(|| args.next().cloned()) {
                        slot.put(value);
                    }
                } else if given.is_none() && LONG_WITH_VALUE.contains(&name) {
                    args.next();
                }
            } else if let Some(letters) = arg.strip_prefix('-').filter(|l| !l.is_empty()) {
                for (at, letter) in letters.char_indices() {
                    let rest = &letters[at + letter.len_utf8()..];
                    let slot = out.short(letter);
                    if slot.is_none() && !SHORT_WITH_VALUE.contains(letter) {
                        continue;
                    }
                    let value = if rest.is_empty() {
                        args.next().cloned()
                    } else {
                        Some(rest.to_string())
                    };
                    if let (Some(slot), Some(value)) = (slot, value) {
                        slot.put(value);
                    }
                    break;
                }
            } else {
                out.url_positional.push(arg.clone());
            }
        }
        out
    }

    /// Where the value of the option `--name` goes, if it says something of the request.
    fn long(&mut self, name: &str) -> Option<Slot<'_>> {
        Some(match name {
            "request" => Slot::Last(&mut self.method),
            "header" => Slot::Each(&mut self.header),
            "data" | "data-raw" | "data-binary" | "data-ascii" => Slot::Each(&mut self.data),
            "data-urlencode" => Slot::Each(&mut self.data_urlencode),
            "json" => Slot::Last(&mut self.json_body),
            "form" => Slot::Each(&mut self.form),
            "user" => Slot::Last(&mut self.user),
            "user-agent" => Slot::Last(&mut self.user_agent),
            "referer" => Slot::Last(&mut self.referer),
            "cookie" => Slot::Last(&mut self.cookie),
            "url" => Slot::Last(&mut self.url_flag),
            _ => return None,
        })
    }

    /// The same for the option `-letter`.
    fn short(&mut self, letter: char) -> Option<Slot<'_>> {
        self.long(match letter {
            'X' => "request",
            'H' => "header",
            'd' => "data",
            'F' => "form",
            'u' => "user",
            'A' => "user-agent",
            'e' => "referer",
            'b' => "cookie",
            _ => return None,
        })
    }
}

/// Whether curl's option `--name` is followed by a value, for what colours or completes a command.
pub fn long_takes_value(name: &str) -> bool {
    CurlArgs::default().long(name).is_some() || LONG_WITH_VALUE.contains(&name)
}

/// The same for the option `-letter`.
pub fn short_takes_value(letter: char) -> bool {
    CurlArgs::default().short(letter).is_some() || SHORT_WITH_VALUE.contains(letter)
}

/// Where an option's value goes.
enum Slot<'a> {
    Last(&'a mut Option<String>),
    Each(&'a mut Vec<String>),
}

impl Slot<'_> {
    fn put(self, value: String) {
        match self {
            Slot::Last(slot) => *slot = Some(value),
            Slot::Each(list) => list.push(value),
        }
    }
}

// --- Internals ---------------------------------------------------------------

/// Shell-quote `s` with single quotes, escaping embedded `'` as `'\''`.
fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    // Fast path: no single-quotes → wrap directly.
    if !s.contains('\'') {
        return format!("'{s}'");
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Build the resolved headers list from parsed [`CurlArgs`].
fn build_headers(args: &CurlArgs) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = Vec::new();

    for raw in &args.header {
        if let Some((k, v)) = raw.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    if let Some(creds) = &args.user {
        let encoded = base64::engine::general_purpose::STANDARD.encode(creds.as_bytes());
        headers.push(("Authorization".to_string(), format!("Basic {encoded}")));
    }

    if let Some(agent) = &args.user_agent {
        headers.push(("User-Agent".to_string(), agent.clone()));
    }
    if let Some(ref_url) = &args.referer {
        headers.push(("Referer".to_string(), ref_url.clone()));
    }
    if let Some(cookie) = &args.cookie {
        headers.push(("Cookie".to_string(), cookie.clone()));
    }

    headers
}

/// Resolve body from args. Priority: `--data` > `--json` > `--data-urlencode` > `--form`.
///
/// `--data @file` and `--json @file` (curl `@filename` convention) are converted to
/// the `.http` `< path` file-reference syntax so the runner can load them at run time.
/// `--form name=@file` is stored as `name=<file:path>` as a placeholder.
fn build_body(args: &CurlArgs) -> (Option<String>, bool) {
    if !args.data.is_empty() {
        // Multiple -d flags are joined with `&` (curl semantics).
        let body = match args.data.as_slice() {
            [d] => {
                if let Some(path) = d.strip_prefix('@') {
                    format!("< {}", path.trim())
                } else {
                    d.clone()
                }
            }
            many => many.join("&"),
        };
        return (Some(body), false);
    }

    if let Some(j) = &args.json_body {
        let body = if let Some(path) = j.strip_prefix('@') {
            format!("< {}", path.trim())
        } else {
            j.clone()
        };
        return (Some(body), true); // `true` = came from --json
    }

    if !args.data_urlencode.is_empty() {
        return (Some(args.data_urlencode.join("&")), false);
    }

    if !args.form.is_empty() {
        let parts: Vec<String> = args
            .form
            .iter()
            .map(|entry| {
                if let Some((k, v)) = entry.split_once('=') {
                    if let Some(path) = v.strip_prefix('@') {
                        format!("{}=<file:{}>", k, path)
                    } else {
                        entry.clone()
                    }
                } else {
                    entry.clone()
                }
            })
            .collect();
        return (Some(parts.join("&")), false);
    }

    (None, false)
}

/// Auto-inject `Content-Type: application/json` when body looks like JSON and no CT header is set.
fn maybe_inject_content_type(headers: &mut Vec<(String, String)>, body: &Option<String>) {
    if let Some(b) = body {
        let has_ct = headers
            .iter()
            .any(|(k, _)| k.to_lowercase() == "content-type");
        if !has_ct {
            let trimmed = b.trim_start();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                headers.push(("Content-Type".to_string(), "application/json".to_string()));
            }
        }
    }
}

/// (method, url, headers, body) returned by [`parse_tokens`].
type ParsedCurl = (String, String, Vec<(String, String)>, Option<String>);

/// Parse a tokenised curl command into its components.
fn parse_tokens(tokens: &[String]) -> Result<ParsedCurl, CurlError> {
    let args = match tokens {
        [first, rest @ ..] if first == "curl" => rest,
        _ => tokens,
    };
    let args = CurlArgs::parse(args);

    let url = args
        .url_flag
        .clone()
        .or_else(|| args.url_positional.first().cloned())
        .ok_or(CurlError::NoUrl)?;

    let mut headers = build_headers(&args);
    let (body, from_json) = build_body(&args);

    if from_json {
        // --json implies Content-Type and Accept: application/json
        if !headers
            .iter()
            .any(|(k, _)| k.to_lowercase() == "content-type")
        {
            headers.push(("Content-Type".to_string(), "application/json".to_string()));
        }
        if !headers.iter().any(|(k, _)| k.to_lowercase() == "accept") {
            headers.push(("Accept".to_string(), "application/json".to_string()));
        }
    } else if !args.form.is_empty() {
        if !headers
            .iter()
            .any(|(k, _)| k.to_lowercase() == "content-type")
        {
            headers.push((
                "Content-Type".to_string(),
                "multipart/form-data".to_string(),
            ));
        }
    } else {
        maybe_inject_content_type(&mut headers, &body);
    }

    let method = args.method.clone().unwrap_or_else(|| {
        if body.is_some() || from_json {
            "POST".to_string()
        } else {
            "GET".to_string()
        }
    });

    Ok((url, method, headers, body))
}

// --- Adapter -----------------------------------------------------------------

/// Curl import/export adapter.
///
/// ```
/// use ferry_request::adapters::CurlAdapter;
///
/// let test = CurlAdapter::import(
///     r#"curl -X POST https://api.example.com/users -H 'Content-Type: application/json' -d '{"name":"alice"}'"#,
///     Some("Create User"),
/// ).unwrap();
/// assert_eq!(test.request.as_http().unwrap().method, "POST");
///
/// let cmd = CurlAdapter::export(&test);
/// assert!(cmd.contains("POST"));
/// ```
pub struct CurlAdapter;

impl CurlAdapter {
    /// Parse a `curl` command string into a [`TestCase`].
    ///
    /// `name` overrides the entry name; when `None` the URL path is used.
    pub fn import(curl_str: &str, name: Option<&str>) -> Result<TestCase, CurlError> {
        let tokens = tokenize_shell(curl_str.trim());
        if tokens.is_empty() {
            return Err(CurlError::Empty);
        }
        let (url, method, headers, body) = parse_tokens(&tokens)?;
        let entry_name = name
            .map(|s| s.to_string())
            .unwrap_or_else(|| name_from_url(&url));
        Ok(TestCase {
            name: entry_name,
            request: ProtocolRequest::Http(HttpRequest {
                url,
                method,
                headers,
                body,
            }),
            ..Default::default()
        })
    }

    /// Serialize a [`TestCase`] to a `curl` command string.
    ///
    /// Multi-header / body requests are formatted with ` \\\n  ` line
    /// continuations for readability.
    pub fn export(test: &TestCase) -> String {
        let Some(req) = test.request.as_http() else {
            return "curl".to_string();
        };
        let mut parts: Vec<String> = Vec::new();

        // GET with a body needs an explicit `-X GET` (curl would default to POST).
        if req.method != "GET" || req.body.is_some() {
            parts.push(format!("-X {}", shell_quote(&req.method)));
        }

        for (k, v) in &req.headers {
            // C4: reconstruct --user from Authorization: Basic <base64>
            if k.eq_ignore_ascii_case("authorization")
                && let Some(b64) = v.strip_prefix("Basic ")
                && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim())
                && let Ok(creds) = std::str::from_utf8(&bytes)
            {
                parts.push(format!("-u {}", shell_quote(creds)));
                continue;
            }
            parts.push(format!("-H {}", shell_quote(&format!("{k}: {v}"))));
        }

        if let Some(body) = &req.body {
            parts.push(format!("-d {}", shell_quote(body)));
        }

        parts.push(shell_quote(&req.url));

        if parts.len() <= 1 {
            format!("curl {}", parts.join(" "))
        } else {
            let joined = parts.join(" \\\n  ");
            format!("curl \\\n  {joined}")
        }
    }

    /// Convert a `curl` command string to `.http` entry format.
    ///
    /// This is what the `from-curl` CLI subcommand uses to write output files.
    pub fn to_http(curl_str: &str, name: Option<&str>) -> Result<String, CurlError> {
        let test = Self::import(curl_str, name)?;
        let Some(req) = test.request.as_http() else {
            return Ok(format!("### {}\n\n", test.name));
        };

        let mut out = String::new();
        out.push_str(&format!("### {}\n\n", test.name));
        out.push_str(&format!("{} {}\n", req.method, req.url));
        for (k, v) in &req.headers {
            out.push_str(&format!("{k}: {v}\n"));
        }
        if let Some(body) = &req.body {
            out.push('\n');
            out.push_str(body);
            out.push('\n');
        }
        Ok(out)
    }
}

/// Derive a human-readable name from a URL path (e.g. `GET /users/profile`).
fn name_from_url(url: &str) -> String {
    // Strip scheme + host, keep path. No '/' after host → empty path.
    let path = if let Some(after) = url.find("://").map(|i| &url[i + 3..]) {
        after.find('/').map(|j| &after[j..]).unwrap_or("")
    } else {
        url
    };
    // Drop query string.
    let path = path.split('?').next().unwrap_or(path);
    if path.is_empty() || path == "/" {
        "Curl Request".to_string()
    } else {
        path.trim_start_matches('/').to_string()
    }
}

// --- Tests -------------------------------------------------------------------
#[cfg(test)]
#[path = "curl_tests.rs"]
mod tests;
