//! Path shorthand in a search, filled in by the client before the query goes to fsd.
//!
//! fsd may run as a service under another account, whose home folder and environment aren't
//! the user's, so `~` and environment variables are the client's to expand. Only paths are
//! touched: the value of `parent:` (`dir:`), `under:` (`ancestor:`) and `archiveof:`, and
//! a term with `/` or `\` in it, which fsd matches against full paths. A name that really holds
//! `~` or `$` is left alone, and so are `regex:`, `content:` and the other functions' values.

/// The query with `~` (at the start of a path) and environment variables (`%NAME%` on
/// Windows, `$NAME` or `${NAME}` elsewhere) filled in from this process's environment.
/// Variables that aren't set stay as typed.
pub fn expand(query: &str) -> String {
    let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = std::env::var(home_var).ok().filter(|h| !h.is_empty());
    expand_with(query, cfg!(windows), home.as_deref(), |name| {
        std::env::var(name).ok()
    })
}

/// `expand` with the system, home folder and variables given.
pub fn expand_with(
    query: &str,
    windows: bool,
    home: Option<&str>,
    var: impl Fn(&str) -> Option<String>,
) -> String {
    let sh = Shorthand {
        windows,
        home,
        var: &var,
    };
    let mut out = String::with_capacity(query.len());
    // A `regex:` standing alone applies to the next term, whose text is a pattern.
    let mut pattern_next = false;
    let mut rest = query;
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() || matches!(c, '|' | '<' | '>' | '!') {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        if c == '"' {
            // A quoted phrase, as fsd's lexer reads one: up to the next quote.
            let body_end = rest[1..].find('"').map_or(rest.len(), |i| i + 1);
            let body = &rest[1..body_end];
            out.push('"');
            if pattern_next || !is_path_term(body) {
                out.push_str(body);
            } else {
                out.push_str(&sh.expand(body, true));
            }
            pattern_next = false;
            rest = &rest[body_end..];
            if let Some(r) = rest.strip_prefix('"') {
                out.push('"');
                rest = r;
            }
            continue;
        }
        let end = word_end(rest);
        let (word, after) = rest.split_at(end);
        let (new, bare_regex) = sh.word(word, pattern_next);
        out.push_str(&new);
        pattern_next = bare_regex;
        rest = after;
    }
    out
}

/// Where a word ends, as fsd's lexer splits them: at whitespace or `| < >` outside quotes.
fn word_end(s: &str) -> usize {
    let mut quoted = false;
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted && (c.is_whitespace() || matches!(c, '|' | '<' | '>')) {
            return i;
        }
    }
    s.len()
}

/// The functions whose value is a path.
const PATH_FUNCTIONS: &[&str] = &["parent", "dir", "under", "ancestor", "archiveof"];

/// fsd's modifiers, which may sit before a term or have it attached (`path:~/src`).
const MODIFIERS: &[&str] = &[
    "cs",
    "case",
    "nocase",
    "path",
    "nopath",
    "wfn",
    "wholefilename",
    "nowfn",
    "nowholefilename",
    "wholeword",
    "wholewords",
    "ww",
    "nowholeword",
    "nowholewords",
    "noww",
    "file",
    "files",
    "folder",
    "folders",
    "archive",
    "noarchive",
    "noregex",
    "wildcards",
    "nowildcards",
    "ascii",
    "utf8",
    "noascii",
    "diacritics",
    "nodiacritics",
];

fn is_path_term(s: &str) -> bool {
    s.contains(['/', '\\'])
}

struct Shorthand<'a> {
    windows: bool,
    home: Option<&'a str>,
    var: &'a dyn Fn(&str) -> Option<String>,
}

impl Shorthand<'_> {
    /// One word with any path in it filled in, and whether it was a `regex:` standing alone.
    fn word(&self, word: &str, pattern: bool) -> (String, bool) {
        let mut at = 0;
        let regex = pattern;
        loop {
            let rest = &word[at..];
            let Some(colon) = rest.find(':') else { break };
            // fsd reads a keyword without its hyphens (`no-path:`).
            let kw = rest[..colon].to_ascii_lowercase().replace('-', "");
            let value = &rest[colon + 1..];
            if kw.is_empty() || !kw.bytes().all(|b| b.is_ascii_alphabetic()) {
                break;
            }
            if PATH_FUNCTIONS.contains(&kw.as_str()) && !value.is_empty() {
                // `dir:` alone is the folders-only modifier, so only a value makes it a path.
                let quoted = value.contains('"');
                let new = self.expand(value, quoted);
                return (format!("{}{new}", &word[..at + colon + 1]), false);
            }
            if kw == "regex" {
                if value.is_empty() {
                    return (word.to_string(), true);
                }
                return (word.to_string(), false);
            }
            if !MODIFIERS.contains(&kw.as_str()) {
                // Another function (`content:`, `ext:`, a macro) or a drive (`c:\…`).
                if kw.len() == 1 && is_path_term(value) && !regex {
                    return (self.expand_term(word), false);
                }
                return (word.to_string(), false);
            }
            at += colon + 1;
        }
        let term = &word[at..];
        if regex || !is_path_term(term) {
            return (word.to_string(), false);
        }
        (format!("{}{}", &word[..at], self.expand_term(term)), false)
    }

    fn expand_term(&self, term: &str) -> String {
        self.expand(term, term.contains('"'))
    }

    /// `text` with its shorthand filled in. Unless the user quoted it themselves, spaces and
    /// operators the expansion brought in are quoted, so the path stays one word.
    fn expand(&self, text: &str, quoted: bool) -> String {
        let (lead, body) = match text.strip_prefix('"') {
            Some(b) => ("\"", b),
            None => ("", text),
        };
        let mut out = match (body.strip_prefix('~'), self.home) {
            (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                format!("{home}{rest}")
            }
            _ => body.to_string(),
        };
        out = if self.windows {
            windows_vars(&out, self.var)
        } else {
            unix_vars(&out, self.var)
        };
        if out == body {
            return text.to_string();
        }
        // A Windows path written with the home folder's `\` and the user's `/` alike.
        let b = out.as_bytes();
        if self.windows
            && ((b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
                || out.starts_with(r"\\"))
        {
            out = out.replace('/', "\\");
        }
        if quoted || !lead.is_empty() {
            return format!("{lead}{out}");
        }
        protect(&out)
    }
}

