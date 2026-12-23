//! A patch file read for showing: `diff -u`'s and `git diff`'s (and `git format-patch`'s, with
//! its message before the changes). Each file changed, with its hunks' lines numbered on both
//! sides, as `diff::lines` gives a comparison. What isn't part of a change (a message, a
//! signature) is kept as the patch's words, not taken for lines.

use super::{Kind, Row};

/// What a patch does to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Changed,
    Added,
    Deleted,
    /// Renamed (or copied) from this name, changed or not.
    Renamed(String),
    /// A binary file: no lines to show.
    Binary,
}

/// One file of a patch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePatch {
    /// Its name after the change (before, when deleted).
    pub name: String,
    pub status: Status,
    pub rows: Vec<Row>,
    pub added: usize,
    pub gone: usize,
}

/// A patch: the words before its first file (a commit's message) and its files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Patch {
    pub intro: Vec<String>,
    pub files: Vec<FilePatch>,
}

impl Patch {
    pub fn added(&self) -> usize {
        self.files.iter().map(|f| f.added).sum()
    }
    pub fn gone(&self) -> usize {
        self.files.iter().map(|f| f.gone).sum()
    }
}

/// Whether a file of this name is a patch.
pub fn is_patch(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".patch") || lower.ends_with(".diff") || lower.ends_with(".rej")
}

/// A name as `---` and `+++` give it: without git's `a/` or `b/`, its tab and date after, or
/// None for /dev/null.
fn path_of(s: &str, git: bool) -> Option<String> {
    let s = s.split('\t').next().unwrap_or(s).trim_end();
    let s = s
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s);
    if s == "/dev/null" {
        return None;
    }
    let s = if git {
        s.strip_prefix("a/")
            .or_else(|| s.strip_prefix("b/"))
            .unwrap_or(s)
    } else {
        s
    };
    Some(s.to_string())
}

/// `@@ -12,5 +12,6 @@ …`: where the hunk starts on each side and how many lines it has.
pub fn hunk_head(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |r: &str| -> Option<(usize, usize)> {
        match r.split_once(',') {
            Some((a, n)) => Some((a.parse().ok()?, n.parse().ok()?)),
            None => Some((r.parse().ok()?, 1)),
        }
    };
    let (os, on) = range(old)?;
    let (ns, nn) = range(new)?;
    Some((os, on, ns, nn))
}

/// A file being read: its names as given so far.
#[derive(Default)]
struct Open {
    old: Option<String>,
    new: Option<String>,
    added_file: bool,
    deleted_file: bool,
    renamed_from: Option<String>,
    binary: bool,
    rows: Vec<Row>,
    added: usize,
    gone: usize,
}

impl Open {
    fn done(self) -> FilePatch {
        let name = self
            .new
            .clone()
            .filter(|_| !self.deleted_file)
            .or(self.old.clone())
            .unwrap_or_else(|| "(a file)".into());
        let status = if self.binary {
            Status::Binary
        } else if self.added_file || (self.old.is_none() && self.new.is_some()) {
            Status::Added
        } else if self.deleted_file || (self.new.is_none() && self.old.is_some()) {
            Status::Deleted
        } else if let Some(from) = self.renamed_from.clone() {
            Status::Renamed(from)
        } else {
            Status::Changed
        };
        let mut rows = self.rows;
        if self.binary && rows.is_empty() {
            rows.push(Row::Note("A binary file: no lines to show.".into()));
        }
        FilePatch {
            name,
            status,
            rows,
            added: self.added,
            gone: self.gone,
        }
    }
}

