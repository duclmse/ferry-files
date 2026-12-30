//! The file against the last commit, for the editor's marks and blame: read once opened, and
//! again after a commit or checkout made anywhere.

use super::*;
use crate::editor::Blamed;
use ferry_core::git::{self, InCommit};
use std::time::Duration;

/// How often the repository is looked at.
const LOOK: Duration = Duration::from_secs(3);

impl FileEditor {
    /// Watches the file at its path, a file of the computer's own. One look at a time, and
    /// another path takes the watch's place, so no answer comes late.
    pub(super) fn follow(&mut self, cx: &mut Context<Self>) {
        self.repo = None;
        self.text.update(cx, |e, cx| e.set_committed(None, cx));
        let on_disk = folder_of(&self.dev, &self.path).is_some();
        let path = self.path.clone();
        self.following = on_disk.then(|| {
            cx.spawn(async move |this, cx| {
                // The repository and its stamp as last read.
                let mut seen = None;
                loop {
                    let (file, before) = (path.clone(), seen.clone());
                    let look = cx.background_executor().spawn(async move {
                        let folder = file.rsplit_once('/').map_or("", |f| f.0);
                        let now = git::repo_of(folder).map(|root| {
                            let stamp = git::stamp(&root);
                            (root, stamp)
                        });
                        if before.as_ref() == Some(&now) {
                            return None;
                        }
                        let committed = now.as_ref().and_then(|n| git::committed(&n.0, &file));
                        Some((now, committed))
                    });
                    if let Some((now, committed)) = look.await {
                        let root = now.as_ref().map(|n| n.0.clone());
                        seen = Some(now);
                        let told = this.update(cx, |this, cx| {
                            // Another repository's blame isn't this one's.
                            if this.repo != root {
                                this.text.update(cx, |e, cx| e.set_committed(None, cx));
                                this.repo = root;
                            }
                            this.text.update(cx, |e, cx| e.set_committed(committed, cx));
                        });
                        if told.is_err() {
                            return;
                        }
                    }
                    cx.background_executor().timer(LOOK).await;
                }
            })
        });
    }

