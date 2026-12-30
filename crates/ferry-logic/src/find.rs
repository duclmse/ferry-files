//! Finding in a text, and what Replace puts in place of a match: plain text or a regular expression
//! (the `regex` crate's), any case or not, whole words or not.

use crate::rename::{keep_case, whole_word};
use regex::{Regex, RegexBuilder};
use regex_syntax::hir::{
    Class, ClassBytes, ClassBytesRange, ClassUnicode, ClassUnicodeRange, Hir, HirKind, Look,
};
use std::cell::OnceCell;

/// How the find box's text is matched.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct FindOpts {
    /// Upper and lower case are different.
    pub case: bool,
    /// Only where it's a whole word: no letter, digit or _ just before or after.
    pub word: bool,
    /// The text is a regular expression.
    pub regex: bool,
}

/// A group of a match, by number ("0" is the whole match) or name: None when there's no such
/// group, Some(None) when it didn't match anything.
type Group<'a> = &'a dyn Fn(&str) -> Option<Option<String>>;

/// The regex for `q`, or what's wrong with it.
fn compiled(q: &str, o: FindOpts) -> Result<Regex, String> {
    let src = if o.regex {
        q.to_string()
    } else {
        regex::escape(q)
    };
    // ^ and $ are at each line's start and end, as in other editors.
    RegexBuilder::new(&src)
        .case_insensitive(!o.case)
        .multi_line(true)
        .build()
        .map_err(|e| {
            let m = e.to_string();
            m.lines()
                .find_map(|l| l.strip_prefix("error: "))
                .map_or(m.clone(), str::to_string)
        })
}

/// `hir` matching in a whole text what it would in each of its lines alone: no line break is in
/// a match, and the text's start and end are its line's. ripgrep takes line breaks out the same
/// way, to search a file at once rather than line by line.
fn within_lines(hir: Hir) -> Hir {
    match hir.into_kind() {
        HirKind::Empty => Hir::empty(),
        HirKind::Literal(l) if l.0.iter().any(|b| matches!(b, b'\n' | b'\r')) => Hir::fail(),
        HirKind::Literal(l) => Hir::literal(l.0),
        HirKind::Class(Class::Unicode(mut c)) => {
            let ends = ['\n', '\r'].map(|e| ClassUnicodeRange::new(e, e));
            c.difference(&ClassUnicode::new(ends));
            Hir::class(Class::Unicode(c))
        }
        HirKind::Class(Class::Bytes(mut c)) => {
            let ends = b"\n\r".map(|e| ClassBytesRange::new(e, e));
            c.difference(&ClassBytes::new(ends));
            Hir::class(Class::Bytes(c))
        }
        HirKind::Look(l) => Hir::look(match l {
            Look::Start | Look::StartLF => Look::StartCRLF,
            Look::End | Look::EndLF => Look::EndCRLF,
            l => l,
        }),
        HirKind::Repetition(mut r) => {
            r.sub = Box::new(within_lines(*r.sub));
            Hir::repetition(r)
        }
        HirKind::Capture(mut c) => {
            c.sub = Box::new(within_lines(*c.sub));
            Hir::capture(c)
        }
        HirKind::Concat(v) => Hir::concat(v.into_iter().map(within_lines).collect()),
        HirKind::Alternation(v) => Hir::alternation(v.into_iter().map(within_lines).collect()),
    }
}

/// What to find, made once to look in many texts (Find in folder's).
#[derive(Clone, Debug)]
pub struct Finder {
    re: Regex,
    word: bool,
}

impl Finder {
    /// Err is what's wrong with a regular expression.
    pub fn new(q: &str, o: FindOpts) -> Result<Finder, String> {
        Ok(Finder {
            re: compiled(q, o)?,
            word: o.word,
        })
    }

    /// A finder whose `next` in a whole text gives the matches that `new`'s gives in each of its
    /// lines alone, much faster than going through them. Lines end at `\n`, `\r\n` and `\r`.
    /// Its groups may not be `new`'s: it's for finding, not for `replacements`.
    pub fn by_lines(q: &str, o: FindOpts) -> Result<Finder, String> {
        let hir = regex_syntax::ParserBuilder::new()
            .case_insensitive(!o.case)
            .multi_line(true)
            .build()
            .parse(&if o.regex {
                q.to_string()
            } else {
                regex::escape(q)
            });
        let Ok(hir) = hir else {
            // It says what's wrong as `new` does.
            return Finder::new(q, o);
        };
        // Written out again, it says of each part what it means, so it takes no options.
        let re =
            Regex::new(&within_lines(hir).to_string()).map_err(|_| "it's too big".to_string())?;
        Ok(Finder { re, word: o.word })
    }

