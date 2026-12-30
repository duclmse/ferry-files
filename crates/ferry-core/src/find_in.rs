//! Find in folder: a text looked for in every file under one of the computer's folders. `search`
//! reads the files it's given, several at a time, and passes on each file's matching lines as
//! they're found; `in_folder` gives it the files of a walk (`walk`).
//!
//! A match is within one line: the file is split at `\n`, `\r\n` and `\r`, as the editor splits
//! it, and `^` and `$` are a line's ends. Empty matches aren't listed. Upper and lower case match
//! each other beyond ASCII too (é and É), but not where one letter is two (ß and SS), nor do a
//! letter with an accent and one typed as two characters. Binary files, files over `TOO_BIG` and
//! files whose bytes are still in the cloud aren't read, and are counted. PDFs, books and Office
//! documents are searched for their words only when that's asked for (`documents`).

use crate::encoding::Encoding;
use crate::find::{FindOpts, Finder};
use crate::{platform, walk};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::HashMap;
use std::io::Read;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime};

/// How many matching lines a search stops at, and how many matches in them.
pub const MOST_LINES: usize = 10_000;
pub const MOST_MATCHES: usize = 100_000;
/// And at how many bytes of matching lines, which are kept for Replace to show and check.
pub const MOST_TEXT: usize = 32 << 20;
/// A file bigger than this isn't read.
pub const TOO_BIG: u64 = fs_protocol::code::TOO_BIG;
/// How much of a long line is shown, in bytes, and how much of that before its first match.
const SHOWN: usize = 240;
const BEFORE: usize = 40;

/// What's asked for: the text, how it matches, and which names are looked in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub text: String,
    pub opts: FindOpts,
    /// Names to look in, and names to leave out: globs, or files' and folders' whole names,
    /// with commas between them.
    pub include: String,
    pub exclude: String,
    /// PDFs, books, Word documents and spreadsheets are searched for the words the preview shows,
    /// not left out as binary files.
    pub documents: bool,
}

/// An `Ask` made ready to search with.
#[derive(Debug)]
pub struct Query {
    /// Finds in a whole text what matches within its lines.
    lines: Finder,
    /// The same in one line, for what Replace puts in.
    finder: Finder,
    /// The text is looked for as it is, not as a regular expression.
    plain: bool,
    text: String,
    opts: FindOpts,
    documents: bool,
    include: Option<GlobSet>,
    exclude: GlobSet,
    /// What to ask fsd's code index for. None: every file is to be read.
    #[cfg(feature = "fsd")]
    wanted: Option<pieces::Wanted>,
}

impl Query {
    /// Err says what's wrong, in words to show.
    pub fn new(ask: &Ask) -> Result<Query, String> {
        if ask.text.is_empty() {
            return Err("Type what to look for.".into());
        }
        if ask.text.contains(['\n', '\r']) || (ask.opts.regex && breaks_lines(&ask.text)) {
            return Err(
                "Find in folder looks at one line at a time: take the line break out.".into(),
            );
        }
        let wrong = |e| format!("That regular expression doesn't work: {e}.");
        let finder = Finder::new(&ask.text, ask.opts).map_err(wrong)?;
        let lines = Finder::by_lines(&ask.text, ask.opts).map_err(wrong)?;
        let include = names(&ask.include)?;
        #[cfg(feature = "fsd")]
        let wanted = if ask.opts.regex {
            pieces::wanted(&ask.text, ask.opts.case)
        } else {
            pieces::wanted(&regex::escape(&ask.text), ask.opts.case)
        };
        Ok(Query {
            lines,
            finder,
            plain: !ask.opts.regex,
            text: ask.text.clone(),
            opts: ask.opts,
            documents: ask.documents,
            include: (!include.is_empty()).then_some(include),
            exclude: names(&ask.exclude)?,
            #[cfg(feature = "fsd")]
            wanted,
        })
    }

    /// Whether the file at `path`, from the folder searched, is looked in.
    pub fn takes(&self, path: &str) -> bool {
        self.include.as_ref().is_none_or(|s| s.is_match(path)) && !self.exclude.is_match(path)
    }
}

/// Whether the regular expression `q` asks for a line break (`\n` or `\r` outside a class).
fn breaks_lines(q: &str) -> bool {
    let mut chars = q.chars();
    let mut class = 0usize;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if matches!(chars.next(), Some('n' | 'r')) && class == 0 {
                    return true;
                }
            }
            '[' => class += 1,
            ']' => class = class.saturating_sub(1),
            _ => {}
        }
    }
    false
}

