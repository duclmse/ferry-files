//! Replace in folder: what a search listed, changed. Each file is read again and changed only if
//! it's still the one searched and each line listed still reads as it did, so what's written is
//! what was shown. Only the matches' own bytes change: the encoding, a byte order mark, each
//! line's ending and all the rest stay. Writes go through `Device::write`, which backs up; `undo`
//! puts those backups back, over files that haven't changed since.

use super::{Ask, Found, Line, Query, Stamp, show};
use crate::device::{Device, join};
use crate::platform;
use crate::transfer::Progress;
use crate::undo::Undo;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

/// Why a file whose text isn't what was searched is left alone.
const CHANGED: &str = "changed since the search";

/// A search and what takes its matches' place.
#[derive(Debug)]
pub struct Replace {
    query: Query,
    with: String,
    keep_case: bool,
}

/// A file written by a replacement (or by taking one back), and what's needed to put it back.
#[derive(Clone, Debug, PartialEq)]
pub struct Swapped {
    /// An app path on the computer.
    pub path: String,
    /// The file as it was before this write.
    pub backup: String,
    /// The hashes of its bytes as written, and as they were before.
    pub now: [u8; 32],
    pub before: [u8; 32],
}

/// What `on_disk` did.
#[derive(Debug, Default)]
pub struct Report {
    /// Each file changed (its path as found), and how many matches in it.
    pub changed: Vec<(String, usize)>,
    /// Each file left as it was, and why.
    pub left: Vec<(String, String)>,
    /// Stopped before the end, with this many files not looked at.
    pub not_reached: usize,
    /// How to take it back; None when nothing was written.
    pub undo: Option<Undo>,
}

impl Replace {
    /// `ask` as it was searched with; `with` as typed. With a regular expression, $1, $<name>,
    /// $& and $$ in it are filled in, as the editor's Replace does.
    pub fn new(ask: &Ask, with: &str) -> Result<Replace, String> {
        if with.contains(['\n', '\r']) {
            return Err("Replace in folder can't put in a line break.".into());
        }
        Ok(Replace {
            query: Query::new(ask)?,
            with: with.to_string(),
            keep_case: false,
        })
    }

    /// With `keep`, what's put in takes the case of each match: Foo becomes Bar and FOO, BAR.
    pub fn keeping_case(mut self, keep: bool) -> Replace {
        self.keep_case = keep;
        self
    }

    /// `text` with what takes the place of its first `most` matches, and where that is in it.
    fn line(&self, text: &str, most: usize) -> (String, Vec<Range<usize>>, Vec<Range<usize>>) {
        let regex = !self.query.plain;
        let mut out = String::with_capacity(text.len());
        let (mut old, mut new, mut at) = (vec![], vec![], 0);
        for (a, b, with) in self
            .query
            .finder
            .replacements(text, &self.with, regex, self.keep_case)
            .take(most)
        {
            out.push_str(&text[at..a]);
            old.push(a..b);
            new.push(out.len()..out.len() + with.len());
            out.push_str(&with);
            at = b;
        }
        out.push_str(&text[at..]);
        (out, old, new)
    }

    /// `line` as it will be: what's shown of it, and where the new pieces are in that.
    pub fn preview(&self, line: &Line) -> (String, Vec<Range<usize>>) {
        let (after, _, new) = self.line(&line.text, line.matches.len());
        show(&after, new.into_iter())
    }

    /// `text` (a whole file's, as decoded) with the matches of `lines` replaced, and how many
    /// that was. Err when one of those lines no longer reads as it did: nothing is replaced then.
    /// `lines` are in the file's order.
    pub fn text(&self, text: &str, lines: &[Line]) -> Result<(String, usize), String> {
        let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
        let bytes = text.as_bytes();
        let (mut at, mut number, mut copied, mut matches) = (bom, 0, 0, 0);
        let mut out = String::with_capacity(text.len());
        let mut wanted = lines.iter().peekable();
        while let Some(want) = wanted.peek() {
            let end = bytes[at..]
                .iter()
                .position(|&b| b == b'\n' || b == b'\r')
                .map_or(text.len(), |i| at + i);
            if want.number == number {
                let line = &text[at..end];
                if line != &*want.text {
                    return Err(CHANGED.into());
                }
                let (after, old, _) = self.line(line, want.matches.len());
                if !old.iter().eq(want.matches.iter().map(|m| &m.cols)) {
                    return Err(CHANGED.into());
                }
                out.push_str(&text[copied..at]);
                out.push_str(&after);
                copied = end;
                matches += old.len();
                wanted.next();
            }
            if end == text.len() {
                break;
            }
            at = end
                + if bytes[end..].starts_with(b"\r\n") {
                    2
                } else {
                    1
                };
            number += 1;
        }
        if wanted.peek().is_some() {
            return Err(CHANGED.into());
        }
        out.push_str(&text[copied..]);
        Ok((out, matches))
    }

