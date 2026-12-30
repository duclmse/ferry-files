//! Quick open's matching: which paths the words typed find, how well, and which of their
//! letters matched. Each word's letters must be there in order (`nucleo-matcher`, which scores
//! starts of words, capitals and letters in a row), the words in any order, without regard to
//! case. A word found in the name counts for more than one found only in the folders. A letter
//! typed without an accent finds the accented one too; typed with it, only that one.
//!
//! Paths are relative, with "/" between names.

use nucleo_matcher::chars::{normalize, to_lower_case};
use nucleo_matcher::{Config, Matcher as Nucleo, Utf32Str};
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

/// What a letter matched in the name counts for, more than one in the folders.
const NAME: u32 = 10;
/// The same, when the letters are spread through the name.
const SPREAD: u32 = 4;
/// nucleo's points for a letter, and for one that follows the one before. A match in the name
/// with fewer than letters in a row have is spread out.
const LETTER: u32 = 16;
const NEXT: u32 = 4;
/// The most letters a word may have: nucleo counts its points in 16 bits, and no name is near it.
const LONGEST: usize = 1024;

/// The kinds of character in `path`, a bit each: every path a query finds has all of
/// `Query::letters`, so the others needn't be read. Meant to be made once for each path.
pub fn letters(path: &str) -> u64 {
    let mut all = 0;
    for c in path.chars() {
        // One that joins others into another character: nothing is said of such a path.
        if !alone(c) {
            return u64::MAX;
        }
        all |= bit(c);
        if !c.is_ascii() {
            // What it's found by when a letter is typed without its accent.
            all |= bit(to_lower_case(c)) | bit(to_lower_case(normalize(c)));
        }
    }
    all
}

/// The bit of `letters` for a character: a letter's in either case, a digit's, a few signs', and
/// one for all other ASCII and one for all that isn't.
fn bit(c: char) -> u64 {
    1 << match c {
        'a'..='z' => c as u32 - 'a' as u32,
        'A'..='Z' => c as u32 - 'A' as u32,
        '0'..='9' => 26 + c as u32 - '0' as u32,
        '/' => 36,
        '.' => 37,
        '_' => 38,
        '-' => 39,
        c if c.is_ascii() => 40,
        _ => 41,
    }
}

/// The words typed, read once for all the paths.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    words: Vec<Word>,
}

/// A word as nucleo takes it: a character for each grapheme, in lowercase.
#[derive(Clone, Debug, PartialEq)]
struct Word {
    chars: Vec<char>,
    /// The same, when they're all ASCII.
    ascii: Vec<u8>,
    /// Whether it has no accented letter, so "e" finds "é" too.
    plain: bool,
}

impl Word {
    fn needle(&self) -> Utf32Str<'_> {
        if self.ascii.len() == self.chars.len() {
            Utf32Str::Ascii(&self.ascii)
        } else {
            Utf32Str::Unicode(&self.chars)
        }
    }
}

/// The character a grapheme is matched by: its first, once composed.
fn first(grapheme: &str) -> char {
    match grapheme.as_bytes() {
        &[b] => char::from(b),
        _ => grapheme.nfc().next().unwrap_or(' '),
    }
}

impl Query {
    /// `backslash`: whether "\" typed means "/", as where it's how paths are written (Windows).
    pub fn new(text: &str, backslash: bool) -> Query {
        let word = |w: &str| {
            let chars: Vec<char> = w
                .graphemes(true)
                .map(|g| match to_lower_case(first(g)) {
                    '\\' if backslash => '/',
                    c => c,
                })
                .collect();
            Word {
                ascii: chars
                    .iter()
                    .filter(|c| c.is_ascii())
                    .map(|&c| c as u8)
                    .collect(),
                plain: chars.iter().all(|&c| normalize(c) == c),
                chars,
            }
        };
        Query {
            words: text.split_whitespace().map(word).collect(),
        }
    }

    /// Whether nothing is typed, so every path is found.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// What `letters` of a path must hold for this to find it.
    pub fn letters(&self) -> u64 {
        let chars = self.words.iter().flat_map(|w| &w.chars);
        chars.fold(0, |all, &c| all | bit(c))
    }

    /// Whether every path this finds, `old` found too, so only those need looking through: each
    /// of `old`'s words is the start of this one's in the same place, and takes accents as
    /// loosely.
    pub fn narrows(&self, old: &Query) -> bool {
        self.words.len() >= old.words.len()
            && old
                .words
                .iter()
                .zip(&self.words)
                .all(|(o, n)| n.chars.starts_with(&o.chars) && (o.plain || !n.plain))
    }
}

