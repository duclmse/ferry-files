//! What git says of the files in the Editor's tree: their names' colours, the letters at the end
//! of their rows, and the rows of deleted ones.

use super::*;
use ferry_core::git::{self, Stamp, State, Status};
use std::collections::BTreeMap;
use std::time::Duration;

/// How often it's looked at whether git staged, committed or checked something out.
const LOOK: Duration = Duration::from_secs(3);

/// The repositories the folders shown are in, by their top folder.
#[derive(Default)]
pub(super) struct Repos {
    all: HashMap<String, (Status, Stamp)>,
    busy: bool,
    /// Asked for again while git ran.
    again: bool,
    /// `look` goes on.
    looking: bool,
    /// Asked for while another view was shown: the Editor asks as it's drawn.
    owed: bool,
}

/// The state's colour.
pub(super) fn colour(s: State, t: Theme) -> gpui::Rgba {
    match s {
        State::Modified | State::Renamed => t.warn,
        State::Added | State::Untracked => t.ok,
        State::Conflict | State::Deleted => t.danger,
        State::Ignored => t.subtle,
    }
}

impl Pane {
    /// Asks git again, off the UI thread; what's shown stays until it answers. Only the Editor
    /// shows any of it, so git isn't run for the other views.
    pub(super) fn read_git(&mut self, cx: &mut Context<Self>) {
        if !self.on_disk() || self.view != View::Code {
            self.repos.all.clear();
            self.repos.owed = true;
            self.code_rows = None;
            return;
        }
        if self.repos.busy {
            self.repos.again = true;
            return;
        }
        // One left behind has nothing to show here.
        let here = self.path.clone();
        let within = |p: &str, dir: &str| {
            p == dir || p.starts_with(&format!("{}/", dir.trim_end_matches('/')))
        };
        self.repos
            .all
            .retain(|root, _| within(&here, root) || within(root, &here));
        self.repos.busy = true;
        // Open folders can be in repositories of their own.
        let dirs: Vec<String> = std::iter::once(&self.path)
            .chain(self.code_open.keys())
            .chain(self.kids.keys())
            .cloned()
            .collect();
        cx.spawn(async move |this, cx| {
            let all = cx
                .background_executor()
                .spawn(async move {
                    let roots: BTreeSet<String> =
                        dirs.iter().filter_map(|d| git::repo_of(d)).collect();
                    let read = |root: String| {
                        // Before the status, so a change made meanwhile is seen.
                        let at = git::stamp(&root);
                        git::status(&root).map(|st| (root, (st, at)))
                    };
                    roots.into_iter().filter_map(read).collect()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.repos.all = all;
                this.repos.busy = false;
                // Deleted files have rows.
                this.code_rows = None;
                // Another view was picked meanwhile.
                this.repos.again |= this.view != View::Code;
                if std::mem::take(&mut this.repos.again) {
                    this.read_git(cx);
                }
                this.look(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks git what it wasn't asked while another view was shown (a restored tab lists its
    /// folder before its view is set).
    pub(super) fn owed_git(&mut self, cx: &mut Context<Self>) {
        if self.on_disk() && std::mem::take(&mut self.repos.owed) {
            self.read_git(cx);
        }
    }

    /// While a repository is shown, looks now and then whether git changed it (a commit in a
    /// terminal changes no file in the list).
    fn look(&mut self, cx: &mut Context<Self>) {
        if self.repos.looking || self.repos.all.is_empty() {
            return;
        }
        self.repos.looking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let had = this.update(cx, |this, _| {
                    let all = this.repos.all.iter();
                    let had: Vec<_> = all.map(|(r, (_, at))| (r.clone(), at.clone())).collect();
                    this.repos.looking = !had.is_empty();
                    had
                });
                let Ok(had) = had else { return };
                if had.is_empty() {
                    return;
                }
                let changed = cx
                    .background_executor()
                    .spawn(async move { had.iter().any(|(r, at)| git::stamp(r) != *at) })
                    .await;
                if changed && this.update(cx, |this, cx| this.read_git(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The state of the item at `path`; None: unchanged, or not in a repository.
    pub(super) fn git_state(&self, path: &str) -> Option<State> {
        let (root, st) = self.git_repo(path)?;
        git::state_in(root, st, path)
    }

    /// Whether the state of `path` is that of something in it, a folder.
    pub(super) fn git_within(&self, path: &str) -> bool {
        self.git_repo(path)
            .is_some_and(|(root, st)| git::state_within(root, st, path))
    }

    fn git_repo(&self, path: &str) -> Option<(&str, &Status)> {
        // The innermost repository it's in; a repository's own folder is the outer one's item.
        let (root, (st, _)) = self
            .repos
            .all
            .iter()
            .filter(|(root, _)| {
                path.strip_prefix(root.trim_end_matches('/'))
                    .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|(root, _)| root.len())?;
        Some((root, st))
    }

    /// What deleted files leave out of the folders of the repositories shown, by the folder's
    /// path: names, and whether each is a folder.
    pub(super) fn git_deleted(&self) -> HashMap<String, BTreeMap<String, bool>> {
        let mut out = HashMap::new();
        for (root, (st, _)) in &self.repos.all {
            for (dir, names) in st.deleted() {
                let dir = if dir.is_empty() {
                    root.clone()
                } else {
                    join(root, dir)
                };
                let names = names.into_iter().map(|(n, d)| (n.to_string(), d));
                out.insert(dir, names.collect());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn changes_show_and_go_once_committed(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("ferry-pane-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.rs"), "a").unwrap();
        std::fs::write(repo.join("src/old.rs"), "b").unwrap();
        std::fs::create_dir_all(repo.join("gone")).unwrap();
        std::fs::write(repo.join("gone/x.rs"), "c").unwrap();
        let run = |args: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&repo)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !run(&["init", "-q"]) {
            return;
        }
        assert!(run(&["add", "."]) && run(&["commit", "-q", "-m", "x"]));
        std::fs::write(repo.join("src/a.rs"), "changed").unwrap();
        std::fs::write(repo.join("new.txt"), "x").unwrap();
        std::fs::remove_file(repo.join("src/old.rs")).unwrap();
        std::fs::remove_dir_all(repo.join("gone")).unwrap();
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        cx.executor().allow_parking();
        // From the folder above, as the repository is opened in the tree.
        let top = ferry_core::platform::app_path(&dir);
        let at = top.clone();
        let (pane, cx) = cx.add_window_view(|_, cx| {
            let mut p = Pane::new(Default::default(), at, cx);
            p.view = View::Code;
            p.preview_on = false;
            p
        });
        cx.run_until_parked();
        let state = |cx: &mut gpui::VisualTestContext, p: &str| {
            pane.read_with(cx, |v, _| v.git_state(&format!("{top}/{p}")))
        };
        assert!(pane.read_with(cx, |p, _| p.repos.all.is_empty()));
        pane.update(cx, |p, cx| p.toggle_code_dir(format!("{top}/repo"), cx));
        cx.run_until_parked();
        assert_eq!(state(cx, "repo/src"), Some(State::Modified));
        assert_eq!(state(cx, "repo/src/a.rs"), Some(State::Modified));
        assert_eq!(state(cx, "repo/new.txt"), Some(State::Untracked));
        assert_eq!(state(cx, "repo"), None);
        // Deleted ones keep a row where they were; a folder gone with its files is one row.
        let rows = |cx: &mut gpui::VisualTestContext| {
            pane.update(cx, |p, _| {
                let rows = p.code_rows();
                let row = |(e, _): &(Entry, folder::Place)| {
                    (p.relative(&e.path), p.tree_gone.contains(&e.path))
                };
                rows.iter().map(row).collect::<Vec<_>>()
            })
        };
        let row = |p: &str, gone: bool| (p.to_string(), gone);
        pane.update(cx, |p, cx| p.toggle_code_dir(format!("{top}/repo/src"), cx));
        cx.run_until_parked();
        assert_eq!(
            rows(cx),
            [
                row("repo", false),
                row("repo/gone", true),
                row("repo/src", false),
                row("repo/src/a.rs", false),
                row("repo/src/old.rs", true),
                row("repo/new.txt", false),
            ]
        );

        // Committed elsewhere: seen without the folder being listed again.
        std::thread::sleep(Duration::from_millis(20));
        assert!(run(&["add", "."]) && run(&["commit", "-q", "-m", "y"]));
        cx.executor().advance_clock(LOOK);
        cx.run_until_parked();
        assert_eq!(state(cx, "repo/src"), None);
        assert_eq!(state(cx, "repo/new.txt"), None);
        assert!(rows(cx).iter().all(|(_, gone)| !gone));

        // Taken out of git but still on the disk: said to be deleted, on the file's own row.
        assert!(run(&["rm", "-q", "--cached", "new.txt"]));
        cx.executor().advance_clock(LOOK);
        cx.run_until_parked();
        assert_eq!(state(cx, "repo/new.txt"), Some(State::Deleted));
        assert!(rows(cx).contains(&row("repo/new.txt", false)));
        assert!(run(&["add", "new.txt"]));

        // Only the Editor asks git.
        pane.update(cx, |p, cx| p.set_view(View::List, cx));
        cx.run_until_parked();
        assert!(pane.read_with(cx, |p, _| p.repos.all.is_empty()));
        pane.update(cx, |p, cx| p.set_view(View::Code, cx));
        cx.run_until_parked();
        assert!(pane.read_with(cx, |p, _| !p.repos.all.is_empty()));

        // A restored tab, whose folder is listed before its view is set.
        std::fs::write(repo.join("new.txt"), "y").unwrap();
        let root = format!("{top}/repo");
        let (tab, cx) = cx.add_window_view(|_, cx| {
            let mut p = Pane::new(Default::default(), root.clone(), cx);
            p.view = View::Code;
            p
        });
        cx.run_until_parked();
        let is = tab.read_with(cx, |p, _| p.git_state(&format!("{root}/new.txt")));
        assert_eq!(is, Some(State::Modified));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Asked while the keyboard is elsewhere in the pane, as the palette asks: the text shown
    /// goes to its change.
    #[gpui::test]
    fn the_pane_goes_to_the_texts_next_change(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("ferry-pane-change-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
                .args(args)
                .current_dir(&dir)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !run(&["init", "-q"]) {
            return;
        }
        std::fs::write(dir.join("f.txt"), "a\nb\nc\n").unwrap();
        assert!(run(&["add", "."]) && run(&["commit", "-q", "-m", "x"]));
        std::fs::write(dir.join("f.txt"), "a\nb\nC\n").unwrap();
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        cx.executor().allow_parking();
        let at = ferry_core::platform::app_path(&dir);
        let path = format!("{at}/f.txt");
        let (pane, cx) = cx.add_window_view(|_, cx| {
            let mut p = Pane::new(Default::default(), at, cx);
            p.view = View::Code;
            p.preview_on = false;
            p
        });
        pane.update(cx, |p, cx| p.preview_text(path, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(LOOK);
        cx.run_until_parked();
        cx.update(|window, cx| pane.update(cx, |p, cx| p.focus(window, cx)));
        cx.dispatch_action(crate::editor::NextChange);
        cx.run_until_parked();
        let text = pane.read_with(cx, |p, cx| p.doc().unwrap().read(cx).text.clone());
        assert_eq!(text.read_with(cx, |t, _| t.cursor_line()), 2);
        // Turned on, the pane's own status bar asks for the blame and says it.
        cx.update(|_, cx| {
            let mut p = crate::settings::prefs(cx);
            p.blame = true;
            cx.set_global(p);
            cx.refresh_windows();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("ed-who").is_some());
        assert!(text.read_with(cx, |t, _| t.blame_asked()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
