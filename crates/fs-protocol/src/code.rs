//! What fsd's code index and Ferry's Find in folder must agree on, or the index would leave out
//! files a search finds: which files are read, and the three-letter pieces a text is filed and
//! looked up under.

use std::collections::BTreeSet;

use regex_syntax::hir::{ClassUnicode, ClassUnicodeRange};

pub use ferry_text::Encoding;

/// A file over this isn't searched, so fsd doesn't index one either: it's listed as one that
/// can't be looked up.
pub const TOO_BIG: u64 = 2 << 20;

/// Folders Find in folder doesn't go into, by name, and fsd's code index neither.
pub const SKIPPED: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".build",
    "__pycache__",
    ".venv",
];

/// ripgrep's own ignore file, read by both beside `.gitignore` and `.ignore`, and before them.
pub const RGIGNORE: &str = ".rgignore";

/// The version of how text is read and cut into pieces: an index made by another is made anew.
/// A change to it also bumps `PROTOCOL_VERSION`, so that Ferry and fsd agree.
pub const RULES: u32 = 1;

/// How many characters a piece has.
pub const PIECE: usize = 3;

/// Whether fsd's code index can answer for a folder. Only `Ready` comes with files; for any
/// other, read the folder's files as without an index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum CodeState {
    Ready,
    /// A code folder added a moment ago, or whose index is being made anew.
    Reading,
    /// Its disk is unplugged, or the folder is gone.
    Offline,
    /// In no code folder, or in a part that fsd's exclusions keep it out of, or that this
    /// client isn't shown.
    #[default]
    NotIndexed,
    /// More files can't be looked up than are worth listing.
    TooChanged,
    /// More files than Find in folder reads, or listing them took too long.
    TooLarge,
}

/// What fsd's code index says of a folder. Paths are relative to the folder asked about, with
/// "/". Only a `Ready` answer lists any: then every file Find in folder would read there, but
/// those of `files`, `unread` and under `unread_folders`, holds nothing of what's looked for.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CodeAnswer {
    pub state: CodeState,
    /// The files that have the pieces.
    pub files: Vec<String>,
    /// Files to be read whatever they hold, as the index can't say.
    pub unread: Vec<String>,
    /// Folders whose files aren't listed at all: walk them and read what's there.
    pub unread_folders: Vec<String>,
    /// How many files aren't text.
    pub binary: u32,
}

/// One of the folders fsd indexes the code of.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CodeFolder {
    pub path: String,
    /// `Ready`, `Reading` or `Offline`.
    pub state: CodeState,
    /// How many of its files are in the index.
    pub files: u64,
    /// How big those files are together.
    pub bytes: u64,
    /// The index's size on the disk: the folder's share of it, by `bytes`, so an estimate where
    /// there's more than one folder.
    pub disk_bytes: u64,
}

/// `c` as the pieces have it: one character for all that match each other when case is ignored,
/// which is what the `regex` crate does (Unicode's simple case folding: é and É, but also s and
/// the long ſ, k and the Kelvin sign, σ and ς). Never more or less than one character, as a
/// match has as many characters as what's looked for.
pub fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut class = ClassUnicode::new([ClassUnicodeRange::new(c, c)]);
    // Fails only without the tables, which the `unicode-case` feature has.
    if class.try_case_fold_simple().is_err() {
        return c;
    }
    // Sorted, so the first is the least: an ASCII letter when the class has one.
    match class.ranges().first() {
        Some(r) if r.start().is_ascii() => r.start().to_ascii_lowercase(),
        Some(r) => r.start(),
        None => c,
    }
}

/// `text` with every character folded.
pub fn folded(text: &str) -> String {
    text.chars().map(fold).collect()
}

/// The pieces of `text`: every run of three characters in it, folded. A text that matches
/// `text`, case ignored or not, has all of them. None for under three characters.
pub fn pieces(text: &str) -> BTreeSet<String> {
    let chars: Vec<char> = text.chars().map(fold).collect();
    chars.windows(PIECE).map(|w| w.iter().collect()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character with another case, by Rust's own tables or the folding's.
    fn cased() -> Vec<char> {
        (0..=char::MAX as u32)
            .filter_map(char::from_u32)
            .filter(|&c| {
                let mut class = ClassUnicode::new([ClassUnicodeRange::new(c, c)]);
                class.try_case_fold_simple().unwrap();
                let one = |r: &ClassUnicodeRange| r.start() == r.end();
                !c.to_lowercase().eq([c])
                    || !c.to_uppercase().eq([c])
                    || class.ranges().len() != 1
                    || !class.ranges().iter().all(one)
            })
            .collect()
    }

    fn matcher(c: char) -> regex::Regex {
        regex::RegexBuilder::new(&regex::escape(&c.to_string()))
            .case_insensitive(true)
            .build()
            .unwrap()
    }

    #[test]
    fn what_regex_matches_without_case_folds_the_same() {
        let cased = cased();
        assert!(cased.len() > 2_500, "{}", cased.len());
        let all: String = cased.iter().collect();
        let mut pairs = 0;
        for &c in &cased {
            for m in matcher(c).find_iter(&all) {
                let other = m.as_str().chars().next().unwrap();
                assert_eq!(fold(other), fold(c), "{c:?} matches {other:?}");
                pairs += usize::from(other != c);
            }
        }
        assert!(pairs > 2_500, "{pairs}");
    }

    #[test]
    fn a_character_without_another_case_matches_only_itself() {
        // Over all of Unicode, what the ASCII letters and the odd ones out match.
        let every: String = (0..=char::MAX as u32).filter_map(char::from_u32).collect();
        for c in ('a'..='z').chain(['ß', 'é', 'ſ', 'K', 'ς', 'İ', 'ı', 'µ', 'ǅ', 'ᾳ', 'Ω'])
        {
            for m in matcher(c).find_iter(&every) {
                let other = m.as_str().chars().next().unwrap();
                assert_eq!(fold(other), fold(c), "{c:?} matches {other:?}");
            }
        }
    }

    #[test]
    fn pieces_agree_across_case() {
        for (a, b) in [
            ("openFile", "OPENFILE"),
            ("éàç", "ÉÀÇ"),
            ("ſet", "SET"),
            ("\u{212A}ey", "key"),
            ("οδός", "ΟΔΌΣ"),
            ("οδόσ", "οδός"),
            ("µm²", "ΜM²"),
        ] {
            assert_eq!(pieces(a), pieces(b), "{a} {b}");
        }
        // Not two letters for one, as the search doesn't either.
        assert_ne!(pieces("straße"), pieces("strasse"));
        assert_eq!(pieces("İst").len(), 1);
        assert!(pieces("ab").is_empty());
        assert!(pieces("é😀").is_empty());
        assert_eq!(
            pieces("a->b").into_iter().collect::<Vec<_>>(),
            ["->b", "a->"]
        );
    }
}
