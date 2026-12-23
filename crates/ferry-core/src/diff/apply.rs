//! A patch checked against a folder and put into it, as `patch -p1` (or `git apply`) would: each
//! hunk found where its header says or a little way off, never with lines it doesn't name. A
//! file's whole text before and after, for showing every line of it rather than the hunks.

use super::patch::{FilePatch, Patch, Status, hunk_head};
use super::{Kind, Row};
use crate::device::{Device, dirname, join};

/// A hunk as it's put in: the line it starts at in the old text (from 1; for a hunk that only
/// adds, the line after which it adds), and its lines before and after.
#[derive(Debug, PartialEq)]
struct Hunk {
    start: usize,
    old: Vec<String>,
    new: Vec<String>,
}

fn hunks(f: &FilePatch) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = vec![];
    for r in &f.rows {
        match r {
            Row::Hunk(h) => {
                let start = hunk_head(h).map_or(1, |(os, ..)| os);
                out.push(Hunk {
                    start,
                    old: vec![],
                    new: vec![],
                });
            }
            Row::Line { kind, text, .. } => {
                let Some(h) = out.last_mut() else { continue };
                if *kind != Kind::Added {
                    h.old.push(text.clone());
                }
                if *kind != Kind::Gone {
                    h.new.push(text.clone());
                }
            }
            _ => {}
        }
    }
    out
}

/// `text` with `f`'s hunks put in (`reverse`: taken out). Err says which hunk didn't fit.
pub fn apply(text: &str, f: &FilePatch, reverse: bool) -> Result<String, String> {
    let crlf = text.contains("\r\n");
    let ends = text.ends_with('\n');
    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut out: Vec<String> = vec![];
    let mut at = 0usize;
    // How far the hunks so far were from where their headers said.
    let mut drift: isize = 0;
    for (n, h) in hunks(f).iter().enumerate() {
        let (old, new) = if reverse {
            (&h.new, &h.old)
        } else {
            (&h.old, &h.new)
        };
        // A hunk that only adds after line 5 has "-5,0": it goes in at index 5.
        let want = if old.is_empty() {
            h.start
        } else {
            h.start.saturating_sub(1)
        };
        let want = (want as isize + drift).max(0) as usize;
        let fits = |p: usize| {
            p >= at
                && p + old.len() <= lines.len()
                && lines[p..p + old.len()]
                    .iter()
                    .zip(old.iter())
                    .all(|(a, b)| *a == b.strip_suffix('\r').unwrap_or(b))
        };
        let found = if old.is_empty() {
            Some(want.clamp(at, lines.len()))
        } else {
            (0..=lines.len()).find_map(|d| {
                [want.checked_sub(d), want.checked_add(d)]
                    .into_iter()
                    .flatten()
                    .find(|&p| fits(p))
            })
        };
        let Some(p) = found else {
            return Err(format!(
                "Part {} (at line {}) doesn't match the file.",
                n + 1,
                h.start
            ));
        };
        drift = p as isize - (want as isize - drift);
        out.extend(lines[at..p].iter().map(|l| l.to_string()));
        out.extend(new.iter().cloned());
        at = p + old.len();
    }
    out.extend(lines[at..].iter().map(|l| l.to_string()));
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut s = out.join(eol);
    if !s.is_empty() && (ends || text.is_empty()) {
        s.push_str(eol);
    }
    Ok(s)
}

/// Where a patch's file stands in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The patch can be put in.
    Applies,
    /// It's in already: taking it out would work.
    Applied,
    /// Neither: why not.
    Conflicts(String),
}

/// The file's path in `dir` before the change (its old name, for one renamed).
pub fn old_path(dir: &str, f: &FilePatch) -> String {
    match &f.status {
        Status::Renamed(from) => join(dir, from),
        _ => join(dir, &f.name),
    }
}

/// Reads `path` as text: None when there's no such file.
fn read_text(dev: &Device, path: &str) -> Result<Option<String>, String> {
    match dev.stat(path).map_err(|e| e.to_string())? {
        None => Ok(None),
        Some(e) if e.dir => Err(format!("{} is a folder.", f_name(path))),
        Some(e) => {
            let b = dev.read_range(path, 0, e.size).map_err(|e| e.to_string())?;
            String::from_utf8(b)
                .map(Some)
                .map_err(|_| format!("{} isn't text.", f_name(path)))
        }
    }
}

fn f_name(path: &str) -> &str {
    crate::device::basename(path)
}

