//! Find and replace across the chapters.
//!
//! Text is searched a run at a time: the text of a paragraph (or heading, list item…) across the
//! formatting inside it, so a phrase half in bold is still found. A replacement changes only the
//! characters matched, in the text they're written in; everything else keeps its bytes, entity
//! references included.

use super::*;

/// A chapter's matches listed with their text around them; past this, only counted.
const SNIPPETS_MAX: usize = 200;

/// Elements inside a run of text, which a phrase may cross. Any other tag (a paragraph, a line
/// break, a picture) ends the run.
const INLINE: &[&str] = &[
    "a", "abbr", "b", "bdi", "bdo", "big", "cite", "code", "data", "del", "dfn", "em", "font", "i",
    "ins", "kbd", "mark", "q", "s", "samp", "small", "span", "strike", "strong", "sub", "sup",
    "time", "tt", "u", "var",
];

/// The token that starts the block (not an inline element) the place `at` is in: a paragraph,
/// else what holds it, else the body.
pub(super) fn block_around(toks: &[Tok], at: usize) -> Option<usize> {
    let mut open: Vec<usize> = vec![];
    for (k, t) in toks.iter().enumerate().take_while(|(_, t)| t.start <= at) {
        match t.kind {
            Kind::Open => open.push(k),
            Kind::Close => {
                open.pop();
            }
            _ => {}
        }
    }
    let body = open.iter().position(|&k| toks[k].local() == "body")?;
    open[body..]
        .iter()
        .rev()
        .find(|&&k| !INLINE.contains(&toks[k].local()))
        .copied()
}

/// A text token in a run: where its decoded text starts in the run's, and for each place in that
/// text, where it is in the chapter (see `xml::decode_at`).
struct Piece {
    from: usize,
    at: Vec<Option<usize>>,
}

/// A run of text, decoded, and the tokens it's made of.
/// The edits that replace one match: (from, to, what goes there), bytes of the XHTML.
type Edits = Vec<(usize, usize, String)>;

struct Run {
    plain: String,
    pieces: Vec<Piece>,
}

impl Run {
    /// The edits that put `with` in place of `plain[a..b]`: the part of the match in its first
    /// token is replaced, the parts in the others removed. None when an end falls inside a
    /// character reference that isn't decoded, which is left alone.
    fn edits(&self, (a, b): (usize, usize), with: &str) -> Option<Vec<(usize, usize, String)>> {
        let mut out = vec![];
        for p in &self.pieces {
            let to = p.from + p.at.len() - 1;
            let (lo, hi) = (a.max(p.from), b.min(to));
            if lo < hi {
                let text = if out.is_empty() {
                    with.to_string()
                } else {
                    String::new()
                };
                out.push((p.at[lo - p.from]?, p.at[hi - p.from]?, text));
            }
        }
        Some(out)
    }

    /// The edit that puts `with` at `at` in `plain`: at the end of the token it ends, if it ends
    /// one (so words typed after a bold word are bold too), else in the token holding it.
    fn insert(&self, at: usize, with: &str) -> Option<Edits> {
        let p = self
            .pieces
            .iter()
            .find(|p| at >= p.from && at < p.from + p.at.len())?;
        let x = p.at[at - p.from]?;
        Some(vec![(x, x, with.to_string())])
    }
}

