//! A text's lines against what the last commit has, for the editor's gutter: added, edited, or
//! with lines removed beside them, and which line of the commit's each one is, for blame.

use crate::encoding::Encoding;
use similar::{Algorithm, DiffOp};
use std::time::{Duration, Instant};

/// How a line differs from the commit's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Added,
    Edited,
}

/// What a line of the text is to the commit's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Line {
    /// The commit's line it's the same as (from 0).
    pub old: Option<usize>,
    pub mark: Option<Mark>,
    /// Lines of the commit's are gone from just above it, or (the last line only) below it.
    pub removed_above: bool,
    pub removed_below: bool,
}

impl Line {
    fn removed(&self) -> bool {
        self.removed_above || self.removed_below
    }
}

/// The commit's text, a line at a time, as the editor would show it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Base {
    pub lines: Vec<String>,
    /// Which line (from 0) each of `lines` is in the file as git counts them, by its `\n` bytes:
    /// lines ended by a CR alone are one to git, and UTF-16 can have that byte in a character.
    pub git_line: Vec<usize>,
}

/// The commit's `bytes` as lines, read as the editor reads the file (in `encoding`, or what the
/// bytes say when that can't be it): no byte order mark, and any line ending the same, so a file
/// checked out with other endings isn't all changed. None when they aren't text, or stand for a
/// file kept elsewhere (Git LFS).
pub fn base(bytes: Vec<u8>, encoding: Encoding) -> Option<Base> {
    if bytes.starts_with(b"version https://git-lfs.github.com/spec/") {
        return None;
    }
    let wide = |e| matches!(e, Encoding::Utf16Le | Encoding::Utf16Be);
    let guess = Encoding::guess(&bytes, false);
    // UTF-8 bytes can pass for UTF-16: the commit's file is then in what they say (git's
    // `working-tree-encoding` keeps UTF-8).
    let same = (!wide(encoding) || guess == Some(encoding))
        .then(|| encoding.decode_as(&bytes))
        .flatten();
    let (text, encoding) = match same {
        Some(text) if guess.is_some() => (text, encoding),
        _ => Encoding::decode(bytes)?,
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut base = Base::default();
    let mut git = 0;
    for piece in text.split_inclusive('\n') {
        // The `\n` bytes the piece holds: one, but for UTF-16.
        let ends = if wide(encoding) {
            let bytes = encoding.encode(piece).unwrap_or_default();
            bytes.iter().filter(|b| **b == b'\n').count()
        } else {
            usize::from(piece.ends_with('\n'))
        };
        let at = git + ends.saturating_sub(1);
        git += ends;
        let line = piece.strip_suffix('\n').unwrap_or(piece);
        let line = line.strip_suffix('\r').unwrap_or(line);
        for l in line.split('\r') {
            base.lines.push(l.to_string());
            base.git_line.push(at);
        }
    }
    Some(base)
}

/// What each of `now`'s lines is to `base`'s (`Base::lines`), one for each. A last empty line
/// is the end of the one before it, not a line: a final line break makes no difference. Two big,
/// very different texts settle for a rougher answer after a second or so.
pub fn compare(base: &[String], now: &[String]) -> Vec<Line> {
    let mut out = vec![Line::default(); now.len()];
    let count = now.len() - usize::from(now.last().is_some_and(String::is_empty));
    let new: Vec<&str> = now[..count].iter().map(String::as_str).collect();
    let old: Vec<&str> = base.iter().map(String::as_str).collect();
    // Most of the file is as it was: only what's between the ends that match is compared.
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    for (i, line) in out.iter_mut().take(start).enumerate() {
        line.old = Some(i);
    }
    for k in 1..=end {
        out[count - k].old = Some(old.len() - k);
    }
    let ops = similar::capture_diff_slices_deadline(
        Algorithm::Patience,
        &old[start..old.len() - end],
        &new[start..count - end],
        Some(Instant::now() + Duration::from_secs(1)),
    );
    // Changes that touch are one: lines gone and put in at the same place are edited.
    let (mut gone, mut added) = (0, 0);
    let mut at = 0;
    let change = |out: &mut Vec<Line>, at: usize, gone: usize, added: usize| {
        let mark = if gone == 0 { Mark::Added } else { Mark::Edited };
        for l in &mut out[at..at + added] {
            l.mark = Some(mark);
        }
        if gone > 0 && added == 0 {
            match out.get_mut(at) {
                Some(l) => l.removed_above = true,
                None => {
                    if let Some(l) = out.last_mut() {
                        l.removed_below = true;
                    }
                }
            }
        }
    };
    for op in ops {
        match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                change(&mut out, at, gone, added);
                (gone, added) = (0, 0);
                for k in 0..len {
                    out[start + new_index + k].old = Some(start + old_index + k);
                }
                at = start + new_index + len;
            }
            DiffOp::Delete {
                old_len, new_index, ..
            } => {
                if gone + added == 0 {
                    at = start + new_index;
                }
                gone += old_len;
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                if gone + added == 0 {
                    at = start + new_index;
                }
                added += new_len;
            }
            DiffOp::Replace {
                old_len,
                new_index,
                new_len,
                ..
            } => {
                if gone + added == 0 {
                    at = start + new_index;
                }
                gone += old_len;
                added += new_len;
            }
        }
    }
    change(&mut out, at, gone, added);
    out
}