/// Where `f` stands, given the text now at its old path and at its new one (None: no file).
pub fn state(f: &FilePatch, at_old: Option<&str>, at_new: Option<&str>) -> State {
    let renamed = matches!(f.status, Status::Renamed(_));
    match (&f.status, at_old, at_new) {
        (Status::Binary, ..) => State::Conflicts("A binary file: Ferry can't put it in.".into()),
        (Status::Added, _, None) => State::Applies,
        (Status::Added, _, Some(now)) => match apply("", f, false) {
            Ok(t) if t == now => State::Applied,
            _ => State::Conflicts("There's a file of that name already.".into()),
        },
        (Status::Deleted, None, _) => State::Applied,
        (Status::Deleted, Some(now), _) => match apply(now, f, false) {
            Ok(t) if t.is_empty() => State::Applies,
            _ => State::Conflicts("The file isn't as the patch deletes it.".into()),
        },
        // Renamed already: the new name has it, put in or not.
        (_, None, Some(now)) if renamed => match apply(now, f, true) {
            Ok(_) => State::Applied,
            Err(why) => State::Conflicts(why),
        },
        (_, None, _) => State::Conflicts("There's no such file in this folder.".into()),
        (_, Some(now), _) => {
            if apply(now, f, false).is_ok() {
                State::Applies
            } else if apply(now, f, true).is_ok() {
                State::Applied
            } else {
                // Say why putting it in fails.
                State::Conflicts(apply(now, f, false).err().unwrap_or_default())
            }
        }
    }
}

/// Each file's state in `dir`, and its whole text before and after the change when the file is
/// there to say (for showing every line).
pub struct Checked {
    pub state: State,
    pub whole: Option<(String, String)>,
}

/// Checks each of the patch's files against `dir` on `dev`.
pub fn check(dev: &Device, dir: &str, p: &Patch) -> Vec<Checked> {
    p.files
        .iter()
        .map(|f| {
            let old = read_text(dev, &old_path(dir, f));
            let new = if matches!(f.status, Status::Renamed(_)) {
                read_text(dev, &join(dir, &f.name))
            } else {
                old.clone()
            };
            let (old, new) = match (old, new) {
                (Ok(o), Ok(n)) => (o, n),
                (Err(why), _) | (_, Err(why)) => {
                    return Checked {
                        state: State::Conflicts(why),
                        whole: None,
                    };
                }
            };
            let state = state(f, old.as_deref(), new.as_deref());
            let whole = match (&state, &f.status) {
                (_, Status::Binary) => None,
                (State::Applies, _) => {
                    let before = old.unwrap_or_default();
                    apply(&before, f, false).ok().map(|after| (before, after))
                }
                (State::Applied, _) => {
                    let after = new.or(old).unwrap_or_default();
                    apply(&after, f, true).ok().map(|before| (before, after))
                }
                _ => None,
            };
            Checked { state, whole }
        })
        .collect()
}

/// The folder a patch found in `dir` applies to: `dir`, or the nearest folder above it where
/// its files are (a patch kept in a subfolder of its project), up to four up.
pub fn folder_for(dev: &Device, dir: &str, p: &Patch) -> String {
    let wanted: Vec<&FilePatch> = p
        .files
        .iter()
        .filter(|f| !matches!(f.status, Status::Added | Status::Binary))
        .collect();
    if wanted.is_empty() {
        return dir.to_string();
    }
    let mut at = dir.to_string();
    for _ in 0..5 {
        if wanted
            .iter()
            .any(|f| dev.stat(&old_path(&at, f)).ok().flatten().is_some())
        {
            return at;
        }
        let up = dirname(&at);
        if up == at {
            break;
        }
        at = up;
    }
    dir.to_string()
}

/// Creates the folders `path`'s file goes in, as needed.
fn make_folders(dev: &Device, path: &str) -> Result<(), String> {
    let parent = dirname(path);
    if parent == path || dev.stat(&parent).map_err(|e| e.to_string())?.is_some() {
        return Ok(());
    }
    make_folders(dev, &parent)?;
    dev.mkdir(&parent).map_err(|e| e.to_string())
}