/// The globs in `list`, its commas outside braces between them. One without a "/" is a name
/// anywhere, one with is from the folder searched; a folder's takes in all that's in it.
fn names(list: &str) -> Result<GlobSet, String> {
    let mut set = GlobSetBuilder::new();
    let (mut depth, mut from) = (0usize, 0);
    let mut parts = vec![];
    for (i, c) in list.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&list[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&list[from..]);
    for part in parts {
        let part = part.trim();
        let p = part.strip_prefix("./").unwrap_or(part);
        let rooted = p.starts_with('/') || p.trim_end_matches('/').contains('/');
        let p = p.trim_start_matches('/').trim_end_matches('/');
        if p.is_empty() {
            continue;
        }
        let p = if rooted || p.starts_with("**/") {
            p.to_string()
        } else {
            format!("**/{p}")
        };
        for glob in [format!("{p}/**"), p] {
            let glob = GlobBuilder::new(&glob)
                .case_insensitive(true)
                .literal_separator(true)
                .build()
                .map_err(|_| format!("\"{part}\" isn't a name or a pattern of names."))?;
            set.add(glob);
        }
    }
    set.build()
        .map_err(|_| "Those names are more than can be matched.".to_string())
}

/// A file as it was when searched, to know later that it has changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Stamp {
    fn of(m: &std::fs::Metadata) -> Stamp {
        Stamp {
            size: m.len(),
            modified: m.modified().ok(),
        }
    }
}

/// A tab's text with changes not saved, searched in place of its file: as it would be saved.
#[derive(Clone, Debug)]
pub struct Unsaved {
    pub text: String,
    pub encoding: Encoding,
}

/// One match: where it is in its line, and in the file's whole text as `Encoding::decode` gives
/// it (a byte order mark counted), both in bytes. The line's columns don't count the mark.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub cols: Range<usize>,
    pub bytes: Range<usize>,
}

/// A line with matches.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// From 0. In a document, where it comes among the lines of its text.
    pub number: usize,
    /// Where it is in a document; None in any other file.
    pub place: Option<Place>,
    /// All of it, without its ending.
    pub text: Arc<str>,
    /// What's shown of the line: all of it, or the part around its first match.
    pub shown: String,
    /// The matches in `shown`.
    pub marks: Vec<Range<usize>>,
    /// The matches in the line, all of them.
    pub matches: Vec<Match>,
}

/// A file with matches.
#[derive(Clone, Debug)]
pub struct Found {
    /// From the folder searched, "/" between names.
    pub path: String,
    pub encoding: Encoding,
    /// The file on the disk.
    pub stamp: Stamp,
    /// The lines are of a tab's text not saved, not of the file.
    pub unsaved: bool,
    /// The lines are of a document's words: Replace leaves it alone.
    pub document: bool,
    pub lines: Vec<Line>,
}

/// How a search went.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Done {
    /// Files read and looked in.
    pub files: usize,
    /// Their bytes.
    pub bytes: u64,
    /// Documents among them of which only a part could be read.
    pub partly: usize,
    /// Not looked in: over `TOO_BIG` (a document: over the preview's own limit), binary, not
    /// readable, or still in the cloud.
    pub big: usize,
    pub binary: usize,
    pub unreadable: usize,
    pub cloud: usize,
    /// Folders that couldn't be read.
    pub unread_folders: usize,
    /// It stopped at `MOST_LINES` lines, `MOST_MATCHES` matches or `MOST_TEXT` bytes of lines,
    /// with more there.
    pub full: bool,
    /// The folder has more files than the walk lists, and the rest weren't looked in.
    pub limited: bool,
    /// Whether fsd's code index was used.
    pub how: How,
}

/// How a search found which files to read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum How {
    /// All of them, without asking: there's no three characters to look up, git's ignored
    /// files are searched too, or it wasn't asked to use an index.
    #[default]
    Unasked,
    /// Those fsd's code index named.
    Indexed,
    /// All of them, as the index says it can't answer for this folder.
    Read(fs_protocol::code::CodeState),
    /// All of them, as no fsd answered: none runs, it's an older one, or it was too slow.
    NoAnswer,
}

/// The folder a search from `dir` looks in: its git project's top, else itself.
pub fn project(dir: &str) -> String {
    crate::git::repo_of(dir).unwrap_or_else(|| dir.to_string())
}