/// Where each place in `shown` (each byte offset, and its end) is in `plain`, the same words with
/// their spaces as written: `shown` has its spaces collapsed and trimmed where it hasn't been
/// typed in. None when the words aren't the same.
fn align(shown: &str, plain: &str) -> Option<Vec<usize>> {
    let u: Vec<(usize, char)> = shown.char_indices().collect();
    let r: Vec<(usize, char)> = plain.char_indices().collect();
    let raw = |j: usize| r.get(j).map_or(plain.len(), |c| c.0);
    let mut map = vec![0; shown.len() + 1];
    let (mut i, mut j) = (0, 0);
    // Spaces the words start with, as written, aren't shown.
    if u.first().is_none_or(|c| !c.1.is_whitespace()) {
        while r.get(j).is_some_and(|c| c.1.is_whitespace()) {
            j += 1;
        }
    }
    while i < u.len() {
        let (at, c) = u[i];
        if c.is_whitespace() {
            let i2 = (i..u.len())
                .find(|&k| !u[k].1.is_whitespace())
                .unwrap_or(u.len());
            let j2 = (j..r.len())
                .find(|&k| !r[k].1.is_whitespace())
                .unwrap_or(r.len());
            if j2 == j && j < r.len() {
                return None;
            }
            for k in 0..i2 - i {
                map[u[i + k].0] = raw(j + k.min(j2 - j));
            }
            // Spaces typed at the end: what's typed next goes after them, not after the
            // spaces as written that end the text (a line break before </p>).
            let j_end = if i2 == u.len() {
                j + (i2 - i).min(j2 - j)
            } else {
                j2
            };
            (i, j) = (i2, j_end);
            continue;
        }
        if r.get(j).is_none_or(|rc| rc.1 != c) {
            return None;
        }
        for k in 0..c.len_utf8() {
            map[at + k] = r[j].0 + k;
        }
        (i, j) = (i + 1, j + 1);
    }
    // What's left as written is spaces alone; the end is before them.
    if r[j..].iter().any(|c| !c.1.is_whitespace()) {
        return None;
    }
    map[shown.len()] = raw(j);
    Some(map)
}

/// Words with their spaces collapsed and trimmed, as the reading page shows them.
fn collapsed(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What changed from `old` to `new`: the bytes of `old` replaced, and what's in their place.
fn changed<'a>(old: &str, new: &'a str) -> (usize, usize, &'a str) {
    let pre = old
        .char_indices()
        .zip(new.chars())
        .find(|((_, a), b)| a != b)
        .map_or(old.len().min(new.len()), |((i, _), _)| i);
    let pre = (0..=pre)
        .rev()
        .find(|&i| old.is_char_boundary(i) && new.is_char_boundary(i))
        .unwrap_or(0);
    let mut suf = 0;
    for (a, b) in old[pre..].chars().rev().zip(new[pre..].chars().rev()) {
        if a != b {
            break;
        }
        suf += a.len_utf8();
    }
    (pre, old.len() - suf, &new[pre..new.len() - suf])
}

/// A regular expression's replacement for one match: `$1`, `${name}` and the rest as the regex
/// crate expands them, and the case changes other editors know: `\u` and `\l` make the next
/// letter a capital or small, `\U` and `\L` every letter after them until `\E`.
pub fn fill(c: &regex::Captures, with: &str) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum Case {
        As,
        Up,
        Down,
    }
    let mut out = String::new();
    let (mut all, mut next) = (Case::As, Case::As);
    let put = |part: &str, all: Case, next: &mut Case, out: &mut String| {
        let mut text = String::new();
        c.expand(part, &mut text);
        for ch in text.chars() {
            let case = if *next != Case::As { *next } else { all };
            match case {
                Case::Up => out.extend(ch.to_uppercase()),
                Case::Down => out.extend(ch.to_lowercase()),
                Case::As => out.push(ch),
            }
            if *next != Case::As && ch.is_alphabetic() {
                *next = Case::As;
            }
        }
    };
    let mut part = String::new();
    let mut chars = with.chars().peekable();
    while let Some(ch) = chars.next() {
        let mark = match (ch, chars.peek()) {
            ('\\', Some(&m @ ('u' | 'l' | 'U' | 'L' | 'E'))) => m,
            _ => {
                part.push(ch);
                continue;
            }
        };
        chars.next();
        put(&part, all, &mut next, &mut out);
        part.clear();
        match mark {
            'u' => next = Case::Up,
            'l' => next = Case::Down,
            'U' => all = Case::Up,
            'L' => all = Case::Down,
            _ => all = Case::As,
        }
    }
    put(&part, all, &mut next, &mut out);
    out
}

/// `with` in the case of `matched`: all capitals, all small letters, or a capital first (as the
/// text editor's Preserve case does).
fn keep_case(matched: &str, with: &str) -> String {
    let letters: Vec<char> = matched.chars().filter(|c| c.is_alphabetic()).collect();
    let Some(&first) = letters.first() else {
        return with.to_string();
    };
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        with.to_uppercase()
    } else if letters.iter().all(|c| c.is_lowercase()) {
        with.to_lowercase()
    } else if first.is_uppercase() {
        let mut cs = with.chars();
        cs.next()
            .map_or_else(String::new, |c| c.to_uppercase().chain(cs).collect())
    } else {
        with.to_string()
    }
}

