//! A chapter's name in another case: Title Case or UPPERCASE.

/// Words kept lower case inside a title: articles, short conjunctions and prepositions.
const SMALL: &[&str] = &[
    "a", "an", "and", "as", "at", "but", "by", "en", "for", "if", "in", "nor", "of", "on", "or",
    "per", "the", "to", "up", "via", "vs",
];

/// `name` in UPPERCASE.
pub fn upper(name: &str) -> String {
    name.to_uppercase()
}

/// `name` in Title Case: each word capitalised and the rest of it lower case, but for small words
/// ("of", "the") inside it, and Roman numerals ("Chapter IV"), which stay as capitals. A word after
/// a colon or dash, and the first and last, are capitalised whatever they are. Parts of a
/// hyphenated word are capitalised each ("Self-Made"); an apostrophe doesn't start a word
/// ("Don't").
pub fn title(name: &str) -> String {
    // Words with the text between them, which is kept as it is.
    let mut parts: Vec<(bool, String)> = Vec::new();
    for c in name.chars() {
        let word = c.is_alphanumeric() || c == '\'' || c == '’';
        match parts.last_mut() {
            Some((w, s)) if *w == word => s.push(c),
            _ => parts.push((word, c.to_string())),
        }
    }
    let words: Vec<usize> = (0..parts.len()).filter(|&i| parts[i].0).collect();
    let (first, last) = (words.first().copied(), words.last().copied());
    let mut out = String::with_capacity(name.len());
    for (i, (is_word, s)) in parts.iter().enumerate() {
        if !is_word {
            out.push_str(s);
            continue;
        }
        let lower = s.to_lowercase();
        // After a colon, a dash (" - " too) or a full stop a new phrase starts; a hyphen with no
        // spaces joins a word's parts.
        let between = if i > 0 { parts[i - 1].1.as_str() } else { "" };
        let hyphen_part = between == "-";
        let phrase_start = !hyphen_part
            && between
                .trim_end()
                .ends_with([':', '—', '–', '-', '.', '?', '!']);
        if roman(s) {
            out.push_str(&s.to_uppercase());
        } else if SMALL.contains(&lower.as_str())
            && Some(i) != first
            && Some(i) != last
            && !phrase_start
            && !hyphen_part
        {
            out.push_str(&lower);
        } else {
            out.push_str(&capitalised(&lower));
        }
    }
    out
}

fn capitalised(word: &str) -> String {
    let mut c = word.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Whether `word` is a Roman numeral written in capitals (II, IV, XLII): such a word in a chapter's
/// name is a number. "I" alone is the pronoun, a capital either way.
fn roman(word: &str) -> bool {
    if word.len() < 2 || !word.chars().all(|c| "IVXLCDM".contains(c)) {
        return false;
    }
    // Each place (thousands, hundreds, tens, units) in its allowed forms, in order.
    let places: [&[&str]; 4] = [
        &["MMM", "MM", "M"],
        &["CM", "DCCC", "DCC", "DC", "D", "CD", "CCC", "CC", "C"],
        &["XC", "LXXX", "LXX", "LX", "L", "XL", "XXX", "XX", "X"],
        &["IX", "VIII", "VII", "VI", "V", "IV", "III", "II", "I"],
    ];
    let mut rest = word;
    for forms in places {
        if let Some(f) = forms.iter().find(|f| rest.starts_with(**f)) {
            rest = &rest[f.len()..];
        }
    }
    rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_case_reads_as_a_title() {
        assert_eq!(
            title("CHAPTER ONE: THE BEGINNING"),
            "Chapter One: The Beginning"
        );
        assert_eq!(title("the lord of the rings"), "The Lord of the Rings");
        assert_eq!(title("what it was made of"), "What It Was Made Of");
        assert_eq!(title("CHAPTER IV - A NEW HOPE"), "Chapter IV - A New Hope");
        assert_eq!(title("chapter xii"), "Chapter Xii");
        assert_eq!(title("PART II. THE RETURN"), "Part II. The Return");
        assert_eq!(title("a self-made man"), "A Self-Made Man");
        assert_eq!(title("DON’T LOOK BACK"), "Don’t Look Back");
        assert_eq!(title("  1. into the woods  "), "  1. Into the Woods  ");
        assert_eq!(title("ÉTÉ À PARIS"), "Été À Paris");
        assert_eq!(title("i did it"), "I Did It");
        assert_eq!(title(""), "");
    }

    #[test]
    fn uppercase_is_all_capitals() {
        assert_eq!(
            upper("Chapter One: the Beginning"),
            "CHAPTER ONE: THE BEGINNING"
        );
        assert_eq!(upper("straße"), "STRASSE");
    }

    #[test]
    fn roman_numerals_are_told_from_words() {
        for n in ["II", "IV", "IX", "XII", "XLII", "MCMXC", "CIV"] {
            assert!(roman(n), "{n}");
        }
        for w in ["I", "DID", "CIVIL", "MILD", "IIII", "VV", "Iv"] {
            assert!(!roman(w), "{w}");
        }
    }
}