    /// Reads who changed each line of the committed file, off the UI thread.
    pub(super) fn read_blame(&mut self, cx: &mut Context<Self>) {
        let Some(InCommit::At { commit, path, .. }) = self.text.read(cx).committed() else {
            return;
        };
        let (commit, path) = (commit.clone(), path.clone());
        let Some(root) = self.repo.clone() else {
            return;
        };
        self.text
            .update(cx, |e, cx| e.set_blame(Blamed::Reading, cx));
        cx.spawn(async move |this, cx| {
            let of = (root.clone(), commit.clone(), path.clone());
            let blame = cx
                .background_executor()
                .spawn(async move { git::blame(&of.0, &of.1, &of.2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Committed or renamed since: that's asked for again.
                let still = this.repo.as_ref() == Some(&root)
                    && matches!(
                        this.text.read(cx).committed(),
                        Some(InCommit::At { commit: c, path: p, .. })
                            if *c == commit && *p == path
                    );
                if still {
                    let blame = blame.map_or(Blamed::Failed, Blamed::Read);
                    this.text.update(cx, |e, cx| e.set_blame(blame, cx));
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A scratch repository with its own identity, removed with it.
    struct Repo(PathBuf);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Repo {
        /// None without git.
        fn new(tag: &str) -> Option<Repo> {
            let dir =
                std::env::temp_dir().join(format!("ferry-ed-git-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let r = Repo(dir);
            r.run(&["init", "-q"]).then(|| {
                assert!(r.run(&["config", "core.autocrlf", "false"]));
                r
            })
        }

        fn run(&self, args: &[&str]) -> bool {
            std::process::Command::new("git")
                .args(["-c", "user.name=Ann", "-c", "user.email=a@a"])
                .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=none"])
                .args(args)
                .current_dir(&self.0)
                .output()
                .is_ok_and(|o| o.status.success())
        }

        fn commit(&self, message: &str) {
            assert!(self.run(&["add", "-A"]) && self.run(&["commit", "-q", "-m", message]));
        }
    }

    fn set_up(blame: bool, cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            let prefs = crate::settings::Prefs {
                local_history: false,
                blame,
                ..Default::default()
            };
            cx.set_global(prefs);
            crate::editor::bind_keys(cx);
        });
    }

    fn open<'a>(
        repo: &Repo,
        name: &str,
        cx: &'a mut gpui::TestAppContext,
    ) -> (gpui::Entity<FileEditor>, &'a mut gpui::VisualTestContext) {
        let path = ferry_core::platform::app_path(&repo.0.join(name));
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let (text, version) = FileEditor::read(&dev, &path).unwrap();
        let (ed, cx) = cx.add_window_view(|_, cx| FileEditor::new(dev, path, text, version, cx));
        cx.update(|window, cx| ed.read(cx).text.read(cx).focus_handle(cx).focus(window, cx));
        settle(cx);
        (ed, cx)
    }

    /// Past the wait after typing, with what that started done.
    fn settle(cx: &mut gpui::VisualTestContext) {
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
        cx.run_until_parked();
    }

    fn told(
        ed: &gpui::Entity<FileEditor>,
        cx: &mut gpui::VisualTestContext,
    ) -> (Option<String>, String) {
        let text = ed.read_with(cx, |e, _| e.text.clone());
        text.update(cx, |t, cx| t.changes_told(cx))
    }

    fn put(ed: &gpui::Entity<FileEditor>, s: &str, cx: &mut gpui::VisualTestContext) {
        let text = ed.read_with(cx, |e, _| e.text.clone());
        text.update(cx, |t, cx| t.put_text(s.into(), cx));
        settle(cx);
    }

    fn line(ed: &gpui::Entity<FileEditor>, l: usize, cx: &mut gpui::VisualTestContext) {
        let text = ed.read_with(cx, |e, _| e.text.clone());
        text.update(cx, |t, cx| t.show_line(l, cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn changes_are_marked_as_typed_and_go_once_committed(cx: &mut gpui::TestAppContext) {
        let Some(repo) = Repo::new("marks") else {
            return;
        };
        // Checked out with CRLF, which the commit hasn't: not a change.
        std::fs::write(repo.0.join("f.txt"), "a\nb\nc\nd\n").unwrap();
        repo.commit("x");
        std::fs::write(repo.0.join("f.txt"), "a\r\nb\r\nc\r\nd\r\n").unwrap();
        set_up(false, cx);
        let (ed, cx) = open(&repo, "f.txt", cx);
        assert_eq!(told(&ed, cx), (None, ".....".into()));
        assert!(cx.debug_bounds("ed-who").is_none());

        put(&ed, "a\nB\nc\ne\nd\n", cx);
        assert_eq!(told(&ed, cx).1, ".~.+..");
        assert!(cx.debug_bounds("change-edited-1").is_some());
        assert!(cx.debug_bounds("change-added-3").is_some());
        let at = |cx: &mut gpui::VisualTestContext| {
            let text = ed.read_with(cx, |e, _| e.text.clone());
            text.read_with(cx, |t, _| t.cursor_line())
        };
        // From change to change, round at the ends.
        line(&ed, 0, cx);
        for (key, to) in [("f7", 1), ("f7", 3), ("f7", 1), ("shift-f7", 3)] {
            cx.simulate_keystrokes(key);
            assert_eq!(at(cx), to, "{key}");
        }

        put(&ed, "a\nc\nd\n", cx);
        assert_eq!(told(&ed, cx).1, ".^..");
        assert!(cx.debug_bounds("change-removed-1").is_some());

        // Committed elsewhere, as typed: seen without the file being opened again.
        std::fs::write(repo.0.join("f.txt"), "a\nc\nd\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        repo.commit("y");
        cx.executor().advance_clock(LOOK);
        settle(cx);
        assert_eq!(told(&ed, cx).1, "....");

        // Another commit checked out: what's typed is compared with that one.
        assert!(repo.run(&["checkout", "-q", "HEAD~1"]));
        cx.executor().advance_clock(LOOK);
        settle(cx);
        assert_eq!(told(&ed, cx).1, ".^..");
    }

    #[gpui::test]
    fn the_status_bar_says_who_changed_the_line(cx: &mut gpui::TestAppContext) {
        let Some(repo) = Repo::new("who") else {
            return;
        };
        std::fs::write(repo.0.join("f.txt"), "a\nb\n").unwrap();
        repo.commit("first");
        std::fs::write(repo.0.join("f.txt"), "a\nB\n").unwrap();
        repo.commit("second");
        set_up(true, cx);
        let (ed, cx) = open(&repo, "f.txt", cx);
        let who = |ed: &gpui::Entity<FileEditor>, cx: &mut gpui::VisualTestContext| {
            let words = told(ed, cx).0.unwrap_or_default();
            // Without the date.
            match words.split_once(", ") {
                Some((who, rest)) => format!("{who}: {}", rest.rsplit("· ").next().unwrap()),
                None => words,
            }
        };
        assert!(cx.debug_bounds("ed-who").is_some());
        assert_eq!(who(&ed, cx), "Ann: first");
        line(&ed, 1, cx);
        assert_eq!(who(&ed, cx), "Ann: second");
        // The end after the last line break isn't a line.
        line(&ed, 2, cx);
        assert_eq!(who(&ed, cx), "");

        // Lines typed above: the others are still their commit's.
        put(&ed, "new\na\nB\n", cx);
        line(&ed, 0, cx);
        assert_eq!(who(&ed, cx), "Not committed yet");
        line(&ed, 2, cx);
        assert_eq!(who(&ed, cx), "Ann: second");

        // Added to git, then nowhere in it.
        std::fs::write(repo.0.join("n.txt"), "n\n").unwrap();
        ed.update(cx, |e, cx| {
            e.set_path(ferry_core::platform::app_path(&repo.0.join("n.txt")), cx)
        });
        settle(cx);
        assert_eq!(who(&ed, cx), "Not tracked by git");
        assert!(repo.run(&["add", "n.txt"]));
        cx.executor().advance_clock(LOOK);
        settle(cx);
        assert_eq!(who(&ed, cx), "Not committed yet");
        assert_eq!(told(&ed, cx).1, "+++.");
    }

    #[gpui::test]
    fn blame_is_read_only_once_turned_on(cx: &mut gpui::TestAppContext) {
        let Some(repo) = Repo::new("off") else {
            return;
        };
        std::fs::write(repo.0.join("f.txt"), "a\n").unwrap();
        repo.commit("first");
        set_up(false, cx);
        let (ed, cx) = open(&repo, "f.txt", cx);
        let asked = |cx: &mut gpui::VisualTestContext| {
            let text = ed.read_with(cx, |e, _| e.text.clone());
            text.read_with(cx, |t, _| t.blame_asked())
        };
        assert!(!asked(cx));
        cx.update(|_, cx| {
            let mut p = crate::settings::prefs(cx);
            p.blame = true;
            cx.set_global(p);
            cx.refresh_windows();
        });
        settle(cx);
        assert!(asked(cx));
        assert!(told(&ed, cx).0.unwrap().starts_with("Ann, "));
    }
}