/// Matches paths, keeping its working memory between them: one for each thread.
pub struct Matcher {
    nucleo: Nucleo,
    /// The path's characters, when it isn't ASCII.
    chars: Vec<char>,
    indices: Vec<u32>,
}

impl Default for Matcher {
    fn default() -> Self {
        Matcher {
            nucleo: Nucleo::new(Config::DEFAULT.match_paths()),
            chars: vec![],
            indices: vec![],
        }
    }
}

/// Whether `c` is a grapheme by itself whatever is beside it: ASCII and precomposed Latin and
/// Greek, kana and the common Chinese characters. (A new line after a carriage return isn't,
/// and no name has one.)
fn alone(c: char) -> bool {
    matches!(c, '\0'..='\u{2ff}' if c != '\r')
        || matches!(c, '\u{1e00}'..='\u{1fff}' | '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' | '\u{4e00}'..='\u{9fff}')
}

/// `path` as nucleo takes it, and where its name starts in that.
fn haystack<'a>(path: &'a str, chars: &'a mut Vec<char>) -> (Utf32Str<'a>, usize) {
    if path.is_ascii() {
        let name = path.rfind('/').map_or(0, |i| i + 1);
        return (Utf32Str::Ascii(path.as_bytes()), name);
    }
    chars.clear();
    // nucleo lowers the case of a lowercase letter that has another ("ς", "ſ") when it first
    // looks, and not when it scores, which trips it up: they're given to it lowered.
    let lowered = |c: char| match c {
        c if !c.is_ascii() && c.is_lowercase() => to_lower_case(c),
        c => c,
    };
    // Splitting into graphemes is most of the work, and most paths have none of two characters.
    let mut single = true;
    chars.extend(path.chars().map(|c| {
        single &= alone(c);
        lowered(c)
    }));
    if !single {
        chars.clear();
        chars.extend(path.graphemes(true).map(|g| lowered(first(g))));
    }
    let name = chars.iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
    (Utf32Str::Unicode(chars), name)
}

/// The name of `path`, when it can be matched as it is though the folders aren't ASCII: that
/// saves reading the whole path into characters where a word is in the name.
fn ascii_name(path: &str) -> Option<&str> {
    let (folders, name) = path.rsplit_once('/')?;
    // The "/" is a grapheme by itself, so the name starts where `haystack` has it start.
    let apart = folders.chars().next_back().is_none_or(alone);
    (apart && name.is_ascii() && !name.contains('\r')).then_some(name)
}

/// How well one word fits, and whether that's in the name alone. `name` is the path's end, or
/// all of it when `bare`; `path` is asked for only when the name doesn't settle it.
fn word_score<'a>(
    nucleo: &mut Nucleo,
    word: &Word,
    name: Utf32Str<'_>,
    bare: bool,
    path: impl FnOnce() -> Utf32Str<'a>,
) -> Option<(u32, bool)> {
    if word.chars.len() > LONGEST {
        return None;
    }
    nucleo.config.normalize = word.plain;
    let len = word.chars.len() as u32;
    let tidy = LETTER * len + NEXT * (len - 1);
    let in_name = nucleo.fuzzy_match(name, word.needle()).map(|s| {
        let s = u32::from(s);
        (s, s + if s >= tidy { NAME } else { SPREAD } * len)
    });
    if let Some((s, with_name)) = in_name
        && (bare || s >= tidy)
    {
        return Some((with_name, true));
    }
    let in_path = nucleo.fuzzy_match(path(), word.needle()).map(u32::from);
    match (in_name, in_path) {
        (Some((_, n)), Some(p)) if p > n => Some((p, false)),
        (Some((_, n)), _) => Some((n, true)),
        (None, p) => p.map(|p| (p, false)),
    }
}