    /// The first match in `t` from byte `at` on, never an empty one.
    pub fn next(&self, t: &str, mut at: usize) -> Option<(usize, usize)> {
        while at <= t.len() {
            let m = self.re.find_at(t, at)?;
            let (a, b) = (m.start(), m.end());
            if a != b && (!self.word || whole_word(t, a, b)) {
                return Some((a, b));
            }
            // Not one: looked for again from the next character.
            at = a + t[a..].chars().next().map_or(1, char::len_utf8);
        }
        None
    }

    /// Each match in `t`, as `next` gives them one after the other, with what Replace puts in
    /// its place: `with`, its $1 and the rest filled in for a regular expression (`regex`), in
    /// the case of the match with `keep`.
    pub fn replacements<'a>(
        &'a self,
        t: &'a str,
        with: &'a str,
        regex: bool,
        keep: bool,
    ) -> impl Iterator<Item = (usize, usize, String)> + 'a {
        let o = FindOpts {
            regex,
            ..FindOpts::default()
        };
        let mut at = 0;
        std::iter::from_fn(move || {
            let (a, b) = self.next(t, at)?;
            at = b;
            let caps = OnceCell::new();
            let group = |n: &str| self.group(t, a, b, &caps, n);
            Some((a, b, replacement(with, o, keep, &group)))
        })
    }

    /// Group `n` (a number or a name) of the match from `a` to `b`: None when the expression has
    /// no such group, Some(None) when it took no part. `caps` keeps them, worked out when asked.
    fn group<'t>(
        &self,
        t: &'t str,
        a: usize,
        b: usize,
        caps: &OnceCell<Option<regex::Captures<'t>>>,
        n: &str,
    ) -> Option<Option<String>> {
        if n == "0" {
            return Some(Some(t[a..b].to_string()));
        }
        let c = caps.get_or_init(|| self.re.captures_at(t, a));
        let c = c.as_ref()?;
        match n.parse::<usize>() {
            Ok(k) => (k < self.re.captures_len()).then(|| c.get(k).map(|g| g.as_str().to_string())),
            Err(_) => self
                .re
                .capture_names()
                .flatten()
                .any(|x| x == n)
                .then(|| c.name(n).map(|g| g.as_str().to_string())),
        }
    }
}

/// Calls `f` with each match of `q` in `t` (byte ranges, in order, none empty) and its groups,
/// until `f` returns false. Err is what's wrong with a regular expression.
fn each(
    t: &str,
    q: &str,
    o: FindOpts,
    f: &mut dyn FnMut(usize, usize, Group) -> bool,
) -> Result<(), String> {
    if q.is_empty() {
        return Ok(());
    }
    let finder = Finder::new(q, o)?;
    let mut at = 0;
    while let Some((a, b)) = finder.next(t, at) {
        // The groups are only worked out when Replace asks for one.
        let caps = OnceCell::new();
        let group = |n: &str| finder.group(t, a, b, &caps, n);
        if !f(a, b, &group) {
            break;
        }
        at = b;
    }
    Ok(())
}

/// Where `q` is in `t`, as byte ranges, at most `max` of them.
pub fn find(t: &str, q: &str, o: FindOpts, max: usize) -> Result<Vec<(usize, usize)>, String> {
    let mut out = vec![];
    each(t, q, o, &mut |a, b, _| {
        out.push((a, b));
        out.len() < max
    })?;
    Ok(out)
}

/// What Replace with puts in place of a match: with a regular expression, $1, $<name>, $& and $$
/// are what they are in JavaScript; with Preserve case, it's in the match's case.
fn replacement(with: &str, o: FindOpts, keep: bool, group: Group) -> String {
    let w = if o.regex {
        expand(with, group)
    } else {
        with.to_string()
    };
    match (keep, group("0").flatten()) {
        (true, Some(m)) => keep_case(&m, &w),
        _ => w,
    }
}

/// What Replace puts in place of the match that starts at byte `a`.
pub fn replacement_at(
    t: &str,
    q: &str,
    o: FindOpts,
    with: &str,
    keep: bool,
    a: usize,
) -> Option<String> {
    let mut out = None;
    let _ = each(t, q, o, &mut |s, _, g| {
        if s == a {
            out = Some(replacement(with, o, keep, g));
        }
        s < a
    });
    out
}