/// Reads a patch. Never fails: what isn't a change is left out, or kept as words.
pub fn parse(text: &str) -> Patch {
    let mut patch = Patch::default();
    let mut open: Option<Open> = None;
    let mut git = false;
    // In a hunk: the lines still to come on each side, and the next line numbers.
    let mut left = (0usize, 0usize);
    let mut at = (0usize, 0usize);
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if left.0 > 0 || left.1 > 0 {
            let f = open.as_mut().expect("a hunk is in a file");
            let (kind, text) = match line.as_bytes().first() {
                Some(b'+') => (Kind::Added, &line[1..]),
                Some(b'-') => (Kind::Gone, &line[1..]),
                Some(b' ') => (Kind::Same, &line[1..]),
                // A blank context line whose space was trimmed away.
                None => (Kind::Same, ""),
                Some(b'\\') => {
                    f.rows.push(Row::Note(line[1..].trim().to_string()));
                    continue;
                }
                _ => {
                    // The hunk ended sooner than it said.
                    left = (0, 0);
                    i -= 1;
                    continue;
                }
            };
            let (old, new) = match kind {
                Kind::Same => {
                    left = (left.0.saturating_sub(1), left.1.saturating_sub(1));
                    at = (at.0 + 1, at.1 + 1);
                    (Some(at.0 - 1), Some(at.1 - 1))
                }
                Kind::Gone => {
                    f.gone += 1;
                    left.0 = left.0.saturating_sub(1);
                    at.0 += 1;
                    (Some(at.0 - 1), None)
                }
                Kind::Added => {
                    f.added += 1;
                    left.1 = left.1.saturating_sub(1);
                    at.1 += 1;
                    (None, Some(at.1 - 1))
                }
            };
            f.rows.push(Row::Line {
                kind,
                old,
                new,
                text: text.to_string(),
            });
            // "\ No newline at end of file" comes after the hunk's last line.
            if left == (0, 0) && lines.get(i).is_some_and(|l| l.starts_with('\\')) {
                f.rows.push(Row::Note(lines[i][1..].trim().to_string()));
                i += 1;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            patch.files.extend(open.take().map(Open::done));
            git = true;
            let mut o = Open::default();
            // "a/x b/x": the names, until --- and +++ say better.
            if let Some((a, b)) = rest.split_once(" b/") {
                o.old = path_of(a, true);
                o.new = path_of(&format!("b/{b}"), true);
            }
            open = Some(o);
            continue;
        }
        if line.starts_with("--- ") && lines.get(i).is_some_and(|n| n.starts_with("+++ ")) {
            // A plain diff's file starts here; a git one's goes on.
            let keep_open = open.as_ref().is_some_and(|o| git && o.rows.is_empty());
            if !keep_open {
                patch.files.extend(open.take().map(Open::done));
                open = Some(Open::default());
            }
            let o = open.as_mut().expect("just made");
            // a/ and b/ before the names (or /dev/null for one of them): git's way of naming.
            let (a, b) = (&line[4..], &lines[i][4..]);
            let git_names = git
                || ((a.starts_with("a/") || a.starts_with("/dev/null"))
                    && (b.starts_with("b/") || b.starts_with("/dev/null")));
            o.old = path_of(&line[4..], git_names);
            o.new = path_of(&lines[i][4..], git_names);
            i += 1;
            continue;
        }
        if let (Some(o), Some((os, on, ns, nn))) = (open.as_mut(), hunk_head(line)) {
            let tail = line.splitn(3, "@@").nth(2).unwrap_or("").trim();
            o.rows.push(Row::Hunk(if tail.is_empty() {
                format!("@@ -{os},{on} +{ns},{nn} @@")
            } else {
                format!("@@ -{os},{on} +{ns},{nn} @@ {tail}")
            }));
            left = (on, nn);
            at = (os, ns);
            continue;
        }
        if let Some(o) = open.as_mut().filter(|o| o.rows.is_empty() || o.binary) {
            if line.starts_with("new file mode") {
                o.added_file = true;
                continue;
            }
            if line.starts_with("deleted file mode") {
                o.deleted_file = true;
                continue;
            }
            if let Some(from) = line
                .strip_prefix("rename from ")
                .or_else(|| line.strip_prefix("copy from "))
            {
                o.renamed_from = Some(from.to_string());
                continue;
            }
            if let Some(to) = line
                .strip_prefix("rename to ")
                .or_else(|| line.strip_prefix("copy to "))
            {
                o.new = Some(to.to_string());
                continue;
            }
            if line.starts_with("Binary files ") || line == "GIT binary patch" {
                o.binary = true;
                continue;
            }
            if [
                "index ",
                "similarity index",
                "dissimilarity index",
                "old mode",
                "new mode",
            ]
            .iter()
            .any(|p| line.starts_with(p))
            {
                continue;
            }
        }
        // Before any file: the patch's own words (a commit's message).
        if patch.files.is_empty() && open.is_none() {
            patch.intro.push(line.to_string());
        }
    }
    patch.files.extend(open.take().map(Open::done));
    // Blank lines around the message don't count.
    while patch.intro.last().is_some_and(|l| l.trim().is_empty()) {
        patch.intro.pop();
    }
    while patch.intro.first().is_some_and(|l| l.trim().is_empty()) {
        patch.intro.remove(0);
    }
    patch
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIT: &str = "From 1234 Mon Sep 17 00:00:00 2001
From: Someone <a@b.c>
Subject: [PATCH] Say hello

---
 src/main.rs | 3 ++-
 2 files changed

diff --git a/src/main.rs b/src/main.rs
index 83db48f..bf269f4 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,3 +1,4 @@ fn main
 fn main() {
-    println!(\"hi\");
+    println!(\"hello\");
+    println!(\"world\");
 }
\\ No newline at end of file
diff --git a/old.txt b/new.txt
similarity index 90%
rename from old.txt
rename to new.txt
diff --git a/logo.png b/logo.png
new file mode 100644
Binary files /dev/null and b/logo.png differ
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
--
2.40.0
";

    #[test]
    fn a_git_patch_is_read_file_by_file() {
        let p = parse(GIT);
        assert_eq!(p.intro[0], "From 1234 Mon Sep 17 00:00:00 2001");
        assert!(
            p.intro
                .iter()
                .any(|l| l.contains("Subject: [PATCH] Say hello"))
        );
        let names: Vec<(&str, &Status)> = p
            .files
            .iter()
            .map(|f| (f.name.as_str(), &f.status))
            .collect();
        assert_eq!(
            names,
            [
                ("src/main.rs", &Status::Changed),
                ("new.txt", &Status::Renamed("old.txt".into())),
                ("logo.png", &Status::Binary),
                ("gone.txt", &Status::Deleted),
            ]
        );
        let main = &p.files[0];
        assert_eq!((main.added, main.gone), (2, 1));
        assert_eq!(main.rows[0], Row::Hunk("@@ -1,3 +1,4 @@ fn main".into()));
        assert_eq!(
            main.rows[2],
            Row::Line {
                kind: Kind::Gone,
                old: Some(2),
                new: None,
                text: "    println!(\"hi\");".into()
            }
        );
        assert_eq!(
            main.rows[4],
            Row::Line {
                kind: Kind::Added,
                old: None,
                new: Some(3),
                text: "    println!(\"world\");".into()
            }
        );
        assert_eq!(
            main.rows.last(),
            Some(&Row::Note("No newline at end of file".into()))
        );
        // The signature after the last hunk isn't a line gone.
        assert_eq!((p.files[3].added, p.files[3].gone), (0, 1));
        assert_eq!((p.added(), p.gone()), (2, 2));
    }

    #[test]
    fn a_plain_diff_is_read_too() {
        let p = parse(
            "--- a.txt\t2024-01-01 10:00:00\n+++ a.txt\t2024-01-02 10:00:00\n@@ -5 +5 @@\n-x\n+y\n",
        );
        assert_eq!(p.files.len(), 1);
        assert_eq!(p.files[0].name, "a.txt");
        assert_eq!(p.files[0].rows.len(), 3);
        assert!(p.intro.is_empty());
        assert!(is_patch("fix.PATCH") && is_patch("a.diff") && !is_patch("a.txt"));
    }
}
