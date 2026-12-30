use super::*;
use crate::find::{FindOpts, Finder};

fn of(regex: &str) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    wanted(regex, false).map(|w| (w.all_of, w.any_of))
}

fn all(pieces: &[&str]) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    Some((pieces.iter().map(|p| p.to_string()).collect(), vec![]))
}

#[test]
fn what_is_certain_is_asked_for() {
    assert_eq!(of("Hello"), all(&["ell", "hel", "llo"]));
    assert_eq!(of(&regex::escape("a.b(c")), all(&[".b(", "a.b", "b(c"]));
    assert_eq!(of(r"^\bfoo\b$"), all(&["foo"]));
    assert_eq!(of("ab(c)de"), all(&["abc", "bcd", "cde"]));
    // The long s and the Kelvin sign match s and k.
    assert_eq!(of("\u{212a}i\u{17f}"), all(&["kis"]));
    assert_eq!(of("[Ff]oo"), all(&["foo"]));
    assert_eq!(of("(?x) f o o # bar"), all(&["foo"]));
    assert_eq!(of("foo.*bar"), all(&["bar", "foo"]));
    assert_eq!(of("foox*bar"), all(&["bar", "foo"]));
    assert_eq!(of("foo(x\\d+)?bar"), all(&["bar", "foo"]));
    // "ab", then any number of b, then "cd".
    assert_eq!(of("xab+cde"), all(&["bcd", "cde", "xab"]));
    assert_eq!(of("abc{2,}def"), all(&["abc", "bcc", "ccd", "cde", "def"]));
    assert_eq!(
        of("(foo|bar)baz"),
        all(&["baz"]).map(|(a, _)| (
            a,
            vec![
                vec!["arb".into(), "bar".into(), "baz".into(), "rba".into()],
                vec!["baz".into(), "foo".into(), "oba".into(), "oob".into()],
            ]
        ))
    );
    assert_eq!(
        of("foo.*x|quux\\w"),
        Some((
            vec![],
            vec![vec!["foo".into()], vec!["quu".into(), "uux".into()]]
        ))
    );
    for nothing in [
        "ab",
        "a.c",
        "\\w+",
        "(foo)?",
        "(foo){0}",
        "foo|a",
        "foo|.*",
        "[a-z]{3}",
        "ab|cd",
        "(?:)",
        "(unclosed",
    ] {
        assert_eq!(of(nothing), None, "{nothing}");
    }
    // Case that must match asks for the same pieces: the index knows no case.
    assert_eq!(wanted("FooBar", true), wanted("foobar", false));
}

#[test]
fn a_question_stays_within_fsds_limits() {
    let long: String = (0..2000u32)
        .map(|i| char::from_u32(0x4e00 + i).unwrap())
        .collect();
    assert_eq!(wanted(&long, false).unwrap().all_of.len(), MOST_ALL);
    let many = (0..80).map(|i| format!("{i:02}word.*")).collect::<Vec<_>>();
    // Too many alternatives: none of them is left out, the group is.
    assert_eq!(wanted(&many.join("|"), false), None);
    let w = wanted(&many[..60].join("|"), false).unwrap();
    assert_eq!(w.any_of.len(), 60);
    let w = wanted(
        &format!("{long}.*({})", [long.as_str(); 3].join("|")),
        false,
    )
    .unwrap();
    let total: usize = w.all_of.len() + w.any_of.iter().map(Vec::len).sum::<usize>();
    assert!(total <= MOST_PIECES, "{total}");
    assert!(
        w.any_of
            .iter()
            .all(|a| !a.is_empty() && a.len() <= MOST_EACH)
    );
}

/// Whether a file holding `text` is one the index names for `w`.
fn named(w: &Wanted, text: &str) -> bool {
    let has = pieces(text);
    w.all_of.iter().all(|p| has.contains(p))
        && (w.any_of.is_empty() || w.any_of.iter().any(|a| a.iter().all(|p| has.contains(p))))
}

/// As Find in folder matches: within a line.
fn found(finder: &Finder, text: &str) -> bool {
    text.split(['\n', '\r'])
        .any(|line| finder.next(line, 0).is_some())
}

/// Numbers that are the same each run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn of<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

/// Letters whose case is odd among them.
const LETTERS: &[char] = &[
    'a', 'b', 'c', 'A', 'B', 'k', 'K', '\u{212a}', 's', 'S', '\u{17f}', 'é', 'É', 'σ', 'ς', 'Σ',
    'i', 'I', 'ı', 'İ', 'ß', 'ẞ', 'ǅ', 'ǆ', 'ω', '\u{2126}', '日', '0', '1', ' ', '_', '-', '.',
    '(', '{', '\t',
];

/// Another character that may match `c` when case is ignored, or `c` itself.
fn other_case(r: &mut Random, c: char) -> char {
    let same: Vec<char> = LETTERS
        .iter()
        .copied()
        .filter(|&l| fold(l) == fold(c))
        .collect();
    if same.is_empty() { c } else { r.of(&same) }
}

