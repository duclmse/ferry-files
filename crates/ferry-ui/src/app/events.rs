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
        let Some(i) = self.tab_of(&pane) else {
            return;
        };
        match ev {
            PaneEvent::Activated => {
                let leaf = self.tabs[i].leaf_of(&pane);
                if i == self.tab_on
                    && let Some(leaf) = leaf.filter(|l| *l != self.tab().focus)
                {
                    self.tab_mut().focus_on(leaf);
                    self.refresh_panes();
                    self.mark_active(false, cx);
                    cx.notify();
                }
            }
            PaneEvent::AddFav(src, path) => {
                let key = self.place_key(src);
                let fav = super::sidebar::fav_of(&key, path);
                if !key.is_empty() && !self.favs.contains(&fav) {
                    self.favs.push(fav);
                    self.remember(cx);
                    cx.notify();
                }
            }
            PaneEvent::SendNearby { paths } => {
                let picked = crate::nearby::Picked {
                    src: pane.read(cx).src.clone(),
                    paths: paths.clone(),
                };
                self.open_nearby(Some(picked), cx);
            }
            PaneEvent::DownloadFromWeb => {
                let (src, folder) = {
                    let p = pane.read(cx);
                    (p.src.clone(), p.path.clone())
                };
                self.web_ask(src, folder, cx);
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
                } else if let Some(key) = self.last_key(&src) {
                    self.last.insert(key, path);
                }
                self.side_follow(cx);
                self.remember(cx);
                // Back in a synced folder after a look in another: its marks again.
                self.mark_sync(cx);
            }
            PaneEvent::Did(what, u) => {
                self.favs_follow(u, false, cx);
                self.did(what.clone(), u.clone())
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
            PaneEvent::Combine { from, into, paths } => {
                self.combine(from.clone(), into.clone(), paths.clone(), pane.clone(), cx);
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
                    cx,
                );
            }
            PaneEvent::DbOpened(v, from) => self.track_db(from.clone(), v.clone(), cx),
            PaneEvent::ShowList { src, dir, list } => {
                let tab = self.add_tab_at(&pane, src.clone(), dir.clone(), cx);
                tab.update(cx, |p, cx| {
                    // The files are on the script's device, which may have gone meanwhile.
                    if p.src == *src {
                        p.show_listed(list.clone(), "listed by a script", cx);
                    }
                });
            }
            PaneEvent::RenameMany(items, names, find) => {
                let (src, at) = {
                    let p = pane.read(cx);
                    (p.src.clone(), p.path.clone())
                };
                self.open_batch(src, at, items.clone(), names.clone(), find, cx);
            }
            PaneEvent::ReplaceOlder(paths) => {
                if let Some(other) = self.tabs[i].other(&pane, cx) {
                    let src = pane.read(cx).src.clone();
                    self.transfer_with(src, paths.clone(), other, None, false, true, cx);
                }
            }
            PaneEvent::DbClosed => {
                let (handle, me, pane) = (self.window, cx.entity(), pane.clone());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        me.update(cx, |this, cx| {
                            // Closing the pane lets its database go too.
                            if this.alone(&pane) {
                                this.let_db_go(&pane, cx);
                                pane.update(cx, |p, cx| p.drop_one(cx));
                            } else {
                                this.close_pane(&pane, window, cx)
                            }
                        })
                    });
                });
            }
            PaneEvent::SaveSearch(q) => self.save_search(q.clone(), cx),
            PaneEvent::OpenDb(e) => {
                let src = pane.read(cx).src.clone();
                let at = (src, ferry_core::device::dirname(&e.path));
                let new = self.side_pane(at, |p| p.db_view().is_some(), cx);
                new.update(cx, |p, cx| p.open_db(e.clone(), cx));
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
            PaneEvent::ClosePane => {
                if i == self.tab_on
                    && let Some(at) = self.tab().leaf_of(&pane)
                {
                    // Later, as closing it drops the subscription this came by.
                    let (handle, me) = (self.window, cx.entity());
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            me.update(cx, |this, cx| this.close_one(at, window, cx))
                        });
                    });
                }
            }
            PaneEvent::OpenTerm { src, path, how } => {
                let (at, how) = ((src.clone(), path.clone()), how.clone());
                let (handle, me) = (self.window, cx.entity());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        me.update(cx, |this, cx| this.open_term(&pane, at, how, window, cx))
                    });
                });
            }
            PaneEvent::OpenOne(what) => {
                let (src, what) = (pane.read(cx).src.clone(), what.clone());
                let (handle, me) = (self.window, cx.entity());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        me.update(cx, |this, cx| this.open_beside(src, what, window, cx))
                    });
                });
            }
            PaneEvent::Kinds(at) => self.ask_kind(pane.entity_id(), *at, cx),
            PaneEvent::ToggleNotifications => {
                self.notes.update(cx, |n, cx| n.toggle(cx));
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
                            if p.lists(&src, &dir) {
                                p.reload(shown, cx);
                            }
                        });
                    }
                }
            }
            PaneEvent::Clip { paths, moving } => {
                let src = pane.read(cx).src.clone();
                // An archive that's only read keeps its files: they're copied.
                let packed = paths.iter().any(|p| ferry_core::inside::is_inside(p));
                let fixed = |p: &String| ferry_core::inside::fixed(p).is_some();
                let moving = *moving && !paths.iter().any(fixed);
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
                self.wrote = system_held(cx);
                self.clip = Some(Clip {
                    src,
                    paths: paths.clone(),
                    moving,
                });
                self.share_clip(cx);
                // The app's own clipboard still has them.
                if let Some(e) = failed {
                    let words = format!("{e} Paste still works in Ferry.");
                    pane.update(cx, |p, cx| p.tell(words, false, cx));
                }
            }
            PaneEvent::Paste { into } => {
                // Into a folder in the pane's: on the pane's device.
                let into = into.clone().map(|d| (pane.read(cx).src.clone(), d));
                // What was copied elsewhere since the app's last Copy comes first.
                let held = system_held(cx);
                match taken(&held, &self.wrote, self.clip.is_some()) {
                    Some(Taken::Files) => {
                        let files = held.files;
                        self.transfer_with("pc".into(), files, pane, into, false, false, cx);
                        return;
                    }
                    Some(Taken::Picture | Taken::Text) => {
                        let what = match system_item(cx) {
                            Some(ClipboardEntry::Image(i)) => {
                                Pasted::Picture(i.bytes, i.format.extension())
                            }
                            Some(ClipboardEntry::String(s)) => Pasted::Text(s.text),
                            _ => return,
                        };
                        let into = into.map(|(_, d)| d);
                        pane.update(cx, |p, cx| p.paste_new(what, into, cx));
                        return;
                    }
                    Some(Taken::Own) | None => {}
                }
                let Some(clip) = self.clip.as_ref() else {
                    pane.update(cx, |p, cx| {
                        p.tell(
                            format!(
                                "Nothing is copied: select files and press {} first, or copy a picture or text.",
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
                self.transfer_with(src, paths, pane, into, moving, false, cx);
                if moving && self.next_job != before {
                    self.clip = None;
                    self.share_clip(cx);
                }
            }
            PaneEvent::ToOther { paths, moving } => {
                let Some(other) = self.tabs[i].other(&pane, cx) else {
                    pane.update(cx, |p, cx| {
                        p.tell(
                            "Open a second pane first (the split button, at the end of the tabs), to copy into it.".into(),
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
        if follow_paths(&mut self.favs, u, back) {
            self.remember(cx);
            cx.notify();
        }
    }
}

/// `paths` on the computer follow what `u` renamed or moved there; with `back`, as it's undone.
/// True when any changed.
fn follow_paths(paths: &mut [String], u: &ferry_core::undo::Undo, back: bool) -> bool {
    use ferry_core::{rename, undo::Undo};
    let mut changed = false;
    if let Undo::Renames { src, items } = u {
        if src != "pc" {
            return false;
        }
        for p in paths.iter_mut() {
            let to = if back {
                rename::followed_back(p, items)
            } else {
                rename::followed(p, items)
            };
            if let Some(to) = to {
                *p = to;
                changed = true;
            }
        }
        return changed;
    }
    for (old, new) in moved_on_computer(u) {
        let (old, new) = if back { (new, old) } else { (old, new) };
        changed |= follow_rename(paths, &old, &new);
    }
    changed
}

/// The computer's paths a move within it moved: (before, now).
fn moved_on_computer(u: &ferry_core::undo::Undo) -> Vec<(String, String)> {
    use ferry_core::undo::Undo;
    let join = |dir: &str, name: &str| format!("{}/{name}", dir.trim_end_matches('/'));
    let name_of = |p: &str| p.rsplit_once('/').map_or(p, |(_, n)| n).to_string();
    match u {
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
        assert!(follow_paths(&mut favs, &renamed, false));
        assert_eq!(
            favs,
            ["/Users/a/job", "/Users/a/job/notes", "/Users/a/workshop"]
        );
        let moved = Undo::Move {
            from: "pc".into(),
            to: "pc".into(),
            back: vec![("/Users/a/old/job".into(), "/Users/a".into())],
        };
        assert!(follow_paths(&mut favs, &moved, false));
        assert_eq!(favs[0], "/Users/a/old/job");
        // On a phone: the computer's favourites stay.
        let phone = Undo::Renames {
            src: "adb:1".into(),
            items: vec![("/Users/a/x".into(), "workshop".into())],
        };
        assert!(!follow_paths(&mut favs, &phone, false));
    }

    #[test]
    fn favourites_follow_several_renames_and_back() {
        // work and play swapped names, and notes in work was renamed too.
        let u = Undo::Renames {
            src: "pc".into(),
            items: vec![
                ("/u/play".into(), "work".into()),
                ("/u/work".into(), "play".into()),
                ("/u/play/texts".into(), "notes".into()),
            ],
        };
        let before = ["/u/work", "/u/play", "/u/work/notes/a"].map(String::from);
        let mut favs = before.clone();
        assert!(follow_paths(&mut favs, &u, false));
        assert_eq!(favs, ["/u/play", "/u/work", "/u/play/texts/a"]);
        assert!(follow_paths(&mut favs, &u, true));
        assert_eq!(favs, before);
    }
}