impl Matcher {
    /// How well `path` fits, the more the better; None when a word isn't in it. With nothing
    /// typed, the nearer the top the better.
    pub fn score(&mut self, query: &Query, path: &str) -> Option<u32> {
        if query.words.is_empty() {
            let depth = path.bytes().filter(|&b| b == b'/').count();
            return Some(u32::MAX - u32::try_from(depth).unwrap_or(u32::MAX));
        }
        let (nucleo, chars) = (&mut self.nucleo, &mut self.chars);
        let mut total = 0u32;
        if !path.is_ascii()
            && let Some(name) = ascii_name(path)
        {
            let name = Utf32Str::Ascii(name.as_bytes());
            let mut read = false;
            for word in &query.words {
                let (chars, read) = (&mut *chars, &mut read);
                let score = word_score(nucleo, word, name, false, move || {
                    if !std::mem::replace(read, true) {
                        haystack(path, chars);
                    }
                    Utf32Str::Unicode(chars)
                });
                total = total.saturating_add(score?.0);
            }
            return Some(total);
        }
        let (path, name) = haystack(path, chars);
        for word in &query.words {
            let end = path.slice(name..);
            total = total.saturating_add(word_score(nucleo, word, end, name == 0, || path)?.0);
        }
        Some(total)
    }