/// Spaces and operators in quotes, which fsd keeps in the word and drops.
fn protect(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let mut open = false;
    for c in s.chars() {
        let special = c.is_whitespace() || matches!(c, '|' | '<' | '>');
        if special != open {
            out.push('"');
            open = special;
        }
        out.push(c);
    }
    if open {
        out.push('"');
    }
    out
}

fn windows_vars(s: &str, var: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('%') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('%') {
            Some(close) if close > 0 && !after[..close].contains(['\\', '/', ' ']) => {
                let name = &after[..close];
                match var(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn unix_vars(s: &str, var: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(dollar) = rest.find('$') {
        out.push_str(&rest[..dollar]);
        let after = &rest[dollar + 1..];
        let (name, used) = if let Some(braced) = after.strip_prefix('{') {
            match braced.find('}') {
                Some(close) => (&braced[..close], close + 2),
                None => ("", 0),
            }
        } else {
            let n = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            (&after[..n], n)
        };
        let valid = !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        match valid.then(|| var(name)).flatten() {
            Some(v) => out.push_str(&v),
            None => {
                out.push('$');
                out.push_str(&after[..used]);
            }
        }
        rest = &after[used..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(q: &str) -> String {
        expand_with(q, false, Some("/Users/me"), |n| match n {
            "HOME" => Some("/Users/me".into()),
            "WORK" => Some("/srv/work dir".into()),
            _ => None,
        })
    }

    fn win(q: &str) -> String {
        expand_with(q, true, Some(r"C:\Users\me"), |n| match n {
            "USERPROFILE" => Some(r"C:\Users\me".into()),
            "APPDATA" => Some(r"C:\Users\me\AppData\Roaming".into()),
            _ => None,
        })
    }

    #[test]
    fn paths_are_filled_in() {
        assert_eq!(unix("parent:~/Documents"), "parent:/Users/me/Documents");
        assert_eq!(unix("parent:~"), "parent:/Users/me");
        assert_eq!(unix("~/src/*.rs report"), "/Users/me/src/*.rs report");
        assert_eq!(unix("path:$HOME/notes"), "path:/Users/me/notes");
        assert_eq!(unix("case:path:${HOME}/x"), "case:path:/Users/me/x");
        assert_eq!(unix("archiveof:~/a.zip"), "archiveof:/Users/me/a.zip");
        assert_eq!(unix("ancestor:~/src"), "ancestor:/Users/me/src");
        assert_eq!(unix("no-path:~/src"), "no-path:/Users/me/src");
        assert_eq!(unix("infolder:~/src"), "infolder:~/src", "not fsd's");
        assert_eq!(
            unix("<~/a|~/b> !~/c/"),
            "</Users/me/a|/Users/me/b> !/Users/me/c/"
        );
        assert_eq!(win(r"parent:~\Documents"), r"parent:C:\Users\me\Documents");
        assert_eq!(win("parent:~/Documents"), r"parent:C:\Users\me\Documents");
        assert_eq!(
            win(r"%APPDATA%\Code *.json"),
            r"C:\Users\me\AppData\Roaming\Code *.json"
        );
        assert_eq!(win(r"c:\Users\%USERNAME%\x"), r"c:\Users\%USERNAME%\x");
    }

    #[test]
    fn what_isnt_a_path_is_left_alone() {
        for q in [
            "~",
            "~notes",
            "$HOME",
            "price$HOME",
            "content:~/x",
            "regex:^~/x",
            "regex: ~/x",
            "ext:rs",
            "dir:",
            "fuzzy:$HOME/x",
            "parent:~other/x",
            "parent:$NOPE/x",
        ] {
            assert_eq!(unix(q), q, "{q}");
        }
    }

    #[test]
    fn spaces_brought_in_stay_one_word() {
        assert_eq!(unix("parent:$WORK/a"), r#"parent:/srv/work" "dir/a"#);
        assert_eq!(
            unix(r#"parent:"$WORK/my notes""#),
            r#"parent:"/srv/work dir/my notes""#
        );
        assert_eq!(unix(r#""~/my notes""#), r#""/Users/me/my notes""#);
        assert_eq!(
            expand_with("~/a", true, Some(r"C:\Users\John Smith"), |_| None),
            r#"C:\Users\John" "Smith\a"#
        );
    }
}