/// `t` with every match of `q` replaced, and how many there were.
pub fn replace_all(
    t: &str,
    q: &str,
    o: FindOpts,
    with: &str,
    keep: bool,
) -> Result<(String, usize), String> {
    let mut out = String::with_capacity(t.len());
    let (mut at, mut n) = (0, 0);
    each(t, q, o, &mut |a, b, g| {
        out.push_str(&t[at..a]);
        out.push_str(&replacement(with, o, keep, g));
        at = b;
        n += 1;
        true
    })?;
    out.push_str(&t[at..]);
    Ok((out, n))
}

/// `with` with $$, $&, $1 to $99 and $<name> put in, as JavaScript's `replace` does.
fn expand(with: &str, group: Group) -> String {
    let mut out = String::with_capacity(with.len());
    let b = with.as_bytes();
    let digit = |i: usize| {
        b.get(i)
            .filter(|c| c.is_ascii_digit())
            .map(|c| (c - b'0') as usize)
    };
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'$' {
            match b.get(i + 1) {
                Some(b'$') => {
                    out.push('$');
                    i += 2;
                    continue;
                }
                Some(b'&') => {
                    out.push_str(&group("0").flatten().unwrap_or_default());
                    i += 2;
                    continue;
                }
                Some(b'<') => {
                    if let Some(end) = with[i + 2..].find('>')
                        && let Some(g) = group(&with[i + 2..i + 2 + end])
                    {
                        out.push_str(&g.unwrap_or_default());
                        i += end + 3;
                        continue;
                    }
                }
                Some(_) => {
                    if let Some(d1) = digit(i + 1) {
                        // Two digits when there's a group with that number, else one.
                        let two = digit(i + 2)
                            .map(|d2| d1 * 10 + d2)
                            .filter(|&n| n > 0)
                            .and_then(|n| group(&n.to_string()).map(|g| (g, 3)));
                        let one = || {
                            (d1 > 0)
                                .then(|| group(&d1.to_string()).map(|g| (g, 2)))
                                .flatten()
                        };
                        if let Some((g, len)) = two.or_else(one) {
                            out.push_str(&g.unwrap_or_default());
                            i += len;
                            continue;
                        }
                    }
                }
                None => {}
            }
        }
        let c = with[i..].chars().next().unwrap_or_default();
        out.push(c);
        i += c.len_utf8().max(1);
    }
    out
}

/// Which names a filter box lets through: text the name contains (any case unless Match case), a
/// pattern for the whole name when it has * or ? (any run of characters, one), else what the find
/// options say. Words apart are each looked for, in any order, as fsd's search does ("ferr sh"
/// lets ferry.sh through); a regular expression is taken whole.
pub enum NameFilter {
    All,
    Text(String),
    Glob(Vec<char>, bool),
    Match(Regex, bool),
    /// Every one of them, a filter per word.
    Words(Vec<NameFilter>),
}

impl NameFilter {
    /// The filter for `q`; Err is what's wrong with a regular expression.
    pub fn new(q: &str, o: FindOpts) -> Result<NameFilter, String> {
        let q = q.trim();
        if !o.regex && q.contains(char::is_whitespace) {
            return Ok(NameFilter::Words(
                q.split_whitespace()
                    .map(|w| NameFilter::new(w, o))
                    .collect::<Result<_, _>>()?,
            ));
        }
        Ok(if q.is_empty() {
            NameFilter::All
        } else if !o.regex && (q.contains('*') || q.contains('?')) {
            let q = if o.case {
                q.to_string()
            } else {
                q.to_lowercase()
            };
            NameFilter::Glob(q.chars().collect(), o.case)
        } else if !o.regex && !o.case && !o.word {
            NameFilter::Text(q.to_lowercase())
        } else {
            NameFilter::Match(compiled(q, o)?, o.word)
        })
    }

    pub fn fits(&self, name: &str) -> bool {
        match self {
            NameFilter::All => true,
            NameFilter::Words(all) => all.iter().all(|f| f.fits(name)),
            NameFilter::Text(q) => name.to_lowercase().contains(q.as_str()),
            NameFilter::Glob(p, case) => {
                let n: Vec<char> = if *case {
                    name.chars().collect()
                } else {
                    name.to_lowercase().chars().collect()
                };
                glob(p, &n)
            }
            NameFilter::Match(re, word) => {
                let mut at = 0;
                while at <= name.len() {
                    let Some(m) = re.find_at(name, at) else {
                        return false;
                    };
                    let (a, b) = (m.start(), m.end());
                    if a != b && (!word || whole_word(name, a, b)) {
                        return true;
                    }
                    at = a + name[a..].chars().next().map_or(1, char::len_utf8);
                }
                false
            }
        }
    }
}

