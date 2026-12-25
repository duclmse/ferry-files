//! What `git status --porcelain=v2 -z` says, by path. ferry-core's `git` runs it.
//!
//! After rustyfiles (`rf-win/src/git.rs`), MIT, Copyright (c) 2026 Özer Güzel (gelenmedya): the
//! notice is in `licenses/rustyfiles-LICENSE.txt`.

use std::collections::HashMap;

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
    /// The state of the item at `path`; None: unchanged.
    pub fn of(&self, path: &str) -> Option<State> {
        if let Some(s) = self.files.get(path).or_else(|| self.dirs.get(path)) {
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
            let path = path.unwrap_or_default().trim_end_matches('/');
            if path.is_empty() {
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
        assert_eq!(Status::parse(b""), Status::default());
    }
}
