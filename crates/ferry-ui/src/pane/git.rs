//! What git says of the files shown: their names' colours in the Editor's tree, and the list's Git
//! column.

use super::*;
use ferry_core::git::{self, Stamp, State, Status};
use std::time::Duration;

/// The list's column, after a script's.
pub(super) const GIT_COL: &str = "git";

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
    /// Asks git again, off the UI thread; what's shown stays until it answers.
    pub(super) fn read_git(&mut self, cx: &mut Context<Self>) {
        if !self.on_disk() {
            self.repos.all.clear();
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
                if std::mem::take(&mut this.repos.again) {
                    this.read_git(cx);
                }
                this.look(cx);
                cx.notify();
            });
        })
        .detach();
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
        git::state_in(root, st, path)
    }

    pub(super) fn in_git(&self) -> bool {
        !self.repos.all.is_empty()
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
        assert!(!pane.read_with(cx, |p, _| p.in_git()));
        pane.update(cx, |p, cx| p.toggle_code_dir(format!("{top}/repo"), cx));
        cx.run_until_parked();
        assert_eq!(state(cx, "repo/src"), Some(State::Modified));
        assert_eq!(state(cx, "repo/src/a.rs"), Some(State::Modified));
        assert_eq!(state(cx, "repo/new.txt"), Some(State::Untracked));
        assert_eq!(state(cx, "repo"), None);

        // Committed elsewhere: seen without the folder being listed again.
        std::thread::sleep(Duration::from_millis(20));
        assert!(run(&["add", "."]) && run(&["commit", "-q", "-m", "y"]));
        cx.executor().advance_clock(LOOK);
        cx.run_until_parked();
        assert_eq!(state(cx, "repo/src"), None);
        assert_eq!(state(cx, "repo/new.txt"), None);

        // The list has the column only in a repository, and hides it when asked.
        let cols = |cx: &mut gpui::VisualTestContext| {
            pane.update(cx, |p, cx| {
                p.view = View::List;
                p.shown_cols(cx).iter().any(|c| c.0 == GIT_COL)
            })
        };
        assert!(cols(cx));
        cx.update(|_, cx| {
            let mut p = crate::settings::prefs(cx);
            toggle_col(&mut p.hide_cols, GIT_COL);
            cx.set_global(p);
        });
        assert!(!cols(cx));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
