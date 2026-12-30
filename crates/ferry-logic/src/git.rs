//! What `git status --porcelain=v2 -z` says, by path, and `git blame --incremental` by line.
//! ferry-core's `git` runs them.
//!
//! After rustyfiles (`rf-win/src/git.rs`), MIT, Copyright (c) 2026 Özer Güzel (gelenmedya): the
//! notice is in `licenses/rustyfiles-LICENSE.txt`.

use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Ignored,
    Conflict,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Modified => "Modified",
            State::Added => "Added",
            State::Deleted => "Deleted",
            State::Renamed => "Renamed",
            State::Untracked => "Untracked",
            State::Ignored => "Ignored",
            State::Conflict => "Conflict",
        }
    }

    /// Its mark at the end of a file's row, as VS Code has it; none for what git ignores.
    pub fn letter(self) -> Option<&'static str> {
        Some(match self {
            State::Modified => "M",
            State::Added => "A",
            State::Deleted => "D",
            State::Renamed => "R",
            State::Untracked => "U",
            State::Conflict => "!",
            State::Ignored => return None,
        })
    }

    /// Said of a folder with such items in it.
    pub fn within(self) -> &'static str {
        match self {
            State::Conflict => "Conflicts inside",
            State::Untracked => "Untracked files inside",
            _ => "Changes inside",
        }
    }

    /// Which of the states inside a folder is the folder's: the highest.
    fn rank(self) -> u8 {
        match self {
            State::Conflict => 3,
            State::Untracked => 1,
            State::Ignored => 0,
            _ => 2,
        }
    }
}

/// A repository's changes, by path from its top folder ("src/a.rs").
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// As git lists them: an untracked or ignored folder is one entry for all that's in it.
    files: HashMap<String, State>,
    /// The folders above those, with the most important state inside; ignored items don't count.
    dirs: HashMap<String, State>,
}

impl Status {
    /// The state of the item at `path`; None: unchanged. A file taken out of git but kept on the
    /// disk (`git rm --cached`) is `Deleted`.
    pub fn of(&self, path: &str) -> Option<State> {
        // A folder untracked or ignored as a whole can have files in it that were taken out of git.
        let own = [self.files.get(path), self.dirs.get(path)];
        if let Some(s) = own.into_iter().flatten().max_by_key(|s| s.rank()) {
            return Some(*s);
        }
        // In a folder that's untracked or ignored as a whole.
        let mut at = path;
        while let Some((up, _)) = at.rsplit_once('/') {
            match self.files.get(up) {
                Some(s @ (State::Untracked | State::Ignored)) => return Some(*s),
                _ => at = up,
            }
        }
        None
    }

    /// Whether the state of the folder at `path` is that of an item in it: the folder itself isn't
    /// untracked, say, for a new file in it.
    pub fn within(&self, path: &str) -> bool {
        let rank = |m: &HashMap<String, State>| m.get(path).map(|s| s.rank());
        rank(&self.dirs) > rank(&self.files)
    }

    /// What deleted files leave out of each folder, by the folder's path ("" for the top one): the
    /// names of the files, and of the folders on the way to them (`true`), which may still be there.
    pub fn deleted(&self) -> HashMap<&str, BTreeMap<&str, bool>> {
        let mut out: HashMap<&str, BTreeMap<&str, bool>> = HashMap::new();
        let gone = self.files.iter().filter(|(_, s)| **s == State::Deleted);
        for (path, _) in gone {
            let (mut at, mut dir) = (path.as_str(), false);
            loop {
                let (up, name) = at.rsplit_once('/').unwrap_or(("", at));
                out.entry(up).or_default().insert(name, dir);
                if up.is_empty() {
                    break;
                }
                (at, dir) = (up, true);
            }
        }
        out
    }

