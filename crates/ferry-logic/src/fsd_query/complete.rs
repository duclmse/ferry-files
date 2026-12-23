//! Completing the word being typed in a search: fsd's parameters (`size:`, `dm:`, `ext:` …) from
//! the first letters of their names, then the values a parameter takes (`size:large`,
//! `dm:lastweek`). The names and values are those fs-daemon's `query/parser` reads; Everything
//! reads the same ones.

/// What the word being typed can become: where it starts in the text, and the choices.
#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    /// The byte where the word starts; a choice replaces the text from there to the end.
    pub start: usize,
    pub hints: Vec<Hint>,
}

/// One choice: the word it puts in, and what it does.
#[derive(Debug, Clone, PartialEq)]
pub struct Hint {
    pub word: String,
    pub about: &'static str,
}

/// Values a parameter takes: each value, and what it means.
type Values = &'static [(&'static str, &'static str)];

const SIZES: Values = &[
    ("empty", "0 bytes"),
    ("tiny", "up to 100 KB"),
    ("small", "100 KB to 1 MB"),
    ("medium", "1 to 100 MB"),
    ("large", "100 MB to 1 GB"),
    ("huge", "1 to 10 GB"),
    ("gigantic", "over 10 GB"),
];

const DATES: Values = &[
    ("today", "today"),
    ("yesterday", "yesterday"),
    ("thisweek", "this week"),
    ("lastweek", "last week"),
    ("thismonth", "this month"),
    ("lastmonth", "last month"),
    ("thisyear", "this year"),
    ("lastyear", "last year"),
    ("last7days", "the last 7 days (also hours, weeks, months)"),
];

const SORTS: Values = &[
    ("name", "by name, A to Z"),
    ("size", "largest first"),
    ("size-asc", "smallest first"),
    ("dm", "newest first"),
    ("dm-asc", "oldest first"),
    ("dc", "newest created first"),
];

const DUPES: Values = &[
    ("name", "same name"),
    ("size", "same size"),
    ("dm", "same date modified"),
    ("dc", "same date created"),
];

const NONE: Values = &[];

/// The parameters offered, in the order they're listed: what each does and the values it takes.
/// Aliases fsd also reads (`datemodified:`) aren't offered, but for Everything's names of
/// fsd's own (`ancestor:`, `parent-count:`); those Everything has and fsd refuses (`rc:`,
/// `childcount:`) aren't either. A name may be typed with hyphens or without (`no-case:`).
const PARAMS: &[(&str, &str, Values)] = &[
    ("ext:", "by extension: ext:pdf;docx", NONE),
    ("size:", "by size: size:>1mb, size:large", SIZES),
    ("dm:", "by date modified", DATES),
    ("dc:", "by date created", DATES),
    ("da:", "by date accessed", DATES),
    ("file:", "files only", NONE),
    ("folder:", "folders only", NONE),
    ("parent:", "in this folder, not its subfolders", NONE),
    ("under:", "in this folder or its subfolders", NONE),
    (
        "ancestor:",
        "in this folder or its subfolders, as Everything names it",
        NONE,
    ),
    ("path:", "match the whole path, not only the name", NONE),
    (
        "content:",
        "with these words inside (indexed text files)",
        NONE,
    ),
    ("case:", "match case", NONE),
    ("nocase:", "any case", NONE),
    ("ww:", "whole words", NONE),
    ("wfn:", "the whole file name", NONE),
    ("regex:", "a regular expression", NONE),
    ("fuzzy:", "letters in order, others between", NONE),
    ("startwith:", "names starting with", NONE),
    ("endwith:", "names ending with", NONE),
    ("len:", "name length: len:>40", NONE),
    ("depth:", "folders deep: depth:<3", NONE),
    (
        "parent-count:",
        "folders deep, as Everything names it",
        NONE,
    ),
    ("dupe:", "with duplicates", DUPES),
    ("sort:", "the order found", SORTS),
    ("count:", "at most this many", NONE),
    ("attrib:", "by attributes: attrib:h", NONE),
    ("child:", "folders holding this", NONE),
    ("archive:", "inside archives only", NONE),
    ("noarchive:", "not inside archives", NONE),
    ("archiveof:", "inside this archive", NONE),
    ("audio:", "audio files", NONE),
    ("video:", "videos", NONE),
    ("pic:", "pictures", NONE),
    ("doc:", "documents", NONE),
    ("zip:", "archives", NONE),
    ("exe:", "programs", NONE),
    ("source:", "source code", NONE),
    ("font:", "fonts", NONE),
];