    /// The bytes of `path` the words matched, in order and apart, each a whole grapheme.
    /// Empty when it doesn't fit.
    pub fn marks(&mut self, query: &Query, path: &str) -> Vec<Range<usize>> {
        let (hay, name) = haystack(path, &mut self.chars);
        let mut all: Vec<u32> = vec![];
        for word in &query.words {
            let Some((_, in_name)) =
                word_score(&mut self.nucleo, word, hay.slice(name..), name == 0, || hay)
            else {
                return vec![];
            };
            let from = if in_name { name } else { 0 };
            self.indices.clear();
            self.nucleo
                .fuzzy_indices(hay.slice(from..), word.needle(), &mut self.indices);
            all.extend(self.indices.iter().map(|&i| i + from as u32));
        }
        all.sort_unstable();
        all.dedup();
        let bytes: Vec<Range<usize>> = if path.is_ascii() {
            all.iter().map(|&i| i as usize..i as usize + 1).collect()
        } else {
            let mut wanted = all.iter().map(|&i| i as usize).peekable();
            path.grapheme_indices(true)
                .enumerate()
                .filter(|(i, _)| wanted.next_if_eq(i).is_some())
                .map(|(_, (at, g))| at..at + g.len())
                .collect()
        };
        let mut joined: Vec<Range<usize>> = vec![];
        for r in bytes {
            match joined.last_mut() {
                Some(last) if last.end == r.start => last.end = r.end,
                _ => joined.push(r),
            }
        }
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `paths` as `text` finds them, the best first.
    fn found<'a>(text: &str, paths: &[&'a str]) -> Vec<&'a str> {
        let (q, mut m) = (Query::new(text, false), Matcher::default());
        let mut out: Vec<(u32, &str)> = paths
            .iter()
            .filter_map(|p| Some((m.score(&q, p)?, *p)))
            .collect();
        out.sort_by_key(|&(s, p)| (std::cmp::Reverse(s), p.len(), p));
        out.into_iter().map(|(_, p)| p).collect()
    }

    /// The letters `text` marks in `path`, in brackets.
    fn marked(text: &str, path: &str) -> String {
        let marks = Matcher::default().marks(&Query::new(text, false), path);
        let mut out = String::new();
        let mut at = 0;
        for r in marks {
            out += &path[at..r.start];
            out += &format!("[{}]", &path[r.start..r.end]);
            at = r.end;
        }
        out + &path[at..]
    }

    #[test]
    fn a_path_found_has_the_letters_typed() {
        let bits = [
            "a",
            "M",
            "main",
            "_",
            "-",
            ".",
            "/",
            " ",
            "é",
            "É",
            "e\u{301}",
            "\u{301}",
            "日",
            "ς",
            "ſ",
            "İ",
            "ı",
            "\u{212a}",
            "\u{600}",
            "\r",
            "\n",
            "👩\u{200d}💻",
            "ß",
            "ø",
            "7",
            "ﬁ",
            "+",
        ];
        let words = [
            "a",
            "m",
            "main",
            "é",
            "e",
            "s",
            "ſ",
            "σ",
            "ς",
            "i",
            "k",
            "日",
            "/",
            "7",
            "_",
            "+",
            "ß",
            "o",
            "\u{212a}",
            "İ",
            "ı",
            "ø",
            "\u{301}",
            "👩\u{200d}💻",
            "ﬁ",
            ".",
        ];
        let mut seed = 5u64;
        let mut next = move |below: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        let (mut m, mut found) = (Matcher::default(), 0);
        for _ in 0..200_000 {
            let path: String = (0..1 + next(8)).map(|_| bits[next(bits.len())]).collect();
            let typed = [words[next(words.len())], words[next(words.len())]];
            let typed = typed.join(["", " "][next(2)]);
            let query = Query::new(&typed, false);
            if m.score(&query, &path).is_some() {
                found += 1;
                let missing = query.letters() & !letters(&path);
                assert_eq!(missing, 0, "{typed:?} in {path:?}");
            }
        }
        assert!(found > 1_000, "{found}");
    }

    /// nucleo scores a letter alone wrongly in a path that isn't ASCII, missing starts of words.
    #[test]
    fn a_name_counts_the_same_under_a_folder_with_an_accent() {
        let mut m = Matcher::default();
        for typed in ["v", "1", "vi", "m v", "pane"] {
            let query = Query::new(typed, false);
            for name in ["pane_view.1.rs", "main1 pane view"] {
                let plain = m.score(&query, &format!("Cafe/{name}"));
                assert_eq!(m.score(&query, &format!("Café/{name}")), plain, "{typed:?}");
            }
        }
    }

    #[test]
    fn the_order_for_what_is_typed() {
        let paths = [
            "src/app/window_tests.rs",
            "src/app.rs",
            "src/main.rs",
            "src/domain.rs",
            "docs/main/notes.md",
            "src/palette.rs",
            "src/pane/code.rs",
            "src/FileEditor.tsx",
            "src/water.rs",
            "tests/a.rs",
            "the_settings.rs",
            "README.md",
            ".env",
        ];
        #[rustfmt::skip]
        let table: &[(&str, &[&str])] = &[
            // The start of the name, then within a name, then a folder.
            ("main", &["src/main.rs", "src/domain.rs", "docs/main/notes.md"]),
            // Starts of words.
            ("wt", &["src/app/window_tests.rs"]),
            // Capitals.
            ("fe", &["src/FileEditor.tsx"]),
            // Letters in a row, over spread ones.
            ("pal", &["src/palette.rs"]),
            // A tidy folder over letters spread through a name.
            ("tests", &["src/app/window_tests.rs", "tests/a.rs", "the_settings.rs"]),
            // Words in any order, each found.
            ("rs code", &["src/pane/code.rs"]),
            ("code rs", &["src/pane/code.rs"]),
            ("code zz", &[]),
            ("env", &[".env"]),
            ("READ", &["README.md"]),
        ];
        for (typed, want) in table {
            let got = found(typed, &paths);
            assert_eq!(
                &got[..want.len().min(got.len())],
                *want,
                "{typed:?}: {got:?}"
            );
            assert_eq!(got.is_empty(), want.is_empty(), "{typed:?}: {got:?}");
        }
        // Nothing typed: everything, the nearest the top first.
        assert_eq!(found("", &["a/b/c", "z", "a/b"]), ["z", "a/b", "a/b/c"]);
        // The shorter of two alike.
        assert_eq!(
            found("app", &["x/y/app.rs", "app.rs"]),
            ["app.rs", "x/y/app.rs"]
        );
    }

    #[test]
    fn marks_the_letters_matched() {
        assert_eq!(marked("main", "src/main.rs"), "src/[main].rs");
        assert_eq!(marked("rs sma", "src/main.rs"), "[s]rc/[ma]in.[rs]");
        assert_eq!(marked("nothing", "src/main.rs"), "src/main.rs");
        assert_eq!(marked("", "src/main.rs"), "src/main.rs");
        assert_eq!(
            marked("cv", "Ünïcode/Résumé CV.pdf"),
            "Ünïcode/Résumé [CV].pdf"
        );
        assert_eq!(marked("é", "cafe/café"), "cafe/caf[é]");
        // A name kept decomposed, as macOS may: the letter and its accent are marked as one.
        assert_eq!(marked("fé", "cafe\u{301}.txt"), "ca[fe\u{301}].txt");
        assert_eq!(marked("👍x", "a👨‍👩‍👧/👍🏽x"), "a👨‍👩‍👧/[👍🏽x]");
    }

    #[test]
    fn case_and_accents() {
        let paths = ["École.txt", "ecole.txt", "ЖУРНАЛ.log", "日本語/メモ.txt"];
        assert_eq!(found("ECOLE", &paths), ["ecole.txt", "École.txt"]);
        assert_eq!(found("école", &paths), ["École.txt"]);
        assert_eq!(found("ÉCOLE", &paths), ["École.txt"]);
        assert_eq!(found("журнал", &paths), ["ЖУРНАЛ.log"]);
        assert_eq!(found("メモ 日本", &paths), ["日本語/メモ.txt"]);
    }

    #[test]
    fn a_backslash_is_a_slash_only_where_asked() {
        let mut m = Matcher::default();
        assert!(
            m.score(&Query::new("src\\main", true), "src/main.rs")
                .is_some()
        );
        assert!(
            m.score(&Query::new("src\\main", false), "src/main.rs")
                .is_none()
        );
        assert!(m.score(&Query::new("a\\b", false), "a\\b.txt").is_some());
    }

    #[test]
    fn a_longer_text_narrows_only_when_it_finds_no_more() {
        let q = |t| Query::new(t, false);
        assert!(q("ma").narrows(&q("m")));
        assert!(q("m a").narrows(&q("m")));
        assert!(q("m ").narrows(&q("m")));
        assert!(q("eé").narrows(&q("e")));
        assert!(!q("m").narrows(&q("ma")));
        assert!(!q("ba").narrows(&q("a")));
        // An accent typed after its letter changes the letter; typed whole or in two, it's one.
        assert!(!q("e\u{301}").narrows(&q("e")));
        assert!(q("e\u{301}x").narrows(&q("é")));
        assert!(q("e\u{301}").narrows(&q("")));
    }

    #[test]
    fn a_character_taken_alone_is_a_grapheme() {
        let simple: Vec<char> = (0..=0x10ffff)
            .filter_map(char::from_u32)
            .filter(|&c| alone(c))
            .collect();
        // Between two of them, of each kind, there is always a break.
        for &edge in &['a', '\n', 'é', 'か', 'ア', '中', '\u{ad}'] {
            let text: String = simple.iter().flat_map(|&c| [edge, c, c]).collect();
            assert_eq!(text.graphemes(true).count(), text.chars().count());
        }
    }

    #[test]
    fn very_long_paths_and_words() {
        let mut m = Matcher::default();
        for piece in ["a", "é", "日"] {
            let path = format!("{}/x{}", piece.repeat(3_000), piece.repeat(3_000));
            for typed in [1, 2, 300, LONGEST] {
                let q = Query::new(&piece.repeat(typed), false);
                assert!(m.score(&q, &path).is_some(), "{piece} {typed}");
                assert!(!m.marks(&q, &path).is_empty());
            }
            let q = Query::new(&piece.repeat(LONGEST + 1), false);
            assert_eq!(m.score(&q, &path), None);
        }
    }

    /// Made-up paths and texts of awkward characters: nothing panics, what's marked is whole
    /// characters that were typed, and a text that narrows finds nothing new.
    #[test]
    fn any_characters() {
        const PIECES: &[&str] = &[
            "a", "B", "e", "é", "É", "e\u{301}", "\u{301}", "/", "\\", " ", ".", "_", "-", "ß",
            "İ", "ı", "ǅ", "ﬁ", "Σ", "ς", "ᄀ", "ᅡ", "가", "日", "👍", "🏽", "\u{200d}", "👩",
            "\r\n", "\r", "\t", "🇻", "🇳", "Ａ", "Å", "\u{212b}",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut m = Matcher::default();
        let mut matched = 0;
        for _ in 0..30_000 {
            let mut some = |most: usize| -> String {
                (0..next(most))
                    .map(|_| PIECES[next(PIECES.len())])
                    .collect()
            };
            let (path, typed, more) = (some(20), some(5), some(3));
            let short = Query::new(&typed, false);
            let long = Query::new(&format!("{typed}{more}"), false);
            for q in [&short, &long] {
                let score = m.score(q, &path);
                let marks = m.marks(q, &path);
                let mut end = 0;
                for r in &marks {
                    assert!(
                        r.start >= end && r.end > r.start,
                        "{path:?} {q:?} {marks:?}"
                    );
                    for g in path[r.start..r.end].graphemes(true) {
                        let c = to_lower_case(first(g));
                        assert!(
                            q.words.iter().any(|w| w
                                .chars
                                .iter()
                                .any(|&w| w == c || w == normalize(c))
                                || w.chars.contains(&to_lower_case(normalize(first(g))))),
                            "{path:?} {q:?} marks {g:?}"
                        );
                    }
                    end = r.end;
                }
                if score.is_none() {
                    assert!(marks.is_empty());
                }
            }
            if long.narrows(&short) && m.score(&long, &path).is_some() {
                matched += 1;
                assert!(
                    m.score(&short, &path).is_some(),
                    "{path:?} {typed:?} {more:?}"
                );
            }
        }
        assert!(matched > 100, "{matched}");
    }
}