    /// Reads git's output. Records it doesn't know are skipped.
    pub fn parse(raw: &[u8]) -> Status {
        let text = String::from_utf8_lossy(raw);
        let mut st = Status::default();
        let mut records = text.split('\0');
        while let Some(r) = records.next() {
            // The path is the last of a record's words, and may have spaces itself.
            let word = |n: usize| r.splitn(n, ' ').nth(n - 1);
            let xy = || r.get(2..4).unwrap_or_default();
            let (state, path) = match r.chars().next() {
                Some('1') => {
                    let state = if xy().contains('D') {
                        State::Deleted
                    } else if xy().contains('A') {
                        State::Added
                    } else {
                        State::Modified
                    };
                    (state, word(9))
                }
                Some('2') => {
                    // The old path is a record of its own.
                    records.next();
                    (State::Renamed, word(10))
                }
                Some('u') => (State::Conflict, word(11)),
                Some('?') => (State::Untracked, word(2)),
                Some('!') => (State::Ignored, word(2)),
                _ => continue,
            };
            let whole = path.unwrap_or_default();
            let path = whole.trim_end_matches('/');
            if path.is_empty() {
                continue;
            }
            // A file taken out of git but kept is listed twice, the second time as untracked or
            // ignored; a folder now in a deleted file's place isn't that file.
            if matches!(state, State::Untracked | State::Ignored)
                && path == whole
                && st.files.get(path) == Some(&State::Deleted)
            {
                continue;
            }
            st.files.insert(path.into(), state);
            let inside = match state {
                State::Ignored => continue,
                State::Conflict | State::Untracked => state,
                _ => State::Modified,
            };
            let mut at = path;
            while let Some((up, _)) = at.rsplit_once('/') {
                match st.dirs.get_mut(up) {
                    // Those above it have at least this already.
                    Some(had) if had.rank() >= inside.rank() => break,
                    Some(had) => *had = inside,
                    None => {
                        st.dirs.insert(up.into(), inside);
                    }
                }
                at = up;
            }
        }
        st
    }
}

/// A commit as blame tells of it. Its words are someone else's, each made a line of plain text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub author: String,
    /// When it was written, in seconds since 1970.
    pub time: i64,
    /// The message's first line.
    pub summary: String,
}

/// Which commit last changed each line of a file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Blame {
    commits: Vec<Commit>,
    /// Each line's commit, by its place in `commits`.
    lines: Vec<Option<u32>>,
}

/// More lines than any file blamed has; a number past it is nonsense.
const MOST_LINES: usize = 1 << 24;

impl Blame {
    /// The commit of line `i` (from 0, ended by `\n` as git counts them).
    pub fn line(&self, i: usize) -> Option<&Commit> {
        self.commits.get((*self.lines.get(i)?)? as usize)
    }

    /// Reads git's `--incremental` output. What it doesn't know is skipped.
    pub fn parse(raw: &[u8]) -> Blame {
        let mut blame = Blame::default();
        let mut known: HashMap<&[u8], u32> = HashMap::new();
        // The commit whose details are being told.
        let mut at = None;
        for line in raw.split(|&b| b == b'\n') {
            let (word, rest) = match line.iter().position(|&b| b == b' ') {
                Some(i) => (&line[..i], &line[i + 1..]),
                None => (line, &line[..0]),
            };
            if matches!(word.len(), 40 | 64) && word.iter().all(u8::is_ascii_hexdigit) {
                // "<id> <line in it> <line here> <how many>", the lines from 1.
                let mut numbers = rest
                    .split(|&b| b == b' ')
                    .map(|n| std::str::from_utf8(n).ok()?.parse::<usize>().ok());
                let (_, Some(Some(first)), Some(Some(count))) =
                    (numbers.next(), numbers.next(), numbers.next())
                else {
                    continue;
                };
                let commits = &mut blame.commits;
                let n = *known.entry(word).or_insert_with(|| {
                    commits.push(Commit {
                        id: String::from_utf8_lossy(word).into_owned(),
                        ..Default::default()
                    });
                    (commits.len() - 1) as u32
                });
                at = Some(n as usize);
                let from = first.saturating_sub(1);
                if let Some(to) = from.checked_add(count).filter(|&to| to <= MOST_LINES) {
                    if to > blame.lines.len() {
                        blame.lines.resize(to, None);
                    }
                    blame.lines[from..to].fill(Some(n));
                }
                continue;
            }
            let Some(commit) = at.and_then(|i| blame.commits.get_mut(i)) else {
                continue;
            };
            match word {
                b"author" => commit.author = one_line(rest),
                b"author-time" => {
                    let time = std::str::from_utf8(rest).ok().and_then(|t| t.parse().ok());
                    commit.time = time.unwrap_or_default();
                }
                b"summary" => commit.summary = one_line(rest),
                // The last of a group's lines.
                b"filename" => at = None,
                _ => {}
            }
        }
        blame
    }
}