/// Puts the patch into `dir` (`reverse`: takes it out), file by file. Files are checked first and
/// nothing is changed unless every one of them can be; a file replaced or deleted keeps a backup,
/// as any change does. Gives what was done, a line a file.
pub fn put(dev: &Device, dir: &str, p: &Patch, reverse: bool) -> Result<Vec<String>, String> {
    let checked = check(dev, dir, p);
    let want = if reverse {
        State::Applied
    } else {
        State::Applies
    };
    for (f, c) in p.files.iter().zip(&checked) {
        if c.state != want {
            let why = match &c.state {
                State::Conflicts(why) => why.clone(),
                State::Applied => "It's in already.".into(),
                State::Applies => "It isn't in.".into(),
            };
            return Err(format!("{}: {why}", f.name));
        }
    }
    let mut done = vec![];
    for (f, c) in p.files.iter().zip(checked) {
        let Some((before, after)) = c.whole else {
            continue;
        };
        let (old_at, new_at) = (old_path(dir, f), join(dir, &f.name));
        // Which path holds the file before this, and which after.
        let (from, to, text) = if reverse {
            (new_at, old_at, before)
        } else {
            (old_at, new_at, after)
        };
        let gone = matches!(
            (&f.status, reverse),
            (Status::Deleted, false) | (Status::Added, true)
        );
        let fail = |e: crate::device::DevError| format!("{}: {e}", f.name);
        if gone {
            dev.remove(&from).map_err(fail)?;
            done.push(format!("Deleted {}", f.name));
            continue;
        }
        make_folders(dev, &to)?;
        let created = dev.stat(&to).map_err(fail)?.is_none();
        dev.write(&to, text.as_bytes(), None, false).map_err(fail)?;
        if from != to && dev.stat(&from).map_err(fail)?.is_some() {
            dev.remove(&from).map_err(fail)?;
            done.push(format!("Renamed {} to {}", f_name(&from), f.name));
        } else if created {
            done.push(format!("Added {}", f.name));
        } else {
            done.push(format!("Changed {}", f.name));
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::patch::parse;

    const P: &str = "--- a/a.txt\n+++ b/a.txt\n@@ -2,3 +2,3 @@\n b\n-c\n+C\n d\n";

    #[test]
    fn a_hunk_goes_in_where_it_fits_and_comes_out_again() {
        let f = &parse(P).files[0];
        let text = "a\nb\nc\nd\ne\n";
        let after = apply(text, f, false).unwrap();
        assert_eq!(after, "a\nb\nC\nd\ne\n");
        assert_eq!(apply(&after, f, true).unwrap(), text);
        // Lines added above it: found a little further down.
        let moved = format!("x\ny\n{text}");
        assert_eq!(apply(&moved, f, false).unwrap(), format!("x\ny\n{after}"));
        assert_eq!(state(f, Some(text), Some(text)), State::Applies);
        assert_eq!(state(f, Some(&after), Some(&after)), State::Applied);
        assert!(matches!(
            state(f, Some("q\n"), Some("q\n")),
            State::Conflicts(_)
        ));
        // CRLF stays CRLF.
        assert_eq!(
            apply("a\r\nb\r\nc\r\nd\r\n", f, false).unwrap(),
            "a\r\nb\r\nC\r\nd\r\n"
        );
    }

    #[test]
    fn added_and_deleted_files() {
        let p = parse("--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n");
        let f = &p.files[0];
        assert_eq!(apply("", f, false).unwrap(), "one\ntwo\n");
        assert_eq!(state(f, None, None), State::Applies);
        assert_eq!(state(f, None, Some("one\ntwo\n")), State::Applied);
        let p = parse("--- a/g.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-bye\n");
        let f = &p.files[0];
        assert_eq!(state(f, Some("bye\n"), Some("bye\n")), State::Applies);
        assert_eq!(state(f, None, None), State::Applied);
    }

    #[test]
    fn put_in_a_folder_and_taken_out() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("proj");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "a\nb\nc\nd\ne\n").unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let dir = crate::platform::app_path(&dir);
        let p = parse(&format!(
            "{P}--- /dev/null\n+++ b/new/n.txt\n@@ -0,0 +1 @@\n+hi\n"
        ));
        // A patch kept in a subfolder applies to the folder above.
        assert_eq!(folder_for(&dev, &format!("{dir}/sub"), &p), dir);
        let done = put(&dev, &dir, &p, false).unwrap();
        assert_eq!(done, ["Changed a.txt", "Added new/n.txt"]);
        assert_eq!(
            std::fs::read_to_string(crate::platform::native(&format!("{dir}/a.txt"))).unwrap(),
            "a\nb\nC\nd\ne\n"
        );
        assert!(
            put(&dev, &dir, &p, false)
                .unwrap_err()
                .contains("in already")
        );
        put(&dev, &dir, &p, true).unwrap();
        assert_eq!(
            std::fs::read_to_string(crate::platform::native(&format!("{dir}/a.txt"))).unwrap(),
            "a\nb\nc\nd\ne\n"
        );
        assert!(!crate::platform::native(&format!("{dir}/new/n.txt")).exists());
    }
}