/// The line the change after `from` starts at (`back`: the one before), going round at the ends;
/// None without changes.
pub fn step(lines: &[Line], from: usize, back: bool) -> Option<usize> {
    let starts = |i: &usize| {
        let i = *i;
        let begins = lines[i].mark.is_some() && (i == 0 || lines[i - 1].mark.is_none());
        begins || lines[i].removed()
    };
    let mut all = (0..lines.len()).filter(starts);
    if back {
        let before = all.clone().take_while(|&i| i < from).last();
        before.or_else(|| all.next_back())
    } else {
        all.clone().find(|&i| i > from).or_else(|| all.next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(t: &str) -> Vec<String> {
        t.split('\n').map(str::to_string).collect()
    }

    fn read(t: &[u8], e: Encoding) -> Base {
        base(t.to_vec(), e).unwrap()
    }

    /// Each line as "+" (added), "~" (edited) or "=" and the commit's line; "^" and "_" for
    /// lines gone above and below.
    fn told(old: &str, new: &str) -> String {
        let old = read(old.as_bytes(), Encoding::Utf8);
        let out: Vec<String> = compare(&old.lines, &lines(new))
            .iter()
            .map(|l| {
                let mut s = match (l.mark, l.old) {
                    (Some(Mark::Added), None) => "+".into(),
                    (Some(Mark::Edited), None) => "~".into(),
                    (None, Some(o)) => format!("={o}"),
                    (None, None) => ".".into(),
                    bad => panic!("{bad:?}"),
                };
                if l.removed_above {
                    s.insert(0, '^');
                }
                if l.removed_below {
                    s.push('_');
                }
                s
            })
            .collect();
        out.join(" ")
    }

    #[test]
    fn lines_added_edited_and_gone() {
        assert_eq!(told("a\nb\nc\n", "a\nb\nc\n"), "=0 =1 =2 .");
        // A final line break, more or less, is no change.
        assert_eq!(told("a\nb\n", "a\nb"), "=0 =1");
        assert_eq!(told("a\nb", "a\nb\n"), "=0 =1 .");
        assert_eq!(told("a\nb\n", "a\nx\nb\nc\n"), "=0 + =1 + .");
        assert_eq!(told("a\nb\nc\n", "a\nB\nc\n"), "=0 ~ =2 .");
        assert_eq!(told("a\nb\nc\n", "a\nx\ny\nc\n"), "=0 ~ ~ =2 .");
        assert_eq!(told("a\nb\nc\n", "a\nc\n"), "=0 ^=2 .");
        assert_eq!(told("a\nb\nc\n", "b\nc\n"), "^=1 =2 .");
        assert_eq!(told("a\nb\nc\n", "a\nb\n"), "=0 =1 ^.");
        assert_eq!(told("a\nb\nc", "a\nb"), "=0 =1_");
        assert_eq!(told("a\nb\n", ""), "^.");
        assert_eq!(told("", "a\n"), "+ .");
        assert_eq!(told("", ""), ".");
        assert_eq!(told("\n", "\n"), "=0 .");
    }

    #[test]
    fn going_from_change_to_change() {
        let old = read(b"a\nb\nc\nd\ne\nf\n", Encoding::Utf8);
        let m = compare(&old.lines, &lines("x\ny\nb\nc\ne\nf\nz\n"));
        // Added and edited at 0 and 1, gone above line 4, added at 6.
        assert_eq!(step(&m, 0, false), Some(4));
        assert_eq!(step(&m, 4, false), Some(6));
        assert_eq!(step(&m, 6, false), Some(0));
        assert_eq!(step(&m, 0, true), Some(6));
        assert_eq!(step(&m, 5, true), Some(4));
        assert_eq!(step(&m, 1, true), Some(0));
        assert_eq!(step(&compare(&old.lines, &old.lines), 0, false), None);
    }

    #[test]
    fn the_commits_text_as_the_editor_shows_it() {
        let want = ["é", "b"].map(String::from).to_vec();
        for (bytes, e) in [
            (&b"\xEF\xBB\xBF\xC3\xA9\r\nb\r\n"[..], Encoding::Utf8),
            (b"\xE9\nb\n", Encoding::Latin1),
            (b"\xFF\xFE\xE9\0\r\0\n\0b\0\n\0", Encoding::Utf16Le),
            (b"\xFE\xFF\0\xE9\0\n\0b", Encoding::Utf16Be),
            // Kept in the commit as UTF-8, whatever the file is in the folder.
            (b"\xC3\xA9\nb\n", Encoding::Utf16Le),
        ] {
            let got = read(bytes, e);
            assert_eq!(got.lines, want, "{e:?}");
            assert_eq!(got.git_line, [0, 1], "{e:?}");
        }
        // To git, lines ended by a CR alone are one.
        let cr = read(b"a\rb\r\nc\n", Encoding::Utf8);
        assert_eq!(cr.lines, ["a", "b", "c"]);
        assert_eq!(cr.git_line, [0, 0, 1]);
        // U+0A0A has two of git's line ends in it.
        let wide = Encoding::Utf16Le.encode("\u{a0a} \nb\n").unwrap();
        assert_eq!(read(&wide, Encoding::Utf16Le).git_line, [2, 3]);
        assert_eq!(
            base(b"\x89PNG\r\n\x1a\n\0\0\0".to_vec(), Encoding::Utf8),
            None
        );
        let lfs = b"version https://git-lfs.github.com/spec/v1\noid sha256:0\n";
        assert_eq!(base(lfs.to_vec(), Encoding::Utf8), None);
    }
}