/// `bytes` as one line of plain text: no control characters, nothing that turns the writing
/// round, and not too long.
pub fn one_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}')
                && !matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(200)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_by_path() {
        let raw = "1 .M N... 100644 100644 100644 a a src/deep/a b.rs\0\
            1 A. N... 000000 100644 100644 0 b new.rs\0\
            1 .D N... 100644 100644 000000 a a gone/x.rs\0\
            2 R. N... 100644 100644 100644 a a R100 to.rs\0? not a record\0\
            u UU N... 100644 100644 100644 100644 a b c both/x.rs\0\
            1 .M N... 100644 100644 100644 a a both/a.rs\0\
            ? notes/\0? src/n.txt\0? only/new.txt\0! target/\0! only2/x.log\0junk\0";
        let st = Status::parse(raw.as_bytes());
        for (path, is) in [
            ("src/deep/a b.rs", Some(State::Modified)),
            ("src/deep", Some(State::Modified)),
            ("src", Some(State::Modified)),
            ("src/n.txt", Some(State::Untracked)),
            ("src/same.rs", None),
            ("new.rs", Some(State::Added)),
            ("gone", Some(State::Modified)),
            ("to.rs", Some(State::Renamed)),
            ("not a record", None),
            ("both", Some(State::Conflict)),
            ("notes", Some(State::Untracked)),
            ("notes/a/b.txt", Some(State::Untracked)),
            ("only", Some(State::Untracked)),
            ("target/debug/x", Some(State::Ignored)),
            ("only2", None),
            ("targets", None),
        ] {
            assert_eq!(st.of(path), is, "{path}");
        }
        for (path, within) in [
            ("src", true),
            ("only", true),
            ("both", true),
            ("notes", false),
            ("notes/a", false),
            ("target", false),
            ("new.rs", false),
        ] {
            assert_eq!(st.within(path), within, "{path}");
        }
        assert_eq!(Status::parse(b""), Status::default());
    }

    #[test]
    fn files_taken_out_of_git_but_kept() {
        let gone = |p: &str| format!("1 D. N... 100644 000000 000000 a 0 {p}\0");
        let raw = ["kept.txt", "log.txt", "new/x.rs", "target/y.o", "was"].map(gone);
        let raw = raw.concat() + "? kept.txt\0? new/\0? was/\0! log.txt\0! target/\0";
        let st = Status::parse(raw.as_bytes());
        for (path, is) in [
            ("kept.txt", State::Deleted),
            ("log.txt", State::Deleted),
            ("new", State::Modified),
            ("new/x.rs", State::Deleted),
            ("new/other.rs", State::Untracked),
            ("target", State::Modified),
            ("target/y.o", State::Deleted),
            ("target/z.o", State::Ignored),
            // A folder in the place of the file.
            ("was", State::Untracked),
        ] {
            assert_eq!(st.of(path), Some(is), "{path}");
        }
    }

    #[test]
    fn deleted_files_by_folder() {
        let raw = "1 .D N... 100644 100644 000000 a a top.rs\0\
            1 D. N... 100644 000000 000000 a 0 src/gone/x.rs\0\
            1 .M N... 100644 100644 100644 a a src/a.rs\0";
        let st = Status::parse(raw.as_bytes());
        let gone = st.deleted();
        assert_eq!(gone.len(), 3);
        assert_eq!(gone[""], BTreeMap::from([("src", true), ("top.rs", false)]));
        assert_eq!(gone["src"], BTreeMap::from([("gone", true)]));
        assert_eq!(gone["src/gone"], BTreeMap::from([("x.rs", false)]));
    }

    #[test]
    fn blame_by_line() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let raw = format!(
            "{b} 2 2 1\nauthor Bo\nauthor-time 5\nsummary two\nfilename f\n\
             {a} 1 1 1\nauthor A\r\x1b\u{202e}l\tx\nauthor-time no\nsummary one\nfilename f\n\
             {a} 3 3 2\nprevious {b} f\nfilename f\n\
             {a} 1 0\n{a} 1 99999999999999999999 1\n{a} 1 2 18446744073709551615\ngarbage\n"
        );
        let blame = Blame::parse(raw.as_bytes());
        let line = |i| {
            let c = blame.line(i)?;
            Some((c.author.as_str(), c.time, c.summary.as_str()))
        };
        assert_eq!(line(0), Some(("Al x", 0, "one")));
        assert_eq!(line(1), Some(("Bo", 5, "two")));
        assert_eq!(line(2), line(0));
        assert_eq!(line(3), line(0));
        assert_eq!(line(4), None);
        assert_eq!(Blame::parse(b"author x\n\0\xff"), Blame::default());
        assert_eq!(one_line(&[b'x'; 999]).len(), 200);
    }
}
