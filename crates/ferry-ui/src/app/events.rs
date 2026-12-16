//! What a pane tells the window (`PaneEvent`), and what the window does about it.

use super::*;

impl Ferry {
    /// Tells the files' menus what Paste would paste now.
    pub(super) fn share_clip(&self, cx: &mut Context<Self>) {
        let clip = self.clip.as_ref().map(|c| {
            let first = c
                .paths
                .first()
                .map(|p| ferry_core::device::basename(p).to_string());
            (first.unwrap_or_default(), c.paths.len(), c.moving)
        });
        let wrote = self.wrote.clone();
        let facts = cx.default_global::<MenuFacts>();
        facts.clip = clip;
        facts.wrote = wrote;
    }

    pub(super) fn pane_event(
        &mut self,
        pane: Entity<Pane>,
        ev: &PaneEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.side_of(&pane) else {
            return;
        };
        match ev {
            PaneEvent::Activated => {
                if self.active != i {
                    self.active = i;
                    for (j, p) in self.panes.iter().enumerate() {
                        p.update(cx, |p, cx| {
                            p.active = i == j;
                            cx.notify();
                        });
                    }
                }
            }
            PaneEvent::AddFav(path) => {
                if !self.favs.contains(path) {
                    self.favs.push(path.clone());
                    self.remember(cx);
                    cx.notify();
                }
            }
            PaneEvent::Moved => {
                let (src, path) = {
                    let p = pane.read(cx);
                    (p.src.clone(), p.path.clone())
                };
                if src == "pc" && self.recent.first() != Some(&path) {
                    self.recent.retain(|r| *r != path);
                    self.recent.insert(0, path);
                    self.recent.truncate(RECENT_MAX);
                } else if let Some(key) = self.last_key(&pane, &src) {
                    self.last.insert(key, path);
                }
                self.side_follow(cx);
                self.remember(cx);
                // Back in a synced folder after a look in another: its marks again.
                self.mark_sync(cx);
            }
            PaneEvent::Did(what, u) => {
                self.favs_follow(u, false, cx);
                self.undos.push((what.clone(), u.clone()))
            }
            PaneEvent::Compare(content) => {
                if let Some(c) = content {
                    self.cmp_content = *c;
                }
                self.compare(cx);
            }
            PaneEvent::CompareStop => self.stop_compare(cx),
            PaneEvent::RunScript { path, trial, at } => {
                self.open_scripts_in(path.clone().map(|p| (p, *trial)), at.clone(), cx);
            }
            PaneEvent::Drop {
                src,
                paths,
                to_dir,
                moving,
            } => {
                let to_src = pane.read(cx).src.clone();
                self.transfer_with(
                    src.clone(),
                    paths.clone(),
                    pane.clone(),
                    Some((to_src, to_dir.clone())),
                    *moving,
                    false,
                    false,
                    cx,
                );
            }
            PaneEvent::DbOpened(v, from) => self.track_db(from.clone(), v.clone(), cx),
            PaneEvent::ShowList { src, dir, list } => {
                let tab = self.add_tab_at(i, src.clone(), dir.clone(), cx);
                tab.update(cx, |p, cx| {
                    // The files are on the script's device, which may have gone meanwhile.
                    if p.src == *src {
                        p.show_listed(list.clone(), cx);
                    }
                });
            }
            PaneEvent::Retry(a) => {
                let a = a.clone();
                self.transfer_with(
                    a.src,
                    a.paths,
                    pane.clone(),
                    Some(a.to),
                    a.moving,
                    a.replace,
                    true,
                    cx,
                );
            }
            PaneEvent::RenameMany(items, names, find) => {
                let src = pane.read(cx).src.clone();
                self.open_batch(src, items.clone(), names.clone(), find, cx);
            }
            PaneEvent::ReplaceOlder(paths) => {
                if let Some(other) = self
                    .panes
                    .iter()
                    .enumerate()
                    .find(|(j, _)| *j != i)
                    .map(|(_, p)| p.clone())
                {
                    let src = pane.read(cx).src.clone();
                    self.transfer_with(src, paths.clone(), other, None, false, true, false, cx);
                }
            }
            PaneEvent::DbClosed => {
                let (handle, me, pane) = (self.window, cx.entity(), pane.clone());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        me.update(cx, |this, cx| {
                            let at = this.tabs.iter().enumerate().find_map(|(side, tabs)| {
                                let tab = tabs.iter().position(|p| *p == pane)?;
                                Some((side, tab))
                            });
                            let closes = at.is_some_and(|(side, _)| {
                                this.tabs[side].len() > 1 || this.panes.len() > 1
                            });
                            match at {
                                // Closing the tab lets its database go too.
                                Some((side, tab)) if closes => {
                                    this.close_tab_at(side, tab, window, cx)
                                }
                                _ => this.let_db_go(&pane, cx),
                            }
                        })
                    });
                });
            }
            PaneEvent::OpenDbTab(e) => {
                let src = pane.read(cx).src.clone();
                let to = Some((src, ferry_core::device::dirname(&e.path)));
                let (handle, me, e) = (self.window, cx.entity(), e.clone());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        me.update(cx, |this, cx| {
                            let tab = this.open_tab(to, window, cx);
                            tab.update(cx, |p, cx| p.open_db(e, cx));
                        })
                    });
                });
            }
            PaneEvent::OpenLocation(path) => {
                let src = pane.read(cx).src.clone();
                let (dir, path) = (dirname(path), path.clone());
                let (handle, me) = (self.window, cx.entity());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        me.update(cx, |this, cx| {
                            let tab = this.open_tab(Some((src.clone(), dir)), window, cx);
                            tab.update(cx, |p, cx| p.show_file(&src, path, cx));
                        })
                    });
                });
            }
            PaneEvent::ToggleNotifications => {
                self.history_open = !self.history_open;
                cx.notify();
            }
            PaneEvent::OpenTab(path) => {
                let src = pane.read(cx).src.clone();
                let to = Some((src, path.clone()));
                // Opening focuses the new tab, which needs the window.
                let (handle, me) = (self.window, cx.entity());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        me.update(cx, |this, cx| this.open_tab(to, window, cx))
                    });
                });
            }
            PaneEvent::Changed { src, dir } => {
                // The sidebar's folders open there are listed again too.
                if self.side_open.contains_key(&(src.clone(), dir.clone())) {
                    self.side_list(src.clone(), dir.clone(), cx);
                }
                for p in self.every() {
                    if p != pane {
                        let shown = self.panes.contains(&p);
                        let (src, dir) = (src.clone(), dir.clone());
                        p.update(cx, |p, cx| {
                            if p.src == src && p.path == dir {
                                p.reload(shown, cx);
                            }
                        });
                    }
                }
            }
            PaneEvent::Clip { paths, moving } => {
                let n = paths.len();
                let src = pane.read(cx).src.clone();
                // An archive's files can't be taken out of it, only copied.
                let packed = paths.iter().any(|p| ferry_core::inside::is_inside(p));
                let moving = *moving && !packed;
                // Finder gets the computer's files; for a phone's or an archive's, their names.
                let mac = if src == "pc" && !packed {
                    paths.clone()
                } else {
                    vec![]
                };
                let names = paths
                    .iter()
                    .map(|p| ferry_core::device::basename(p))
                    .collect::<Vec<_>>()
                    .join("\n");
                let failed = system_set(&mac, names).err();
                self.wrote = mac;
                self.clip = Some(Clip {
                    src,
                    paths: paths.clone(),
                    moving,
                });
                self.share_clip(cx);
                let words = match failed {
                    // The app's own clipboard still has them.
                    Some(e) => format!("{e} Paste still works in Ferry."),
                    None => format!(
                        "{} {n} {}: paste them into a folder.",
                        if moving { "Cut" } else { "Copied" },
                        if n == 1 { "item" } else { "items" }
                    ),
                };
                pane.update(cx, |p, cx| p.tell(words, false, cx));
            }
            PaneEvent::Paste { into } => {
                // Into a folder in the pane's: on the pane's device.
                let into = into.clone().map(|d| (pane.read(cx).src.clone(), d));
                // Files copied in Finder since the app's last Copy come first.
                let finder = system_files();
                if !finder.is_empty() && finder != self.wrote {
                    self.transfer_with("pc".into(), finder, pane, into, false, false, false, cx);
                    return;
                }
                let Some(clip) = self.clip.as_ref() else {
                    pane.update(cx, |p, cx| {
                        p.tell(
                            format!(
                                "Nothing is copied: select files and press {} first.",
                                crate::pane::keys("⌘C", "Ctrl+C")
                            ),
                            true,
                            cx,
                        )
                    });
                    return;
                };
                let (src, paths, moving) = (clip.src.clone(), clip.paths.clone(), clip.moving);
                // A cut is used up once its move has started; a refused one stays for another try.
                let before = self.next_job;
                self.transfer_with(src, paths, pane, into, moving, false, false, cx);
                if moving && self.next_job != before {
                    self.clip = None;
                    self.share_clip(cx);
                }
            }
            PaneEvent::ToOther { paths, moving } => {
                let Some(other) = self
                    .panes
                    .iter()
                    .enumerate()
                    .find(|(j, _)| *j != i)
                    .map(|(_, p)| p.clone())
                else {
                    pane.update(cx, |p, cx| {
                        p.tell(
                            "Open a second pane first (the split button, top left), to copy into it.".into(),
                            true,
                            cx,
                        )
                    });
                    return;
                };
                let src = pane.read(cx).src.clone();
                self.transfer(src, paths.clone(), other, *moving, cx);
            }
        }
    }
}