/// Looks for `query` in the files under the computer's folder `root` (an app path) that a walk
/// with `options` lists. See `search` for the rest.
pub fn in_folder(
    root: &str,
    options: walk::Options,
    unsaved: &HashMap<String, Unsaved>,
    query: &Query,
    stop: &AtomicBool,
    emit: &(dyn Fn(Found) + Sync),
) -> Result<Done, String> {
    listed(root, options, None, unsaved, query, stop, emit)
}

/// `in_folder`, of the files `only` takes where it's given.
fn listed(
    root: &str,
    options: walk::Options,
    only: Option<walk::Only>,
    unsaved: &HashMap<String, Unsaved>,
    query: &Query,
    stop: &AtomicBool,
    emit: &(dyn Fn(Found) + Sync),
) -> Result<Done, String> {
    let (send, batches) = mpsc::channel();
    // The walk ends with the search, however that ended.
    let over = AtomicBool::new(false);
    let full = AtomicBool::new(false);
    std::thread::scope(|s| {
        let (over, full) = (&over, &full);
        let walk = s.spawn(move || {
            walk::on_disk_of(root, options, only, over, &|batch| {
                let _ = send.send(batch);
            })
        });
        let files = Paths {
            batches,
            batch: walk::Batch::default(),
            at: 0,
            done: &|| stop.load(Ordering::Relaxed) || full.load(Ordering::Relaxed),
        };
        let mut done = run(root, files, unsaved, query, stop, full, emit);
        over.store(true, Ordering::Relaxed);
        let walked = walk.join().map_err(|_| "Listing the files failed.")??;
        // A search that filled up ended the walk itself.
        done.limited = walked.limited && !done.full;
        done.unread_folders = walked.unread;
        Ok(done)
    })
}

/// The walk's files one by one.
struct Paths<'a> {
    batches: mpsc::Receiver<walk::Batch>,
    batch: walk::Batch,
    at: usize,
    done: &'a (dyn Fn() -> bool + Sync),
}

impl Iterator for Paths<'_> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        while self.at >= self.batch.len() {
            match self.batches.recv_timeout(Duration::from_millis(50)) {
                Ok(batch) => (self.batch, self.at) = (batch, 0),
                Err(mpsc::RecvTimeoutError::Timeout) if !(self.done)() => {}
                Err(_) => return None,
            }
        }
        self.at += 1;
        Some(self.batch.get(self.at - 1).to_string())
    }
}

/// Looks for `query` in `files`, paths from the computer's folder `root`, reading several at a
/// time and passing each file with matches to `emit`, in no order. A file in `unsaved` (by that
/// same path) is searched as the text given. Ends when the files do, when the limits are reached,
/// or soon after `stop` is set.
pub fn search(
    root: &str,
    files: impl Iterator<Item = String> + Send,
    unsaved: &HashMap<String, Unsaved>,
    query: &Query,
    stop: &AtomicBool,
    emit: &(dyn Fn(Found) + Sync),
) -> Done {
    let full = AtomicBool::new(false);
    run(root, files, unsaved, query, stop, &full, emit)
}

#[derive(Default)]
struct Counts {
    files: AtomicUsize,
    bytes: AtomicUsize,
    partly: AtomicUsize,
    big: AtomicUsize,
    binary: AtomicUsize,
    unreadable: AtomicUsize,
    cloud: AtomicUsize,
}

/// What a file that isn't searched is counted as.
enum Passed {
    Big,
    Binary,
    Unreadable,
    Cloud,
}