    /// Replaces in the files of `files` (their `lines` the ones to change), found under the
    /// computer's folder `root`, one after another; `stop` is looked at between them. A file
    /// that can't be changed is left as it is and named, and the rest go on. `dev` is the
    /// computer's. Slow: on a background thread.
    pub fn on_disk(
        &self,
        dev: &Device,
        root: &str,
        files: &[Found],
        job: u32,
        stop: &AtomicBool,
        mut progress: impl FnMut(Progress),
    ) -> Report {
        let mut report = Report::default();
        let mut undo = vec![];
        // Files written, by what they were before.
        let mut seen: HashMap<(u64, u64), (String, String)> = HashMap::new();
        let total: u64 = files.iter().map(|f| f.stamp.size).sum();
        let mut done = 0;
        for (i, found) in files.iter().enumerate() {
            if stop.load(Ordering::Relaxed) {
                report.not_reached = files.len() - i;
                break;
            }
            progress(Progress {
                job,
                files_done: i as u32,
                files_total: files.len() as u32,
                bytes_done: done,
                bytes_total: total,
                current: found.path.clone(),
            });
            done += found.stamp.size;
            let path = join(root, &found.path);
            let native = platform::native(&path);
            let id = platform::file_id(&native);
            // Another name of a file written (a hard link) still has the old text, as a write puts
            // a new file under the one name: it's written too. Not where it was written in place.
            if let Some((first, first_path)) = id.and_then(|id| seen.get(&id))
                && platform::file_id(&platform::native(first_path)) == id
            {
                let why = format!("is the same file as {first}, which was dealt with");
                report.left.push((found.path.clone(), why));
                continue;
            }
            match self.file(dev, &path, found) {
                Ok(Some((swapped, matches))) => {
                    if let Some(id) = id {
                        seen.insert(id, (found.path.clone(), path));
                    }
                    undo.push(swapped);
                    report.changed.push((found.path.clone(), matches));
                }
                Ok(None) => {}
                Err(why) => report.left.push((found.path.clone(), why)),
            }
        }
        report.undo = (!undo.is_empty()).then_some(Undo::Replaced { items: undo });
        report
    }

    /// Replaces in one file. None when what comes out is what's there.
    fn file(
        &self,
        dev: &Device,
        path: &str,
        found: &Found,
    ) -> Result<Option<(Swapped, usize)>, String> {
        if found.document {
            return Err("is a document, which is only searched".into());
        }
        if found.unsaved {
            let why = "was searched with changes not saved, which have been saved or closed since";
            return Err(why.into());
        }
        let native = platform::native(path);
        let meta = std::fs::symlink_metadata(&native).map_err(|_| "isn't there any more")?;
        if !meta.is_file() {
            return Err("isn't a file any more".into());
        }
        if Stamp::of(&meta) != found.stamp {
            return Err(CHANGED.into());
        }
        if !platform::writable(&native) {
            return Err("is read-only".into());
        }
        let (data, version) = dev.read(path).map_err(|e| e.to_string())?;
        let label = found.encoding.label();
        let text = found.encoding.decode_as(&data).ok_or_else(|| {
            format!("can't be read as {label} and written back with the same bytes")
        })?;
        let (new, matches) = self.text(&text, &found.lines)?;
        let new = found.encoding.encode(&new).map_err(|at| {
            let c = new[at..].chars().next().unwrap_or_default();
            format!("is {label}, which has no “{c}”")
        })?;
        if new == data {
            return Ok(None);
        }
        let swapped = swap(dev, path, &data, &new, &version)?;
        Ok(Some((swapped, matches)))
    }
}

fn hash(data: &[u8]) -> [u8; 32] {
    *blake3::hash(data).as_bytes()
}

/// Writes `new` over file `path`, which read as `old` at `version`, with a backup of its own.
fn swap(
    dev: &Device,
    path: &str,
    old: &[u8],
    new: &[u8],
    version: &str,
) -> Result<Swapped, String> {
    // Not one kept from a save a moment ago: Undo needs these very bytes.
    dev.backup_anew(path);
    let done = dev
        .write(path, new, Some(version), false)
        .map_err(|e| e.to_string())?;
    let backup = done.backup.ok_or("was written without a backup")?;
    Ok(Swapped {
        path: path.to_string(),
        backup,
        now: hash(new),
        before: hash(old),
    })
}

/// A file `put_back` left as it is, and why.
pub(crate) struct Left {
    pub item: Swapped,
    pub why: String,
}

/// Puts each file of `items` back as it was. One edited since is left as it is. Returns what was
/// written (to do it again with) and what was left. Slow: on a background thread.
pub(crate) fn put_back(dev: &Device, items: &[Swapped]) -> (Vec<Swapped>, Vec<Left>) {
    let (mut done, mut left) = (vec![], vec![]);
    for item in items.iter().rev() {
        let one = || -> Result<Option<Swapped>, String> {
            let native = platform::native(&item.path);
            let there = std::fs::symlink_metadata(&native).is_ok_and(|m| m.is_file());
            if !there {
                return Err("isn't there any more".into());
            }
            let (data, version) = dev.read(&item.path).map_err(|e| e.to_string())?;
            let is = hash(&data);
            if is == item.before {
                return Ok(None);
            }
            if is != item.now {
                return Err("was edited since".into());
            }
            let old = std::fs::read(&item.backup)
                .ok()
                .filter(|old| hash(old) == item.before)
                .ok_or("has no backup to put back any more")?;
            if !platform::writable(&native) {
                return Err("is read-only".into());
            }
            swap(dev, &item.path, &data, &old, &version).map(Some)
        };
        match one() {
            Ok(swapped) => done.extend(swapped),
            Err(why) => left.push(Left {
                item: item.clone(),
                why,
            }),
        }
    }
    (done, left)
}

#[cfg(test)]
mod tests;