impl Ferry {
    /// Favourites in a folder renamed or moved on the computer follow it; with `back`, as the
    /// action is undone.
    pub(super) fn favs_follow(
        &mut self,
        u: &ferry_core::undo::Undo,
        back: bool,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for (old, new) in moved_on_computer(u) {
            let (old, new) = if back { (new, old) } else { (old, new) };
            changed |= follow_rename(&mut self.favs, &old, &new);
        }
        if changed {
            self.remember(cx);
            cx.notify();
        }
    }
}

/// The computer's paths an action moved: (before, now), for a rename or a move within it.
fn moved_on_computer(u: &ferry_core::undo::Undo) -> Vec<(String, String)> {
    use ferry_core::undo::Undo;
    let join = |dir: &str, name: &str| format!("{}/{name}", dir.trim_end_matches('/'));
    let dir_of = |p: &str| p.rsplit_once('/').map_or("", |(d, _)| d).to_string();
    let name_of = |p: &str| p.rsplit_once('/').map_or(p, |(_, n)| n).to_string();
    match u {
        Undo::Renames { src, items } if src == "pc" => items
            .iter()
            .map(|(now, was)| (join(&dir_of(now), was), now.clone()))
            .collect(),
        Undo::Move { from, to, back } if from == "pc" && to == "pc" => back
            .iter()
            .map(|(now, dir)| (join(dir, &name_of(now)), now.clone()))
            .collect(),
        _ => vec![],
    }
}