fn run(
    root: &str,
    files: impl Iterator<Item = String> + Send,
    unsaved: &HashMap<String, Unsaved>,
    query: &Query,
    stop: &AtomicBool,
    full: &AtomicBool,
    emit: &(dyn Fn(Found) + Sync),
) -> Done {
    let top = platform::native(root);
    let files = Mutex::new(files);
    let counts = Counts::default();
    // Lines, matches and bytes of lines passed on.
    let taken = Mutex::new((0usize, 0usize, 0usize));
    let halt = || stop.load(Ordering::Relaxed) || full.load(Ordering::Relaxed);
    let work = || {
        while !halt() {
            let next = files.lock().unwrap_or_else(|e| e.into_inner()).next();
            let Some(path) = next else { break };
            if halt() {
                break;
            }
            if !query.takes(&path) {
                continue;
            }
            let native = top.join(&path);
            let looked = match unsaved.get(&path) {
                Some(u) => {
                    let stamp = std::fs::metadata(&native).map(|m| Stamp::of(&m));
                    Looked {
                        lines: matching(&u.text, query, stop),
                        encoding: u.encoding,
                        stamp: stamp.unwrap_or_default(),
                        bytes: u.text.len() as u64,
                        unsaved: true,
                        document: false,
                        partly: false,
                    }
                }
                None => match look(&path, &native, query, stop) {
                    Ok(looked) => looked,
                    Err(why) => {
                        let count = match why {
                            Passed::Big => &counts.big,
                            Passed::Binary => &counts.binary,
                            Passed::Unreadable => &counts.unreadable,
                            Passed::Cloud => &counts.cloud,
                        };
                        count.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                },
            };
            counts.files.fetch_add(1, Ordering::Relaxed);
            counts
                .bytes
                .fetch_add(looked.bytes as usize, Ordering::Relaxed);
            counts
                .partly
                .fetch_add(looked.partly.into(), Ordering::Relaxed);
            let mut lines = looked.lines;
            if lines.is_empty() {
                continue;
            }
            {
                let mut taken = taken.lock().unwrap_or_else(|e| e.into_inner());
                let mut fit = 0;
                for l in &mut lines {
                    let room = MOST_MATCHES - taken.1;
                    if taken.0 >= MOST_LINES || room == 0 || taken.2 + l.text.len() > MOST_TEXT {
                        full.store(true, Ordering::Relaxed);
                        break;
                    }
                    if l.matches.len() > room {
                        l.matches.truncate(room);
                        l.marks.truncate(room);
                        full.store(true, Ordering::Relaxed);
                    }
                    taken.0 += 1;
                    taken.1 += l.matches.len();
                    taken.2 += l.text.len();
                    fit += 1;
                }
                lines.truncate(fit);
            }
            if !lines.is_empty() && !stop.load(Ordering::Relaxed) {
                emit(Found {
                    path,
                    encoding: looked.encoding,
                    stamp: looked.stamp,
                    unsaved: looked.unsaved,
                    document: looked.document,
                    lines,
                });
            }
        }
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(work);
        }
    });
    Done {
        files: counts.files.into_inner(),
        bytes: counts.bytes.into_inner() as u64,
        partly: counts.partly.into_inner(),
        big: counts.big.into_inner(),
        binary: counts.binary.into_inner(),
        unreadable: counts.unreadable.into_inner(),
        cloud: counts.cloud.into_inner(),
        unread_folders: 0,
        full: full.load(Ordering::Relaxed),
        limited: false,
        how: How::Unasked,
    }
}

/// A file read and looked in.
struct Looked {
    lines: Vec<Line>,
    encoding: Encoding,
    stamp: Stamp,
    /// How much was looked in.
    bytes: u64,
    unsaved: bool,
    document: bool,
    partly: bool,
}

/// Looks for `query` in the file at `path`, which is `native` on the disk.
fn look(path: &str, native: &Path, query: &Query, stop: &AtomicBool) -> Result<Looked, Passed> {
    let kind = documents::kind(path).filter(|_| query.documents);
    if let Some(kind) = kind {
        match documents::look(native, kind, query, stop) {
            Ok(d) => {
                return Ok(Looked {
                    lines: d.lines,
                    encoding: Encoding::default(),
                    stamp: d.stamp,
                    bytes: d.stamp.size,
                    unsaved: false,
                    document: true,
                    partly: d.partly,
                });
            }
            // It may be a text file with a document's name.
            Err(Passed::Unreadable) => {}
            Err(why) => return Err(why),
        }
    }
    let (text, encoding, stamp) = read(native).map_err(|why| match why {
        Passed::Big | Passed::Binary if kind.is_some() => Passed::Unreadable,
        why => why,
    })?;
    Ok(Looked {
        lines: matching(&text, query, stop),
        encoding,
        stamp,
        bytes: stamp.size,
        unsaved: false,
        document: false,
        partly: false,
    })
}

