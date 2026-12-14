use std::borrow::Cow;

use super::state::{EntryRef, IndexState, NO_PARENT};
use super::{CmpOp, Condition, DupeKind, MetaFilters, RecordView};
use crate::store::parent_text;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// What a name dupe compares, borrowed so grouping millions of entries
/// allocates nothing per entry.
pub(super) fn dupe_text<'a>(e: &EntryRef<'a>, kind: DupeKind) -> &'a str {
    let name = e.name_str();
    match kind {
        DupeKind::NamePart => e
            .ext_str()
            .and_then(|x| name.strip_suffix(x)?.strip_suffix('.'))
            .unwrap_or(name),
        _ => name,
    }
}

/// What a numeric dupe compares, ordered as a sort on that
/// column. An `i64`, not a wider type: the sort buffer holds one per entry,
/// and an `i128` key made each slot 48 bytes, 1.4 GB at peak for 10M.
pub(super) fn dupe_number(e: &EntryRef<'_>, kind: DupeKind) -> i64 {
    match kind {
        DupeKind::Size => i64::try_from(e.size_bytes()).unwrap_or(i64::MAX),
        DupeKind::DateCreated => e.ctime(),
        DupeKind::Attrib => i64::from(e.attrib_bitmask()),
        _ => e.mtime(),
    }
}

pub(super) fn meta_filter_matches<R: RecordView + ?Sized>(r: &R, f: &MetaFilters) -> bool {
    if let Some(min) = f.min_size {
        if r.size_bytes() < min {
            return false;
        }
    }
    if let Some(max) = f.max_size {
        if r.size_bytes() > max {
            return false;
        }
    }
    if let Some(after) = f.after {
        if r.mtime() < after {
            return false;
        }
    }
    if let Some(before) = f.before {
        if r.mtime() > before {
            return false;
        }
    }
    if let Some(is_dir) = f.is_dir {
        if r.is_dir() != is_dir {
            return false;
        }
    }
    if let Some(exts) = &f.extensions {
        if !exts.is_empty() && !r.extension().is_some_and(|e| exts.iter().any(|x| x == e)) {
            return false;
        }
    }
    if let Some(prefix) = &f.path_prefix {
        if !r.path_is_under(prefix) {
            return false;
        }
    }
    true
}

/// Byte length of the UTF-8 character that starts with `lead`.
fn utf8_len(lead: u8) -> usize {
    match lead {
        0x00..=0x7F => 1,
        0x80..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

/// Wildcard match without recursion or allocation; backtracks only to the
/// latest `many`, so a pattern with several of them stays O(text * pattern).
/// `one` matches a whole UTF-8 character.
fn wild_match(text: &[u8], pattern: &[u8], many: u8, one: u8, fold_case: bool) -> bool {
    let same = |a: u8, b: u8| a == b || (fold_case && a.eq_ignore_ascii_case(&b));
    let (mut t, mut p) = (0, 0);
    let mut retry = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(&c) if c == many => {
                p += 1;
                retry = Some((p, t));
            }
            // A retry can resume inside a character; `one` must not start there.
            Some(&c) if c == one && (text[t] & 0xC0) != 0x80 => {
                p += 1;
                t = (t + utf8_len(text[t])).min(text.len());
            }
            Some(&c) if c != one && same(c, text[t]) => {
                p += 1;
                t += 1;
            }
            _ => {
                let Some((after_many, start)) = retry else {
                    return false;
                };
                p = after_many;
                t = start + 1;
                retry = Some((after_many, t));
            }
        }
    }
    pattern[p..].iter().all(|&c| c == many)
}

fn contains_ignore_case(text: &[u8], needle: &[u8]) -> bool {
    let Some(last) = text.len().checked_sub(needle.len()) else {
        return false;
    };
    let Some(&first) = needle.first() else {
        return true;
    };
    let (lower, upper) = (first.to_ascii_lowercase(), first.to_ascii_uppercase());
    memchr::memchr2_iter(lower, upper, &text[..=last])
        .any(|i| text[i..i + needle.len()].eq_ignore_ascii_case(needle))
}