/// Every parameter offered, in order, with what it does: for a list of them.
pub fn params() -> impl Iterator<Item = (&'static str, &'static str)> {
    PARAMS.iter().map(|(name, about, _)| (*name, *about))
}

/// What the last word of `text` can become, when it's part of a parameter's name (two letters
/// at least, so names being searched for aren't interrupted at once) or a parameter with part of
/// a value. None when nothing fits, or the word is already one.
pub fn complete(text: &str) -> Option<Completion> {
    let start = text
        .rfind(|c: char| c.is_whitespace() || matches!(c, '|' | '<' | '>' | '(' | ')'))
        .map_or(0, |i| {
            i + text[i..].chars().next().map_or(1, char::len_utf8)
        });
    // `!size:` is a word too: the choice keeps the !.
    let lead = text[start..].strip_prefix('!').map_or(0, |_| 1);
    let start = start + lead;
    let word = &text[start..];
    let lower = word.to_ascii_lowercase();
    let hints: Vec<Hint> = match lower.split_once(':') {
        Some((key, val)) => {
            let key = key.replace('-', "");
            let (name, _, values) = PARAMS
                .iter()
                .find(|(n, _, _)| n[..n.len() - 1].replace('-', "") == key)?;
            values
                .iter()
                .filter(|(v, _)| v.starts_with(val) && *v != val)
                .map(|(v, about)| Hint {
                    word: format!("{name}{v}"),
                    about,
                })
                .collect()
        }
        None if lower.chars().count() >= 2 => PARAMS
            .iter()
            .filter(|(n, _, _)| {
                n.starts_with(&lower) || n.replace('-', "").starts_with(&lower.replace('-', ""))
            })
            .map(|(n, about, _)| Hint {
                word: n.to_string(),
                about,
            })
            .collect(),
        None => vec![],
    };
    (!hints.is_empty()).then_some(Completion { start, hints })
}

/// `text` with its last word replaced by `hint`, as `complete` found it.
pub fn apply(text: &str, c: &Completion, hint: &Hint) -> String {
    format!("{}{}", &text[..c.start.min(text.len())], hint.word)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        complete(text).map_or(vec![], |c| c.hints.into_iter().map(|h| h.word).collect())
    }

    #[test]
    fn a_name_begun_offers_the_parameters() {
        assert_eq!(words("report si"), ["size:"]);
        assert_eq!(words("da"), ["da:"]);
        assert_eq!(
            words("d"),
            Vec::<String>::new(),
            "one letter is a name being typed"
        );
        assert_eq!(words("dupe"), ["dupe:"]);
        assert_eq!(words("report"), Vec::<String>::new());
        assert_eq!(words("ances"), ["ancestor:"]);
        assert_eq!(words("parent-c"), ["parent-count:"]);
        assert_eq!(words("parentc"), ["parent-count:"]);
        assert_eq!(words("no-ca"), ["nocase:"], "Everything's hyphens");
    }

    #[test]
    fn a_parameter_offers_its_values() {
        assert_eq!(
            words("size:"),
            SIZES
                .iter()
                .map(|s| format!("size:{}", s.0))
                .collect::<Vec<_>>()
        );
        assert_eq!(words("x DM:lastw"), ["dm:lastweek"]);
        assert_eq!(
            words("sort:size"),
            ["sort:size-asc"],
            "the one typed isn't offered"
        );
        assert_eq!(words("ext:"), Vec::<String>::new(), "no fixed values");
        assert_eq!(words("nope:x"), Vec::<String>::new());
    }

    #[test]
    fn the_choice_replaces_the_word_and_keeps_what_is_before_it() {
        for (text, want) in [
            ("photos dm:th", "photos dm:thisweek"),
            ("a|!si", "a|!size:"),
            ("<x siz", "<x size:"),
        ] {
            let c = complete(text).unwrap();
            assert_eq!(apply(text, &c, &c.hints[0]), want, "{text}");
        }
    }
}