/// The file at the native path `p`, opened, or why it isn't: over `most` bytes, not a regular
/// file (a pipe would never end), or still in the cloud (reading downloads it).
fn readable(p: &Path, most: u64) -> Result<(std::fs::File, std::fs::Metadata), Passed> {
    let unreadable = |_| Passed::Unreadable;
    let m = std::fs::symlink_metadata(p).map_err(unreadable)?;
    if !m.is_file() {
        return Err(Passed::Unreadable);
    }
    if platform::says_only_in_cloud(&m) {
        return Err(Passed::Cloud);
    }
    if m.len() > most {
        return Err(Passed::Big);
    }
    let file = platform::open_to_read(p).map_err(unreadable)?;
    let m = file.metadata().map_err(unreadable)?;
    if !m.is_file() {
        return Err(Passed::Unreadable);
    }
    Ok((file, m))
}

/// The file at the native path `p` as text, or why it isn't searched.
fn read(p: &Path) -> Result<(String, Encoding, Stamp), Passed> {
    let (file, m) = readable(p, TOO_BIG)?;
    let mut data = Vec::with_capacity(m.len().min(TOO_BIG) as usize + 1);
    file.take(TOO_BIG + 1)
        .read_to_end(&mut data)
        .map_err(|_| Passed::Unreadable)?;
    if data.len() as u64 > TOO_BIG {
        return Err(Passed::Big);
    }
    let (text, encoding) = Encoding::read(data).ok_or(Passed::Binary)?;
    Ok((text, encoding, Stamp::of(&m)))
}

/// The lines of `text` that `query` matches, no more than a search takes, and one over. It goes
/// from match to match, so lines without one are only counted.
fn matching(text: &str, query: &Query, stop: &AtomicBool) -> Vec<Line> {
    let mut out: Vec<Line> = vec![];
    // `^` is after a byte order mark.
    let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let text = &text[bom..];
    let bytes = text.as_bytes();
    let line_end = |from: usize| memchr::memchr2(b'\n', b'\r', &bytes[from..]).map(|i| from + i);
    let (mut start, mut number, mut matches_in) = (0, 0, 0);
    let mut next = query.lines.next(text, 0);
    while let Some((first, _)) = next {
        if out.len() > MOST_LINES || matches_in > MOST_MATCHES || stop.load(Ordering::Relaxed) {
            break;
        }
        // The match's line. None is across a line's end.
        let mut end = line_end(start);
        while let Some(e) = end.filter(|e| *e < first) {
            start = e + if bytes[e..].starts_with(b"\r\n") {
                2
            } else {
                1
            };
            number += 1;
            end = line_end(start);
        }
        let end = end.unwrap_or(text.len());
        let mut found = vec![];
        while let Some((a, b)) = next.filter(|m| m.0 < end) {
            found.push(Match {
                cols: a - start..b - start,
                bytes: bom + a..bom + b,
            });
            matches_in += 1;
            if matches_in > MOST_MATCHES {
                break;
            }
            next = query.lines.next(text, b);
        }
        let line = &text[start..end];
        let (shown, marks) = show(line, found.iter().map(|m| m.cols.clone()));
        out.push(Line {
            number,
            place: None,
            text: line.into(),
            shown,
            marks,
            matches: found,
        });
    }
    out
}

/// What's shown of `line`, without its indent and no longer than `SHOWN`, around its first
/// match, and where the matches are in that.
fn show(line: &str, found: impl Iterator<Item = Range<usize>>) -> (String, Vec<Range<usize>>) {
    let mut found = found.peekable();
    let first = found.peek().map_or(0, |m| m.start);
    let indent = (line.len() - line.trim_start().len()).min(first);
    let mut from = indent;
    if first - from > BEFORE {
        from = line.floor_char_boundary(first - BEFORE);
    }
    let to = line.floor_char_boundary(from.saturating_add(SHOWN).min(line.len()));
    let mut shown = String::new();
    if from > indent {
        shown.push('…');
    }
    let lead = shown.len();
    // A tab or another control code as a space, so the matches stay where they are.
    shown.extend(
        line[from..to]
            .chars()
            .map(|c| if c.is_ascii_control() { ' ' } else { c }),
    );
    if to < line.len() {
        shown.push('…');
    }
    let marks = found
        .take_while(|c| c.start < to)
        .map(|c| c.start - from + lead..c.end.min(to) - from + lead)
        .collect();
    (shown, marks)
}

mod documents;
#[cfg(feature = "fsd")]
mod indexed;
#[cfg(feature = "fsd")]
pub mod pieces;
pub mod replace;
pub use documents::Place;
#[cfg(feature = "fsd")]
pub use indexed::in_folder_indexed;

#[cfg(test)]
mod tests;