/// Paths at `old` or inside it are changed to be at `new`; true when any was.
fn follow_rename(paths: &mut [String], old: &str, new: &str) -> bool {
    let mut changed = false;
    for p in paths.iter_mut() {
        let rest = p
            .strip_prefix(old)
            .filter(|r| r.is_empty() || r.starts_with('/'));
        if let Some(rest) = rest {
            *p = format!("{new}{rest}");
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod follow_tests {
    use super::*;
    use ferry_core::undo::Undo;

    #[test]
    fn favourites_follow_a_rename_or_move() {
        let mut favs = vec![
            "/Users/a/work".to_string(),
            "/Users/a/work/notes".to_string(),
            "/Users/a/workshop".to_string(),
        ];
        let renamed = Undo::Renames {
            src: "pc".into(),
            items: vec![("/Users/a/job".into(), "work".into())],
        };
        for (old, new) in moved_on_computer(&renamed) {
            assert!(follow_rename(&mut favs, &old, &new));
        }
        assert_eq!(
            favs,
            ["/Users/a/job", "/Users/a/job/notes", "/Users/a/workshop"]
        );
        let moved = Undo::Move {
            from: "pc".into(),
            to: "pc".into(),
            back: vec![("/Users/a/old/job".into(), "/Users/a".into())],
        };
        for (old, new) in moved_on_computer(&moved) {
            follow_rename(&mut favs, &old, &new);
        }
        assert_eq!(favs[0], "/Users/a/old/job");
        // On a phone: the computer's favourites stay.
        let phone = Undo::Renames {
            src: "adb:1".into(),
            items: vec![("/Users/a/x".into(), "workshop".into())],
        };
        assert!(moved_on_computer(&phone).is_empty());
    }
}