fn starts_with_ignore_case(text: &[u8], literal: &[u8]) -> bool {
    text.get(..literal.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(literal))
}

/// Stand-ins for unescaped `%` and `_`, which can then sit beside literal
/// ones. Neither byte occurs in UTF-8.
const TOKEN_ANY_RUN: u8 = 0xFF;
const TOKEN_ANY_BYTE: u8 = 0xFE;

/// Resolves `\` escapes, returning the bytes and their wildcard bytes.
fn like_tokens(pattern: &str) -> (Cow<'_, [u8]>, u8, u8) {
    if !pattern.contains('\\') {
        return (Cow::Borrowed(pattern.as_bytes()), b'%', b'_');
    }
    let mut tokens = Vec::with_capacity(pattern.len());
    let mut bytes = pattern.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'\\' => tokens.push(bytes.next().unwrap_or(b'\\')),
            b'%' => tokens.push(TOKEN_ANY_RUN),
            b'_' => tokens.push(TOKEN_ANY_BYTE),
            other => tokens.push(other),
        }
    }
    (Cow::Owned(tokens), TOKEN_ANY_RUN, TOKEN_ANY_BYTE)
}

fn sub_cow<'a>(c: &Cow<'a, [u8]>, range: std::ops::Range<usize>) -> Cow<'a, [u8]> {
    match c {
        Cow::Borrowed(b) => Cow::Borrowed(&b[range]),
        Cow::Owned(v) => Cow::Owned(v[range].to_vec()),
    }
}