/// An expression, and a text made to fit it (most of the time).
fn expression(r: &mut Random, depth: usize) -> (String, String) {
    let kind = if depth > 2 { r.below(5) } else { r.below(11) };
    match kind {
        0..=2 => {
            let text: String = (0..1 + r.below(5)).map(|_| r.of(LETTERS)).collect();
            (regex::escape(&text), text)
        }
        3 => {
            let (a, b) = (r.of(LETTERS), r.of(LETTERS));
            let class = format!(
                "[{}{}]",
                regex::escape(&a.to_string()),
                regex::escape(&b.to_string())
            );
            (class, r.of(&[a, b]).to_string())
        }
        4 => {
            let (e, t) = r.of(&[
                (".", "x"),
                (r"\w", "a"),
                (r"\d", "1"),
                (r"\s", " "),
                (r"\b", ""),
                ("^", ""),
                ("$", ""),
                ("[^a]", "b"),
                (r"\x61", "a"),
                (r"\u{212A}", "k"),
                (r"\pL", "σ"),
                (r"(?-u:\w)", "a"),
                ("[a-c]", "b"),
                ("(?i)", ""),
                ("(?-i)", ""),
            ]);
            (e.into(), t.into())
        }
        5 | 6 => {
            let parts: Vec<_> = (0..2 + r.below(3))
                .map(|_| expression(r, depth + 1))
                .collect();
            (
                parts.iter().map(|p| p.0.as_str()).collect(),
                parts.iter().map(|p| p.1.as_str()).collect(),
            )
        }
        7 => {
            let parts: Vec<_> = (0..2 + r.below(3))
                .map(|_| expression(r, depth + 1))
                .collect();
            let text = parts[r.below(parts.len())].1.clone();
            let all: Vec<_> = parts.iter().map(|p| p.0.as_str()).collect();
            (format!("(?:{})", all.join("|")), text)
        }
        8 | 9 => {
            let (e, t) = expression(r, depth + 1);
            let (op, least, most) = r.of(&[
                ("?", 0, 1),
                ("*", 0, 3),
                ("+", 1, 4),
                ("{0}", 0, 0),
                ("{2}", 2, 2),
                ("{3,}", 3, 5),
                ("{0,2}", 0, 2),
                ("{1,3}?", 1, 3),
            ]);
            let times = least + r.below(most - least + 1);
            (format!("(?:{e}){op}"), t.repeat(times))
        }
        _ => {
            let (e, t) = expression(r, depth + 1);
            let flags = r.of(&["(?i:", "(?-i:", "(?x:", "(?s:", "(?m:", "(?P<n>", "("]);
            (format!("{flags}{e})"), t)
        }
    }
}

/// Every file a search finds something in has the pieces asked for.
#[test]
fn a_file_with_a_match_is_always_named() {
    let mut r = Random(0x2545_f491_4f6c_dd1d);
    let (mut matched, mut narrowed) = (0, 0);
    for _ in 0..10_000 {
        let (mut regex, text) = expression(&mut r, 0);
        // More of them long enough to ask for something.
        let mut fits = text;
        if r.below(2) == 0 {
            let (e, t) = expression(&mut r, 0);
            regex.push_str(&e);
            fits.push_str(&t);
        }
        for case in [false, true] {
            let opts = FindOpts {
                case,
                regex: true,
                word: r.below(4) == 0,
            };
            let Ok(finder) = Finder::new(&regex, opts) else {
                continue;
            };
            let Some(w) = wanted(&regex, case) else {
                continue;
            };
            for _ in 0..4 {
                let mut text: String = fits.chars().map(|c| other_case(&mut r, c)).collect();
                match r.below(4) {
                    0 => text = fits.clone(),
                    1 => text = format!("{} {text}\r\nmore", r.of(LETTERS)),
                    2 => text.insert(0, '\n'),
                    _ => {}
                }
                if found(&finder, &text) {
                    matched += 1;
                    assert!(
                        named(&w, &text),
                        "{regex:?} (case {case}) finds {text:?}, not named by {w:?}"
                    );
                }
                narrowed += usize::from(!named(&w, "nothing of it"));
            }
        }
    }
    // The test tests something.
    assert!(matched > 2_000 && narrowed > 2_000, "{matched} {narrowed}");
}

/// Plain text, in any case: what the file has of it, however it's written there, is named.
#[test]
fn plain_text_in_any_case_is_named() {
    let mut r = Random(7);
    for _ in 0..20_000 {
        let text: String = (0..3 + r.below(8)).map(|_| r.of(LETTERS)).collect();
        let there: String = text.chars().map(|c| other_case(&mut r, c)).collect();
        let finder = Finder::new(&text, FindOpts::default()).unwrap();
        let w = wanted(&regex::escape(&text), false).unwrap();
        if finder.next(&there, 0).is_some() {
            assert!(named(&w, &there), "{text:?} finds {there:?}: {w:?}");
        }
    }
}