/// Whether `name` fits `pattern`, where * stands for any run of characters and ? for one. Both
/// already lowercased.
pub fn glob(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|i| glob(rest, &name[i..])),
        Some(('?', rest)) => !name.is_empty() && glob(rest, &name[1..]),
        Some((c, rest)) => name.first() == Some(c) && glob(rest, &name[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every match of `f` in the lines of `t`, each line alone.
    fn line_by_line(f: &Finder, t: &str) -> Vec<(usize, usize)> {
        let (mut out, mut start) = (vec![], 0);
        for line in t.split_inclusive(['\n', '\r']) {
            let (text, mut at) = (line.trim_end_matches(['\n', '\r']), 0);
            while let Some((a, b)) = f.next(text, at) {
                out.push((start + a, start + b));
                at = b;
            }
            start += line.len();
        }
        out
    }

    #[test]
    fn by_lines_finds_what_going_through_the_lines_does() {
        let asked = [
            "^a",
            "a$",
            "^a$",
            "^",
            r"\s+",
            r"a\s*b",
            r"\bab\b",
            "[^a]+",
            "(?s).+",
            ".*b",
            "é",
            r"^\s*b",
            r"a\W+b|b",
            r"\w+$",
            "a*",
            "b?$",
            r"[\s\S]b",
            r"[\s\S]*",
            r"\Aa",
            r"a\z",
            "(?-m)^a",
            "(?-m)a$",
            "(?-R)a$",
            "(?R)^b",
            r"a\x0Ab|_",
            r"b[\n]?a",
            r"(?-u:\w)a",
            r"\b{start}a",
            r"(a|b\n)+",
            r"(?P<n>a)(b)?",
            "a.b",
            r"\D",
            r"[\r\n]",
            "(?i)É_|(?-i)B",
        ];
        let parts = [
            "a", "b", "ab", "B", " ", "\n", "\r\n", "\r", "é", "É", "\n\n", "_", "\t", "\u{2028}",
        ];
        // The same texts at each run.
        let mut seed = 88172645463325252u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % n
        };
        let texts: Vec<String> = (0..3000)
            .map(|_| (0..next(14)).map(|_| parts[next(parts.len())]).collect())
            .collect();
        for q in asked {
            for (case, word) in [(false, false), (true, false), (false, true)] {
                for regex in [true, false] {
                    let o = FindOpts { case, word, regex };
                    let (lines, whole) =
                        (Finder::new(q, o).unwrap(), Finder::by_lines(q, o).unwrap());
                    for t in &texts {
                        let mut found = vec![];
                        while let Some(m) = whole.next(t, found.last().map_or(0, |m: &(_, _)| m.1))
                        {
                            found.push(m);
                        }
                        assert_eq!(found, line_by_line(&lines, t), "{q:?} {o:?} in {t:?}");
                    }
                }
            }
        }
        let regex = FindOpts {
            regex: true,
            ..PLAIN
        };
        assert_eq!(
            Finder::by_lines("a(", regex).unwrap_err(),
            Finder::new("a(", regex).unwrap_err()
        );
    }

    const PLAIN: FindOpts = FindOpts {
        case: false,
        word: false,
        regex: false,
    };

    #[test]
    fn plain_text_any_case_or_not() {
        assert_eq!(
            find("Foo foo FOO", "foo", PLAIN, 10).unwrap(),
            [(0, 3), (4, 7), (8, 11)]
        );
        assert_eq!(
            find(
                "Foo foo FOO",
                "foo",
                FindOpts {
                    case: true,
                    ..PLAIN
                },
                10
            )
            .unwrap(),
            [(4, 7)]
        );
        assert_eq!(find("aaa", "a", PLAIN, 2).unwrap().len(), 2);
        assert!(find("abc", "", PLAIN, 10).unwrap().is_empty());
        assert_eq!(
            replace_all("Foo foo FOO bar", "foo", PLAIN, "x", false).unwrap(),
            ("x x x bar".into(), 3)
        );
        assert_eq!(
            replace_all("aaa", "aa", PLAIN, "b", false).unwrap(),
            ("ba".into(), 1)
        );
        // $1 is only put in with a regular expression.
        assert_eq!(
            replace_all("a", "a", PLAIN, "$&", false).unwrap(),
            ("$&".into(), 1)
        );
    }

    #[test]
    fn replacing_keeps_the_case() {
        assert_eq!(
            replace_all("Foo foo FOO", "foo", PLAIN, "bar", true)
                .unwrap()
                .0,
            "Bar bar BAR"
        );
        assert_eq!(keep_case("A", "bar"), "Bar");
        assert_eq!(keep_case("fOO", "bar"), "bar");
        assert_eq!(keep_case("123", "bar"), "bar");
        assert_eq!(keep_case("Élan", "ça"), "Ça");
    }

    #[test]
    fn groups_are_put_in() {
        let g = |n: &str| match n {
            "0" => Some(Some("ab".into())),
            "1" => Some(Some("a".into())),
            "2" => Some(None),
            "x" => Some(Some("X".into())),
            _ => None,
        };
        assert_eq!(
            expand("[$1|$2|$&|$$|$<x>|$<y>|$3|$12|$0|$]", &g),
            "[a||ab|$|X|$<y>|$3|a2|$0|$]"
        );
        assert_eq!(expand("é$1é", &g), "éaé");
    }

    #[test]
    fn words_and_regexes() {
        let word = FindOpts {
            word: true,
            ..PLAIN
        };
        assert_eq!(
            find("a ab a_ (a) ä a", "a", word, 10).unwrap(),
            [(0, 1), (9, 10), (15, 16)]
        );
        let re = FindOpts {
            regex: true,
            ..PLAIN
        };
        assert_eq!(find("x1 y22\nz", r"\d+", re, 10).unwrap(), [(1, 2), (4, 6)]);
        // Empty matches are passed over; ^ is at each line's start.
        assert_eq!(find("ab\nab", "^a?", re, 10).unwrap(), [(0, 1), (3, 4)]);
        assert_eq!(find("ÉTÉ été", "été", PLAIN, 10).unwrap().len(), 2);
        assert!(find("a", "(", re, 10).unwrap_err().contains("unclosed"));
        assert_eq!(
            replace_all(
                "john smith",
                r"(\w+) (?<last>\w+)",
                re,
                "$<last>, $1",
                false
            )
            .unwrap()
            .0,
            "smith, john"
        );
        assert_eq!(
            replacement_at("a1 b2", r"[a-z](\d)", re, "<$1>", false, 3).as_deref(),
            Some("<2>")
        );
        // A regex's special characters are plain text when it's not a regex.
        assert_eq!(find("a.b axb", "a.b", PLAIN, 10).unwrap(), [(0, 3)]);
    }

    #[test]
    fn names_are_filtered_as_the_options_say() {
        let o = |case, word, regex| FindOpts { case, word, regex };
        let fits =
            |q: &str, opts: FindOpts, name: &str| NameFilter::new(q, opts).unwrap().fits(name);
        assert!(fits("PHOTO", o(false, false, false), "my photo.jpg"));
        assert!(!fits("PHOTO", o(true, false, false), "my photo.jpg"));
        assert!(fits("*.JPG", o(false, false, false), "a.jpg"));
        assert!(!fits("*.JPG", o(true, false, false), "a.jpg"));
        assert!(fits("photo", o(false, true, false), "my photo.jpg"));
        assert!(!fits("photo", o(false, true, false), "photos.jpg"));
        assert!(fits(r"^\d+\.png$", o(false, false, true), "12.png"));
        assert!(!fits(r"^\d+\.png$", o(false, false, true), "a12.png"));
        assert!(NameFilter::new("(", o(false, false, true)).is_err());
        assert!(fits("", o(true, true, true), "anything"));
        // Words apart are each looked for, in any order; a regex is whole.
        assert!(fits("ferr sh", o(false, false, false), "ferry.sh"));
        assert!(fits("sh  FERR", o(false, false, false), "ferry.sh"));
        assert!(!fits("ferr ps1", o(false, false, false), "ferry.sh"));
        assert!(fits("f* sh", o(false, false, false), "ferry.sh"));
        assert!(!fits("ferr sh", o(false, true, false), "ferry.sh"));
        assert!(fits("ferry sh", o(false, true, false), "ferry.sh"));
        assert!(!fits("ferr sh", o(false, false, true), "ferry.sh"));
    }
}