/// A `LIKE` pattern (`\` escapes), classified once per query rather
/// than per entry. Case-insensitive for ASCII; `%` = any sequence, `_` = any
/// character, and `\` makes the next character literal.
pub(super) enum Like<'a> {
    Prefix(Cow<'a, [u8]>),
    Contains(Cow<'a, [u8]>),
    General {
        pattern: Cow<'a, [u8]>,
        many: u8,
        one: u8,
    },
}

impl<'a> Like<'a> {
    pub(super) fn new(pattern: &'a str) -> Self {
        let (tokens, many, one) = like_tokens(pattern);
        let literal = |b: &[u8]| !b.is_empty() && !b.iter().any(|&c| c == many || c == one);
        let len = tokens.len();
        if len >= 3 && tokens[0] == many && tokens[len - 1] == many && literal(&tokens[1..len - 1])
        {
            return Self::Contains(sub_cow(&tokens, 1..len - 1));
        }
        if len >= 2 && tokens[len - 1] == many && literal(&tokens[..len - 1]) {
            return Self::Prefix(sub_cow(&tokens, 0..len - 1));
        }
        Self::General {
            pattern: tokens,
            many,
            one,
        }
    }

    pub(super) fn matches(&self, text: &str) -> bool {
        let text = text.as_bytes();
        match self {
            Self::Prefix(literal) => starts_with_ignore_case(text, literal),
            Self::Contains(needle) => contains_ignore_case(text, needle),
            Self::General { pattern, many, one } => wild_match(text, pattern, *many, *one, true),
        }
    }
}

/// Which fast path a `GLOB` pattern qualifies for.
enum GlobShape<'a> {
    Prefix(&'a str),
    Suffix(&'a str),
    Contains(&'a str),
    General(&'a str),
}

impl<'a> GlobShape<'a> {
    fn of(pattern: &'a str) -> Self {
        let literal = |s: &str| !s.is_empty() && !s.contains(['*', '?']);
        match (pattern.strip_prefix('*'), pattern.strip_suffix('*')) {
            (Some(rest), Some(_)) if rest.ends_with('*') && literal(&rest[..rest.len() - 1]) => {
                Self::Contains(&rest[..rest.len() - 1])
            }
            (Some(rest), None) if literal(rest) => Self::Suffix(rest),
            (None, Some(rest)) if literal(rest) => Self::Prefix(rest),
            _ => Self::General(pattern),
        }
    }
}

/// A `GLOB` pattern, classified once per query rather than per entry.
/// Case-sensitive; `*` = any sequence, `?` = any character.
pub(super) enum Glob<'a> {
    Prefix(&'a [u8]),
    Suffix(&'a [u8]),
    /// Boxed: a `Finder` is ~288 bytes, and every compiled condition would pay for it.
    Contains(Box<memchr::memmem::Finder<'a>>),
    General(&'a [u8]),
}

impl<'a> Glob<'a> {
    pub(super) fn new(pattern: &'a str) -> Self {
        match GlobShape::of(pattern) {
            GlobShape::Prefix(s) => Self::Prefix(s.as_bytes()),
            GlobShape::Suffix(s) => Self::Suffix(s.as_bytes()),
            GlobShape::Contains(s) => Self::Contains(Box::new(memchr::memmem::Finder::new(s))),
            GlobShape::General(s) => Self::General(s.as_bytes()),
        }
    }

    pub(super) fn matches(&self, text: &str) -> bool {
        let text = text.as_bytes();
        match self {
            Self::Prefix(literal) => text.starts_with(literal),
            Self::Suffix(literal) => text.ends_with(literal),
            Self::Contains(finder) => finder.find(text).is_some(),
            Self::General(pattern) => wild_match(text, pattern, b'*', b'?', false),
        }
    }
}

/// [`Glob`] ignoring ASCII case.
pub(super) struct GlobNoCase<'a>(GlobShape<'a>);

impl<'a> GlobNoCase<'a> {
    pub(super) fn new(pattern: &'a str) -> Self {
        Self(GlobShape::of(pattern))
    }

    pub(super) fn matches(&self, text: &str) -> bool {
        let text = text.as_bytes();
        match self.0 {
            GlobShape::Prefix(literal) => starts_with_ignore_case(text, literal.as_bytes()),
            GlobShape::Suffix(literal) => text
                .len()
                .checked_sub(literal.len())
                .is_some_and(|start| text[start..].eq_ignore_ascii_case(literal.as_bytes())),
            GlobShape::Contains(literal) => contains_ignore_case(text, literal.as_bytes()),
            GlobShape::General(pattern) => wild_match(text, pattern.as_bytes(), b'*', b'?', true),
        }
    }
}

/// `LIKE` for a single comparison.
pub(super) fn like_match(text: &str, pattern: &str) -> bool {
    Like::new(pattern).matches(text)
}

/// `GLOB` for a single comparison.
pub(super) fn glob_match(text: &str, pattern: &str) -> bool {
    Glob::new(pattern).matches(text)
}

/// `GLOB` ignoring ASCII case, for a single comparison.
pub(super) fn glob_nocase_match(text: &str, pattern: &str) -> bool {
    GlobNoCase::new(pattern).matches(text)
}

/// The literal runs of a wildcard pattern.
fn split(pattern: &[u8], many: u8, one: u8) -> Vec<&[u8]> {
    pattern
        .split(|&b| b == many || b == one)
        .filter(|run| !run.is_empty())
        .collect()
}

/// A query's conditions with their text patterns prepared, for scans that
/// test every entry. Anything else defers to [`Condition::matches`].
pub(super) enum Compiled<'a> {
    NameLike(Like<'a>),
    NameGlob(Glob<'a>),
    NameGlobNoCase(GlobNoCase<'a>),
    /// The `usize` is this condition's slot in [`PathMemo::verdicts`].
    PathLike(Like<'a>, usize),
    Under(&'a str),
    ParentIs(&'a str),
    Depth(CmpOp, usize),
    /// `ExtIn` as extension numbers: the entry's number is compared, and a
    /// list of extensions no entry has is empty, so nothing can match.
    ExtIds(Vec<u32>),
    Or(Vec<Vec<Compiled<'a>>>),
    Not(Vec<Compiled<'a>>),
    Other(&'a Condition),
}

pub(super) fn compile<'a>(conds: &'a [Condition], state: &IndexState) -> Vec<Compiled<'a>> {
    compile_with(conds, state, &mut 0)
}

/// No entry can meet all of `conds`: one asks for extensions no entry has.
/// A query for one (`ext:zzq`) took a whole scan, 6 ms at 2M entries.
pub(super) fn never(conds: &[Compiled<'_>]) -> bool {
    conds
        .iter()
        .any(|c| matches!(c, Compiled::ExtIds(ids) if ids.is_empty()))
}

fn compile_with<'a>(
    conds: &'a [Condition],
    state: &IndexState,
    slots: &mut usize,
) -> Vec<Compiled<'a>> {
    conds
        .iter()
        .map(|c| match c {
            Condition::NameLike(p) => Compiled::NameLike(Like::new(p)),
            Condition::NameGlob(p) => Compiled::NameGlob(Glob::new(p)),
            Condition::NameGlobNoCase(p) => Compiled::NameGlobNoCase(GlobNoCase::new(p)),
            Condition::PathLike(p) => {
                *slots += 1;
                Compiled::PathLike(Like::new(p), *slots - 1)
            }
            Condition::ParentPath(dir) => Compiled::Under(dir),
            Condition::ParentIs(dir) => Compiled::ParentIs(dir),
            Condition::DepthOp(op, d) => Compiled::Depth(*op, *d),
            Condition::ExtIn(exts) => {
                Compiled::ExtIds(exts.iter().filter_map(|x| state.ext_id(x)).collect())
            }
            Condition::Or(branches) => Compiled::Or(
                branches
                    .iter()
                    .map(|b| compile_with(b, state, slots))
                    .collect(),
            ),
            Condition::Not(inner) => Compiled::Not(compile_with(inner, state, slots)),
            other => Compiled::Other(other),
        })
        .collect()
}

impl Compiled<'_> {
    /// Literal byte runs a name must contain, case folded or not, for this
    /// condition to match; empty for conditions that do not look at the
    /// name. Must agree with `matches`: a run listed here that a matching
    /// name lacks would make the name filters skip that name.
    pub(super) fn name_literals(&self) -> Vec<&[u8]> {
        match self {
            Self::NameLike(Like::Prefix(l) | Like::Contains(l)) => vec![l.as_ref()],
            Self::NameLike(Like::General { pattern, many, one }) => split(pattern, *many, *one),
            Self::NameGlob(Glob::Prefix(l) | Glob::Suffix(l)) => vec![*l],
            Self::NameGlob(Glob::Contains(finder)) => vec![finder.needle()],
            Self::NameGlob(Glob::General(p)) => split(p, b'*', b'?'),
            Self::NameGlobNoCase(GlobNoCase(shape)) => match shape {
                GlobShape::Prefix(l) | GlobShape::Suffix(l) | GlobShape::Contains(l) => {
                    vec![l.as_bytes()]
                }
                GlobShape::General(p) => split(p.as_bytes(), b'*', b'?'),
            },
            _ => Vec::new(),
        }
    }
}

impl Compiled<'_> {
    pub(super) fn matches(&self, e: &EntryRef<'_>, memo: &mut PathMemo) -> bool {
        match self {
            Self::NameLike(like) => like.matches(e.name_str()),
            Self::NameGlob(glob) => glob.matches(e.name_str()),
            Self::NameGlobNoCase(glob) => glob.matches(e.name_str()),
            Self::PathLike(like, slot) => memo.path_matches(e, like, *slot),
            Self::Under(dir) => memo.under(e, dir),
            Self::ParentIs(dir) => memo.parent_is(e, dir),
            Self::Depth(op, d) => cmp_op_usize(*op, memo.depth(e), *d),
            Self::ExtIds(ids) => e.ext_id().is_some_and(|x| ids.contains(&x)),
            Self::Or(branches) => branches
                .iter()
                .any(|b| b.iter().all(|c| c.matches(e, memo))),
            Self::Not(conds) => !conds.iter().all(|c| c.matches(e, memo)),
            Self::Other(condition) => condition.matches(e),
        }
    }
}

/// The directory most recently seen by one scan worker, with what is already
/// known about its path. Siblings are nearly always adjacent, so each
/// directory's path is built and tested once and its files inherit the
/// answer. The first full-path walk per entry was the bulk of a `path:` scan.
/// `parent:` and `depth:` use it too: walking each entry's parent chain
/// cost 200-470 ms and 140-150 ms over the 1.4M entries of a volume, where
/// every path shares the prefix and none is rejected early.
pub(super) struct PathMemo {
    parent: u32,
    path: String,
    parent_len: usize,
    /// Separators in the parent's path.
    parent_depth: usize,
    verdicts: Vec<Option<bool>>,
    /// `ParentIs`: the last parent entry tested, and whether its path matched.
    /// Kept apart from `parent` because this answer needs no path built.
    tested_parent: u32,
    parent_matches: bool,
    /// Per `PathLike` slot: what is known of folders already seen.
    folders: Vec<Folders>,
    /// The last folder `path_contains` asked about and its slot: siblings
    /// are adjacent.
    last_folder: (u32, usize),
    last_known: Known,
    chain: Vec<u32>,
    joined: Vec<u8>,
}

fn separators(s: &str) -> usize {
    s.bytes().filter(|&b| b == b'/' || b == b'\\').count()
}

impl PathMemo {
    pub(super) fn new() -> Self {
        Self {
            parent: NO_PARENT,
            path: String::new(),
            parent_len: 0,
            parent_depth: 0,
            verdicts: Vec::new(),
            tested_parent: NO_PARENT,
            parent_matches: false,
            folders: Vec::new(),
            last_folder: (NO_PARENT, 0),
            last_known: Known::default(),
            chain: Vec::new(),
            joined: Vec::new(),
        }
    }

    /// Makes `parent` the current directory; false for an entry without one.
    fn enter(&mut self, e: &EntryRef<'_>) -> bool {
        let parent = e.parent_index();
        if parent == NO_PARENT {
            return false;
        }
        if parent != self.parent {
            self.parent = parent;
            self.path.clear();
            e.write_parent_path(&mut self.path);
            self.parent_len = self.path.len();
            self.parent_depth = separators(&self.path);
            self.verdicts.fill(None);
        }
        true
    }

    /// `ParentPath`: the path is below `dir`, joined with '/' or '\'.
    fn under(&mut self, e: &EntryRef<'_>, dir: &str) -> bool {
        if !self.enter(e) {
            return under_dir(e.tail(), dir);
        }
        self.path.truncate(self.parent_len);
        self.path.push_str(e.tail());
        under_dir(&self.path, dir)
    }

    /// `ParentIs`: the entry is directly in `dir`. An entry whose tail is
    /// `/name` extends its parent directory, so the answer is the parent's,
    /// found once per directory by comparing tails from the end. Building
    /// each directory's path instead cost ~60 ms over a 1.4M-entry volume.
    fn parent_is(&mut self, e: &EntryRef<'_>, dir: &str) -> bool {
        let parent = e.parent_index();
        if parent == NO_PARENT || !e.tail().starts_with(['/', '\\']) {
            // A top-level path, or an archive's member under `archive.zip!`.
            return e.with_path(|p| parent_text(p).eq_ignore_ascii_case(dir));
        }
        if parent != self.tested_parent {
            self.tested_parent = parent;
            self.parent_matches = e.parent_path_eq_ignore_case(dir);
        }
        self.parent_matches
    }

    /// `DepthOp`: separators in the full path.
    fn depth(&mut self, e: &EntryRef<'_>) -> usize {
        if !self.enter(e) {
            return separators(e.tail());
        }
        self.parent_depth + separators(e.tail())
    }

    /// Whether `e`'s path contains `needle`, from its tail and what is
    /// known of its folder, so no path is built. Building each new folder's
    /// path cost ~150 ns an entry, and made a `path:` term that matches
    /// nothing the costliest search under load.
    fn path_contains(&mut self, e: &EntryRef<'_>, needle: &[u8], slot: usize) -> bool {
        let tail = e.tail().as_bytes();
        let Some(parent) = e.parent_entry() else {
            return contains_ignore_case(tail, needle);
        };
        if slot >= self.folders.len() {
            self.folders.resize_with(slot + 1, Folders::default);
        }
        let folders = &mut self.folders[slot];
        if self.last_folder != (parent.index(), slot) {
            self.last_folder = (parent.index(), slot);
            self.last_known = folders.learn(parent, needle, &mut self.chain, &mut self.joined);
        }
        let known = self.last_known;
        if known.hit {
            return true;
        }
        // A needle with no separator or `!` cannot reach back past the one
        // a tail starts with, so the tail alone is read.
        let apart = |b: &u8| matches!(b, b'/' | b'\\' | b'!');
        if tail.first().is_some_and(apart) && !needle.iter().any(apart) {
            return contains_ignore_case(tail, needle);
        }
        self.joined.clear();
        self.joined.extend_from_slice(folders.end(known));
        self.joined.extend_from_slice(tail);
        contains_ignore_case(&self.joined, needle)
    }

    fn path_matches(&mut self, e: &EntryRef<'_>, like: &Like<'_>, slot: usize) -> bool {
        if let Like::Contains(needle) = like {
            return self.path_contains(e, needle, slot);
        }
        let parent = e.parent_index();
        if parent == NO_PARENT {
            // The tail is the whole path, and there is no directory to share.
            return like.matches(e.tail());
        }
        self.enter(e);
        if slot >= self.verdicts.len() {
            self.verdicts.resize(slot + 1, None);
        }
        self.path.truncate(self.parent_len);
        self.path.push_str(e.tail());
        let path = self.path.as_bytes();
        let (dir, verdict) = (&path[..self.parent_len], &mut self.verdicts[slot]);
        match like {
            Like::Contains(needle) => {
                *verdict.get_or_insert_with(|| contains_ignore_case(dir, needle)) || {
                    // Only a match that reaches past the directory is left.
                    let start = self.parent_len.saturating_sub(needle.len() - 1);
                    contains_ignore_case(&path[start..], needle)
                }
            }
            Like::Prefix(literal) if dir.len() >= literal.len() => {
                *verdict.get_or_insert_with(|| starts_with_ignore_case(dir, literal))
            }
            _ => like.matches(&self.path),
        }
    }
}

/// Whether a folder's path contains the needle, and where its last
/// `needle.len() - 1` bytes are kept: a match reaching into a child's tail
/// starts there.
#[derive(Clone, Copy, Default)]
struct Known {
    hit: bool,
    end: u32,
    len: u32,
}

/// Folders' answers for one needle; their last bytes share one buffer, as
/// a scan meets thousands of folders.
#[derive(Default)]
struct Folders {
    known: hashbrown::HashMap<u32, Known>,
    ends: Vec<u8>,
}

impl Folders {
    fn end(&self, k: Known) -> &[u8] {
        let start = k.end as usize;
        self.ends
            .get(start..start + k.len as usize)
            .unwrap_or_default()
    }

    /// `folder`'s answer, worked out with those of the folders above it
    /// not yet known. `chain` and `joined` are scratch space.
    fn learn(
        &mut self,
        folder: EntryRef<'_>,
        needle: &[u8],
        chain: &mut Vec<u32>,
        joined: &mut Vec<u8>,
    ) -> Known {
        if let Some(&k) = self.known.get(&folder.index()) {
            return k;
        }
        chain.clear();
        chain.push(folder.index());
        let mut at = folder;
        let mut above = Known::default();
        while let Some(p) = at.parent_entry() {
            if let Some(&k) = self.known.get(&p.index()) {
                above = k;
                break;
            }
            chain.push(p.index());
            at = p;
        }
        joined.clear();
        joined.extend_from_slice(self.end(above));
        let mut hit = above.hit;
        for &i in chain.iter().rev() {
            joined.extend_from_slice(folder.view(i).tail().as_bytes());
            hit = hit || contains_ignore_case(joined, needle);
            let keep = if hit { 0 } else { needle.len() - 1 };
            joined.drain(..joined.len().saturating_sub(keep));
            above = Known {
                hit,
                end: self.ends.len() as u32,
                len: joined.len() as u32,
            };
            self.ends.extend_from_slice(joined);
            self.known.insert(i, above);
        }
        above
    }
}

// ---------------------------------------------------------------------------

impl Condition {
    /// Evaluate this condition against an in-memory record.
    pub fn matches<R: RecordView + ?Sized>(&self, r: &R) -> bool {
        match self {
            Condition::NameLike(p) => like_match(r.name(), p),
            Condition::NameGlob(p) => glob_match(r.name(), p),
            Condition::NameGlobNoCase(p) => glob_nocase_match(r.name(), p),
            Condition::PathLike(p) => r.with_path(|path| like_match(path, p)),
            Condition::IsDir(v) => r.is_dir() == *v,
            Condition::MtimeRange(a, b) => r.mtime() >= *a && r.mtime() <= *b,
            Condition::CtimeRange(a, b) => r.ctime() >= *a && r.ctime() <= *b,
            Condition::SizeRange(a, b) => r.size_bytes() >= *a && r.size_bytes() <= *b,
            Condition::SizeOp(op, v) => cmp_op_u64(*op, r.size_bytes(), *v),
            Condition::ExtIn(exts) => r.extension().is_some_and(|e| exts.iter().any(|x| x == e)),
            Condition::ExtOrNone(ext) => r.extension().is_none_or(|e| e == ext),
            Condition::ParentPath(p) => r.path_is_under(p),
            Condition::ParentIs(dir) => r.with_path(|p| parent_text(p).eq_ignore_ascii_case(dir)),
            Condition::NameLenOp(op, n) => cmp_op_usize(*op, r.name().chars().count(), *n),
            Condition::DepthOp(op, d) => cmp_op_usize(*op, r.path_depth(), *d),
            Condition::IsArchiveEntry => r.is_archive_entry(),
            Condition::ArchiveOf(ap) => r.with_archive_path(|a| a == Some(ap.as_str())),
            Condition::AttribAll(mask) => r.attrib_bitmask() & mask == *mask,
            Condition::AttribAny(mask) => r.attrib_bitmask() & mask != 0,
            Condition::Or(branches) => branches.iter().any(|b| b.iter().all(|c| c.matches(r))),
            Condition::Not(conds) => !conds.iter().all(|c| c.matches(r)),
        }
    }
}

fn under_dir(path: &str, dir: &str) -> bool {
    path.len() > dir.len()
        && path.starts_with(dir)
        && matches!(path.as_bytes()[dir.len()], b'/' | b'\\')
}

fn cmp_op_u64(op: CmpOp, lhs: u64, rhs: u64) -> bool {
    match op {
        CmpOp::Lt => lhs < rhs,
        CmpOp::Lte => lhs <= rhs,
        CmpOp::Gt => lhs > rhs,
        CmpOp::Gte => lhs >= rhs,
        CmpOp::Eq => lhs == rhs,
    }
}

fn cmp_op_usize(op: CmpOp, lhs: usize, rhs: usize) -> bool {
    match op {
        CmpOp::Lt => lhs < rhs,
        CmpOp::Lte => lhs <= rhs,
        CmpOp::Gt => lhs > rhs,
        CmpOp::Gte => lhs >= rhs,
        CmpOp::Eq => lhs == rhs,
    }
}