/// Where `q` matches in `text`, one block of a chapter's words, as byte ranges: the same way
/// the search matches a run of text (`re` is `Book::regex(q)`).
pub fn match_ranges(q: &Query, re: Option<&regex::Regex>, text: &str) -> Vec<(usize, usize)> {
    match re {
        Some(re) => re
            .find_iter(text)
            .filter(|m| !m.is_empty())
            .map(|m| (m.start(), m.end()))
            .collect(),
        None => find_all(text, &q.find, q.match_case, q.whole_word),
    }
}

/// `text` with every match of `q` replaced, as Find replaces a chapter's words (`re` is
/// `Book::regex(q)`): for a name, such as an entry's in the contents.
pub fn replace_in(q: &Query, re: Option<&regex::Regex>, text: &str) -> String {
    if q.find.is_empty() {
        return text.to_string();
    }
    let found: Vec<((usize, usize), String)> = match re {
        Some(re) => re
            .captures_iter(text)
            .filter_map(|c| {
                let m = c.get(0).filter(|m| !m.is_empty())?;
                Some(((m.start(), m.end()), fill(&c, &q.replace)))
            })
            .collect(),
        None => find_all(text, &q.find, q.match_case, q.whole_word)
            .into_iter()
            .map(|m| (m, q.replace.clone()))
            .collect(),
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for ((a, b), with) in found {
        out.push_str(&text[at..a]);
        if q.preserve_case {
            out.push_str(&keep_case(&text[a..b], &with));
        } else {
            out.push_str(&with);
        }
        at = b;
    }
    out.push_str(&text[at..]);
    out
}

impl Found {
    /// The match numbered `n` over the whole book (from 0, in reading order): its chapter's
    /// place in `hits` and its number in that chapter.
    pub fn locate(&self, mut n: usize) -> Option<(usize, usize)> {
        for (i, h) in self.hits.iter().enumerate() {
            if n < h.count {
                return Some((i, n));
            }
            n -= h.count;
        }
        None
    }

    /// The number over the whole book of match `k` in the chapter at `path`.
    pub fn ordinal(&self, path: &str, k: usize) -> Option<usize> {
        let mut before = 0;
        for h in &self.hits {
            if h.path == path {
                return (k < h.count).then_some(before + k);
            }
            before += h.count;
        }
        None
    }

    /// The match after (`by` 1) or before (-1) number `n`, going round at the ends.
    pub fn step(&self, n: usize, by: isize) -> Option<usize> {
        (self.total > 0).then(|| (n as isize + by).rem_euclid(self.total as isize) as usize)
    }
}

impl Book {
    /// The runs of text inside <body>, outside <script> and <style>.
    fn runs(text: &str, toks: &[Tok]) -> Vec<Run> {
        let mut runs: Vec<Vec<(usize, usize)>> = vec![vec![]];
        let (mut in_body, mut skip) = (false, 0usize);
        for t in toks {
            let l = t.local();
            match t.kind {
                Kind::Open if l == "body" => in_body = true,
                Kind::Close if l == "body" => in_body = false,
                _ if !in_body => {}
                Kind::Open if l == "script" || l == "style" => skip += 1,
                Kind::Close if l == "script" || l == "style" => skip = skip.saturating_sub(1),
                _ if skip > 0 => {}
                Kind::Text => runs.last_mut().unwrap().push((t.start, t.end)),
                Kind::Open | Kind::Close | Kind::Empty if INLINE.contains(&l) => {}
                Kind::Comment | Kind::Pi => {}
                _ => runs.push(vec![]),
            }
        }
        runs.into_iter()
            .filter(|r| r.iter().any(|&(s, e)| !text[s..e].trim().is_empty()))
            .map(|r| {
                let mut run = Run {
                    plain: String::new(),
                    pieces: vec![],
                };
                for (s, e) in r {
                    let (plain, at) = xml::decode_at(text, s, e);
                    run.pieces.push(Piece {
                        from: run.plain.len(),
                        at,
                    });
                    run.plain.push_str(&plain);
                }
                run
            })
            .collect()
    }

    /// The words of the chapter at `path`, a line for each paragraph, heading and the like.
    pub fn plain_text(&self, path: &str) -> Result<String> {
        let text = self.text(path)?;
        let toks = xml::tokenize(&text)?;
        Self::body_range(&toks, path)?;
        Ok(Self::runs(&text, &toks)
            .iter()
            .map(|r| collapsed(&r.plain))
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n"))
    }

    /// The matches of `q` in a chapter, each with the edits that would replace it (with a
    /// regular expression, `$1` in the replacement is what its first group matched).
    fn matches(
        text: &str,
        toks: &[Tok],
        q: &Query,
        re: Option<&regex::Regex>,
    ) -> Vec<(Snippet, Edits)> {
        let mut out = vec![];
        for run in Self::runs(text, toks) {
            let found: Vec<((usize, usize), String)> = match re {
                Some(re) => re
                    .captures_iter(&run.plain)
                    .filter_map(|c| {
                        let m = c.get(0).filter(|m| !m.is_empty())?;
                        Some(((m.start(), m.end()), fill(&c, &q.replace)))
                    })
                    .collect(),
                None => find_all(&run.plain, &q.find, q.match_case, q.whole_word)
                    .into_iter()
                    .map(|m| (m, q.replace.clone()))
                    .collect(),
            };
            for (m, with) in found {
                let with = if q.preserve_case {
                    keep_case(&run.plain[m.0..m.1], &with)
                } else {
                    with
                };
                if let Some(edits) = run.edits(m, &xml::escape_text(&with)) {
                    out.push((snippet(&run.plain, m), edits));
                }
            }
        }
        out
    }

    /// The regular expression `q` asks for, if it asks for one.
    pub fn regex(q: &Query) -> Result<Option<regex::Regex>> {
        if !q.regex {
            return Ok(None);
        }
        let pattern = if q.whole_word {
            format!(r"\b(?:{})\b", q.find)
        } else {
            q.find.clone()
        };
        regex::RegexBuilder::new(&pattern)
            .case_insensitive(!q.match_case)
            .build()
            .map(Some)
            .map_err(|e| {
                format!(
                    "That regular expression doesn't work: {}",
                    e.to_string().lines().last().unwrap_or("").trim()
                )
            })
    }

    pub fn find(&self, q: &Query) -> Result<Found> {
        // Nothing to look for needs no chapters (and no readable package).
        if q.find.trim().is_empty() {
            return Ok(Found::default());
        }
        // A bad pattern is reported before the package is read, as `find_in` would.
        Self::regex(q)?;
        let chapters = self.chapters()?;
        Self::find_in(
            chapters.into_iter().map(|ch| {
                let text = self.text(&ch.path).ok();
                (ch, text)
            }),
            q,
        )
    }

    /// `find` over chapters whose text (None: it can't be read) was taken from the book already,
    /// so the search can run where the book isn't.
    pub fn find_in<S: AsRef<str>>(
        chapters: impl IntoIterator<Item = (ChapterRef, Option<S>)>,
        q: &Query,
    ) -> Result<Found> {
        let mut found = Found::default();
        if q.find.trim().is_empty() {
            return Ok(found);
        }
        let re = Self::regex(q)?;
        for (ch, text) in chapters {
            let text = text.as_ref().map(|t| t.as_ref());
            let Some((text, toks)) = text.and_then(|t| xml::tokenize(t).ok().map(|k| (t, k)))
            else {
                found.skipped.push(ch.label);
                continue;
            };
            let ms = Self::matches(text, &toks, q, re.as_ref());
            if !ms.is_empty() {
                found.total += ms.len();
                let snippets = ms.into_iter().map(|m| m.0).collect::<Vec<_>>();
                found.hits.push(Hit {
                    path: ch.path,
                    label: ch.label,
                    count: snippets.len(),
                    snippets: snippets.into_iter().take(SNIPPETS_MAX).collect(),
                });
            }
        }
        Ok(found)
    }

    /// Replaces the first match in the chapter at `path` that starts at or after byte `from` of
    /// its XHTML. Returns where the replacement ends (where to go on from), or None when no match
    /// is left there.
    pub fn replace_one(&mut self, q: &Query, path: &str, from: usize) -> Result<Option<usize>> {
        if q.find.trim().is_empty() {
            return Ok(None);
        }
        let re = Self::regex(q)?;
        let text = self.text(path)?;
        let toks = xml::tokenize(&text)?;
        let Some((_, edits)) = Self::matches(&text, &toks, q, re.as_ref())
            .into_iter()
            .find(|(_, e)| e.first().is_some_and(|e| e.0 >= from))
        else {
            return Ok(None);
        };
        let end = edits[0].0 + edits[0].2.len();
        let new = xml::splice(&text, edits);
        self.set_file(path, new.into_bytes());
        Ok(Some(end))
    }

    /// Replaces match number `k` (from 0, in the order `find` lists them) in the chapter at
    /// `path`. False when the chapter has no such match (it changed since it was found).
    pub fn replace_nth(&mut self, q: &Query, path: &str, k: usize) -> Result<bool> {
        if q.find.trim().is_empty() {
            return Ok(false);
        }
        let re = Self::regex(q)?;
        let text = self.text(path)?;
        let toks = xml::tokenize(&text)?;
        let Some((_, edits)) = Self::matches(&text, &toks, q, re.as_ref())
            .into_iter()
            .nth(k)
        else {
            return Ok(false);
        };
        let new = xml::splice(&text, edits);
        self.set_file(path, new.into_bytes());
        Ok(true)
    }

    /// Where each match of `q` is in a chapter's XHTML `text`, as byte ranges, numbered as
    /// `find` lists them (a match across formatting takes in the tags inside it).
    pub fn match_places(q: &Query, text: &str) -> Result<Vec<(usize, usize)>> {
        if q.find.trim().is_empty() {
            return Ok(vec![]);
        }
        let re = Self::regex(q)?;
        let toks = xml::tokenize(text)?;
        Ok(Self::matches(text, &toks, q, re.as_ref())
            .into_iter()
            .filter_map(|(_, e)| Some((e.first()?.0, e.last()?.1)))
            .collect())
    }

    /// Where the block that shows `words`, the `nth` of `of`, has its first words in the XHTML,
    /// and whether it's the chapter's first; as `edit_words` finds it.
    pub(super) fn words_at(
        text: &str,
        toks: &[Tok],
        words: &str,
        (nth, of): (usize, usize),
    ) -> Option<(usize, bool)> {
        let want = collapsed(words);
        let same: Vec<(usize, Run)> = Self::runs(text, toks)
            .into_iter()
            .enumerate()
            .filter(|(_, r)| collapsed(&r.plain) == want)
            .collect();
        if same.len() != of {
            return None;
        }
        let (n, run) = same.get(nth)?;
        let word = run.plain.find(|c: char| !c.is_whitespace())?;
        let piece = run.pieces.iter().rev().find(|p| p.from <= word)?;
        Some(((*piece.at.get(word - piece.from)?)?, *n == 0))
    }

    /// Puts `new` in place of a paragraph's words (or a heading's…) in the chapter at `path`, as
    /// they were typed on the reading page: the block that showed `old`, the `nth` (from 0) of
    /// the `of` the page shows with those words. Only what changed is spliced in, into the text
    /// it's written in, so the markup around and inside the words keeps its bytes. When the
    /// chapter's text doesn't have `of` such blocks, which one is meant isn't known, and nothing
    /// changes.
    pub fn edit_words(
        &mut self,
        path: &str,
        old: &str,
        (nth, of): (usize, usize),
        new: &str,
    ) -> Result<()> {
        let text = self.text(path)?;
        let toks = xml::tokenize(&text)?;
        let want = collapsed(old);
        let not_here = || {
            format!(
                "These words couldn't be found as they're written in {path} (markup inside them \
                 splits them up). Change them in Raw content."
            )
        };
        let mut same: Vec<Run> = Self::runs(&text, &toks)
            .into_iter()
            .filter(|r| collapsed(&r.plain) == want)
            .collect();
        if same.len() != of || nth >= of {
            return Err(not_here());
        }
        let run = same.swap_remove(nth);
        let map = align(old, &run.plain).ok_or_else(not_here)?;
        let (a, b, with) = changed(old, new);
        let (ra, rb) = (map[a], map[b]);
        let with = xml::escape_text(&with.replace(['\n', '\r'], " "));
        if ra == rb && with.is_empty() {
            return Ok(());
        }
        let edits = if ra < rb {
            run.edits((ra, rb), &with)
        } else {
            run.insert(ra, &with)
        }
        .ok_or_else(|| {
            "That place is inside a character written as a code (&…;). Change it in Raw content."
                .to_string()
        })?;
        let new = xml::splice(&text, edits);
        xml::check(&new)?;
        self.set_file(path, new.into_bytes());
        Ok(())
    }

    /// Replaces every match in chapter text (never in markup). Returns how many were replaced.
    pub fn replace_all(&mut self, q: &Query) -> Result<usize> {
        self.replace_all_but(q, &[])
    }

    /// `replace_all`, leaving the matches in `keep` as they are: (a chapter's path, the match's
    /// number there, from 0, as `find` lists them).
    pub fn replace_all_but(&mut self, q: &Query, keep: &[(String, usize)]) -> Result<usize> {
        self.replace_where(q, |path, k| !keep.iter().any(|(p, j)| p == path && *j == k))
    }

    /// `replace_all` in the chapter at `path` alone.
    pub fn replace_in_chapter(&mut self, q: &Query, path: &str) -> Result<usize> {
        self.replace_where(q, |p, _| p == path)
    }

    /// Replaces the matches `pick` says to, by their chapter's path and number in it.
    fn replace_where(&mut self, q: &Query, pick: impl Fn(&str, usize) -> bool) -> Result<usize> {
        if q.find.trim().is_empty() {
            return Ok(0);
        }
        let re = Self::regex(q)?;
        let mut total = 0;
        for ch in self.chapters()? {
            let Ok(text) = self.text(&ch.path) else {
                continue;
            };
            let Ok(toks) = xml::tokenize(&text) else {
                continue;
            };
            let ms: Vec<_> = Self::matches(&text, &toks, q, re.as_ref())
                .into_iter()
                .enumerate()
                .filter(|(k, _)| pick(&ch.path, *k))
                .map(|(_, m)| m)
                .collect();
            if !ms.is_empty() {
                total += ms.len();
                let new = xml::splice(&text, ms.into_iter().flat_map(|m| m.1).collect());
                self.set_file(&ch.path, new.into_bytes());
            }
        }
        Ok(total)
    }
}

#[cfg(test)]
mod found_tests {
    use super::*;

    fn hit(path: &str, count: usize) -> Hit {
        Hit {
            path: path.into(),
            label: path.into(),
            count,
            snippets: vec![],
        }
    }

    #[test]
    fn matches_are_numbered_across_chapters() {
        let f = Found {
            total: 5,
            hits: vec![hit("a", 2), hit("b", 3)],
            skipped: vec![],
        };
        assert_eq!(f.locate(0), Some((0, 0)));
        assert_eq!(f.locate(1), Some((0, 1)));
        assert_eq!(f.locate(2), Some((1, 0)));
        assert_eq!(f.locate(4), Some((1, 2)));
        assert_eq!(f.locate(5), None);
        assert_eq!(f.ordinal("b", 1), Some(3));
        assert_eq!(f.ordinal("b", 3), None);
        assert_eq!(f.ordinal("c", 0), None);
        // Stepping goes round: after the last is the first.
        assert_eq!(f.step(4, 1), Some(0));
        assert_eq!(f.step(0, -1), Some(4));
        assert_eq!(f.step(1, 1), Some(2));
        assert_eq!(Found::default().step(0, 1), None);
    }

    #[test]
    fn a_block_is_matched_like_a_run() {
        let q = |find: &str, case: bool, word: bool, regex: bool| Query {
            find: find.into(),
            replace: String::new(),
            match_case: case,
            whole_word: word,
            regex,
            preserve_case: false,
        };
        let text = "Cat catalog cat";
        let plain = q("cat", false, true, false);
        assert_eq!(match_ranges(&plain, None, text), vec![(0, 3), (12, 15)]);
        let case = q("cat", true, false, false);
        assert_eq!(match_ranges(&case, None, text), vec![(4, 7), (12, 15)]);
        let rx = q("c.t", false, true, true);
        let re = Book::regex(&rx).unwrap();
        assert_eq!(match_ranges(&rx, re.as_ref(), text), vec![(0, 3), (12, 15)]);
    }
}
