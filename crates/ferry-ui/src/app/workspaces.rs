//! Workspaces (the panes' tabs, named) and what's remembered between runs.

use super::tab::{Leaf, Tab};
use super::*;
use crate::pane::Reopen;
use crate::store::SavedTab;

impl Ferry {
    /// The panes' tabs now, as a workspace called `name`. Only the computer's folders are kept
    /// (a phone or server gets a new id each time): others become the home folder.
    pub(super) fn snapshot(&self, name: String, cx: &gpui::App) -> Workspace {
        // Find duplicates' panes aren't kept: their results are, and come back when it's opened.
        // Nor Find in folder's, nor a shell on a phone or server.
        let keep = |l: &Leaf| match l {
            Leaf::Files(p) => {
                let p = p.read(cx);
                p.dupes_view().is_none()
            }
            Leaf::Term(t) => t.src == "pc",
        };
        let one = |t: &Tab, all: bool| -> Option<SavedTab> {
            let kept: Vec<bool> = t
                .tree
                .leaves()
                .into_iter()
                .map(|l| all || keep(l))
                .collect();
            let has = |l: &Leaf| all || keep(l);
            if !t.tree.leaves().into_iter().any(has) {
                return None;
            }
            let mut left = kept.iter();
            let layout = t.tree.clone().filter_map(&mut |l| {
                left.next()?.then(|| match &l {
                    Leaf::Files(p) => self.saved_pane(p, cx),
                    // Nothing else is there to keep: a shell elsewhere is a file browser here.
                    Leaf::Term(x) if x.src != "pc" => self.saved_pane(&t.files, cx),
                    Leaf::Term(t) => SavedPane {
                        path: t.view.read(cx).dir().to_string(),
                        term: true,
                        ..Default::default()
                    },
                })
            })?;
            let on = kept.iter().take(t.focus).filter(|k| **k).count();
            let on = on.min(layout.count() - 1);
            Some(SavedTab { layout, on })
        };
        let gather = |all: bool| {
            let mut kept = vec![];
            // The tab shown, or the one kept before it.
            let mut on = 0;
            for (i, t) in self.tabs.iter().enumerate() {
                if let Some(s) = one(t, all) {
                    if i <= self.tab_on {
                        on = kept.len();
                    }
                    kept.push((s, self.saved_pane(&t.files, cx)));
                }
            }
            (kept, on)
        };
        let (mut kept, mut on) = gather(false);
        if kept.is_empty() {
            (kept, on) = gather(true);
        }
        let (tabs, files) = kept.into_iter().unzip();
        Workspace {
            name,
            sides: vec![files],
            on: vec![on],
            tabs,
        }
    }

    /// Tab `pane` as it's kept. Only the computer's folders are (a phone or server gets a new id
    /// each time): others become the home folder. A Search tab keeps its search, a database tab
    /// its file on the computer or its kept connection.
    pub(super) fn saved_pane(&self, pane: &Entity<Pane>, cx: &gpui::App) -> SavedPane {
        let p = pane.read(cx);
        let (mut db_file, mut db) = (None, None);
        let mut one = p.one().cloned();
        let (mut search, mut search_here) = (p.global.clone(), p.in_folder.clone());
        // One not shown since it was put back still has to open what it's for.
        match &p.reopen {
            Some(Reopen::One(what)) => one = Some(what.clone()),
            Some(Reopen::DbFile(f)) => db_file = Some(f.clone()),
            Some(Reopen::DbConn(c)) => db = Some(c.clone()),
            Some(Reopen::Search(q)) => search = Some(q.clone()),
            Some(Reopen::SearchHere(q)) => search_here = Some(q.clone()),
            Some(Reopen::Listed(_)) | None => {}
        }
        let one = one.filter(|_| p.src == "pc");
        if let Some(v) = p.db_view() {
            db = self.db_from(v);
            if db.is_none() {
                db_file = v.read(cx).file().map(str::to_string);
            }
        }
        SavedPane {
            path: if p.src == "pc" {
                p.path.clone()
            } else {
                places::home()
            },
            thumbs: p.view == crate::pane::View::Thumbs,
            columns: p.view == crate::pane::View::Columns,
            col_root: (p.view == crate::pane::View::Columns)
                .then(|| p.col_root())
                .flatten(),
            list_w: p.list_w.clone(),
            code: p.view == crate::pane::View::Code && p.one().is_none(),
            preview: p.preview_on,
            tree: p.tree,
            group: p.group,
            search,
            // Not a phone's or server's, as its folder isn't kept.
            search_here: search_here.filter(|_| p.src == "pc"),
            db_file,
            db,
            term: false,
            one,
        }
    }

    /// Opens workspace `w`: its tabs in place of these. Folders gone since are left out. They're
    /// looked for off the UI thread (a network folder that's gone can take a while to answer),
    /// so the tabs open a moment after.
    pub(super) fn apply(&mut self, w: Workspace, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.every();
        if self.keeps_unsaved(all, window, cx) {
            return;
        }
        let paths = folders(&w);
        // Only the latest click lands: an older one that finishes later is dropped.
        let apply_gen = self.apply_gen.next();
        cx.spawn_in(window, async move |this, cx| {
            let gone = cx
                .background_executor()
                .spawn(async move { gone_paths(paths) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.apply_gen.is(apply_gen) {
                    return;
                }
                // Edits made while the folders were looked at must not be lost.
                let all = this.every();
                if this.keeps_unsaved(all, window, cx) {
                    return;
                }
                this.apply_now(w, &gone, window, cx);
            });
        })
        .detach();
    }

    /// Puts workspace `w`'s tabs in place of these; false when none of its folders are left.
    pub(super) fn apply_now(
        &mut self,
        w: Workspace,
        gone: &HashSet<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (saved, shown) = w.tabs();
        let mut tabs: Vec<Tab> = vec![];
        let mut on = 0;
        for (i, t) in saved.into_iter().enumerate() {
            // Numbers are counted before the missing folders are left out: it's the first one
            // kept from there on.
            let there = |p: &SavedPane| !gone.contains(&p.path);
            if !t.layout.leaves().into_iter().any(there) {
                continue;
            }
            let focus = t.layout.leaves().into_iter().take(t.on);
            let focus = focus.filter(|p| there(p)).count();
            // Only the shown tab lists its folders now; the others when they're shown.
            let now = i == shown;
            let tree = t.layout.filter_map(&mut |sp: SavedPane| {
                if !there(&sp) {
                    return None;
                }
                let st = self.st.clone();
                if sp.term {
                    let at = ("pc".into(), sp.path, st.pc.label());
                    return Some(Leaf::Term(self.new_term(st.pc.clone(), at, window, cx)));
                }
                Some(Leaf::Files(cx.new(move |cx| {
                    let mut p = if now {
                        Pane::new(st, sp.path.clone(), cx)
                    } else {
                        Pane::idle(st, sp.path.clone(), cx)
                    };
                    p.view = sp.view();
                    p.preview_on = sp.preview;
                    (p.tree, p.group) = (sp.tree, sp.group);
                    p.reopen = sp.reopen();
                    p.list_w = sp.list_w.clone();
                    p.restore_columns(sp.col_root.clone(), cx);
                    p
                })))
            });
            if let Some(tree) = tree {
                let tab = self.tab_from(tree, focus, cx);
                if i < shown {
                    on += 1;
                }
                tabs.push(tab);
            }
        }
        let on = on.min(tabs.len().saturating_sub(1));
        if tabs.is_empty() {
            self.active_pane().update(cx, |p, cx| {
                p.tell(
                    "None of that workspace's folders are there any more.".into(),
                    true,
                    cx,
                )
            });
            return false;
        }
        self.stop_sync(cx);
        // The old panes are let go of, with their subscriptions.
        self.watches.clear();
        (self.tabs, self.tab_on) = (tabs, on);
        for p in self.every() {
            self.watch(&p, cx);
        }
        self.panel = None;
        self.focus_leaf(self.tab().focus, window, cx);
        self.remember(cx);
        cx.notify();
        true
    }

    /// Drops the field for a workspace's name, new or changed, as the Cancel key does: its section is no
    /// longer in view, and a field out of sight mustn't keep the keyboard.
    pub(super) fn cancel_workspace_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let renaming = self.ws_rename.take().is_some();
        if self.ws_name.take().is_some() || renaming {
            self.refocus(window, cx);
        }
    }

    /// A field in place of workspace `name`'s name, to type a new one. Return renames it; Escape
    /// leaves it.
    pub(super) fn start_workspace_rename(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::text_field::{FieldEvent, TextField};
        let f = cx.new(|cx| {
            let mut f = TextField::new(&name, 0..name.len(), cx);
            f.set_in_row();
            f
        });
        let old = name.clone();
        let sub = cx.subscribe_in(&f, window, move |this, _, ev: &FieldEvent, window, cx| {
            match ev {
                FieldEvent::Submit(text) => {
                    match renamed(&mut this.workspaces, &old, text.trim()) {
                        Ok(()) => this.remember(cx),
                        Err(why) => this.active_pane().update(cx, |p, cx| p.tell(why, true, cx)),
                    }
                }
                FieldEvent::Cancel => {}
                FieldEvent::Changed(_) => return,
            }
            this.ws_rename = None;
            this.refocus(window, cx);
            cx.notify();
        });
        window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
        self.ws_name = None;
        self.ws_rename = Some((name, f, sub));
        cx.notify();
    }

    /// Asks, then keeps the tabs open now as workspace `name`, in place of the ones it has.
    pub(super) fn ask_workspace_update(&mut self, name: String, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            format!("Update {name} to the tabs open now?"),
            "The tabs it was saved with are forgotten. No files change.",
            "Update",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    let now = this.snapshot(name.clone(), cx);
                    if let Some(w) = this.workspaces.iter_mut().find(|w| w.name == name) {
                        *w = now;
                        this.remember(cx);
                        cx.notify();
                    }
                });
            },
        )
        .show(cx);
    }

    /// The field in the sidebar for the new workspace's name.
    pub(super) fn ask_workspace_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = cx.new(|cx| {
            let mut f = crate::text_field::TextField::new("", 0..0, cx);
            f.set_hint("The workspace's name");
            f
        });
        let sub = cx.subscribe_in(
            &f,
            window,
            |this, _, ev: &crate::text_field::FieldEvent, window, cx| match ev {
                crate::text_field::FieldEvent::Submit(name) => {
                    let name = name.trim().to_string();
                    this.ws_name = None;
                    if !name.is_empty() {
                        let w = this.snapshot(name.clone(), cx);
                        this.workspaces.retain(|x| x.name != name);
                        this.workspaces.push(w);
                        this.remember(cx);
                    }
                    this.refocus(window, cx);
                    cx.notify();
                }
                crate::text_field::FieldEvent::Cancel => {
                    this.ws_name = None;
                    this.refocus(window, cx);
                    cx.notify();
                }
                crate::text_field::FieldEvent::Changed(_) => {}
            },
        );
        window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
        self.ws_rename = None;
        self.sidebar_on = true;
        self.ws_name = Some((f, sub));
        cx.notify();
    }

    /// Keeps what's remembered between runs: the favourites and the panes' folders (those on
    /// the computer).
    pub(super) fn remember(&self, cx: &gpui::App) {
        crate::browse::know(&super::sidebar::pc_favs(&self.favs), &self.recent);
        // Not before the launch has settled: the panes are still stand-ins for the session.
        if self.started && !self.quitting {
            crate::store::save_soon(self.to_save(cx), cx);
        }
    }

    /// Remembers it now, for quitting.
    pub(super) fn remember_now(&self, cx: &gpui::App) {
        if self.started {
            crate::store::save_now(self.to_save(cx));
        }
    }

    fn to_save(&self, cx: &gpui::App) -> Saved {
        let panes = self.panes.iter().map(|p| self.saved_pane(p, cx)).collect();
        Saved {
            favs: self.favs.clone(),
            panes,
            prefs: prefs(cx),
            pairs: self.pairs.clone(),
            wifi: self.wifi.clone(),
            known: self.known.clone(),
            recent: self.recent.clone(),
            last: self.last.clone(),
            session: Some(self.snapshot(String::new(), cx)),
            workspaces: self.workspaces.clone(),
            searches: self.searches.clone(),
            unfinished: self.unfinished(),
            warning: None,
        }
    }
}

/// The folders workspace `w` opens.
pub(super) fn folders(w: &Workspace) -> Vec<String> {
    let tabs = w.tabs().0;
    let all = tabs.iter().flat_map(|t| t.layout.leaves());
    all.map(|p| p.path.clone()).collect()
}

/// Gives workspace `old` the name `new`, unless another has it. An empty name leaves it as it is.
fn renamed(all: &mut [Workspace], old: &str, new: &str) -> Result<(), String> {
    if new.is_empty() || new == old {
        return Ok(());
    }
    if all.iter().any(|w| w.name == new) {
        return Err(format!(
            "There's already a workspace called {new}. Pick another name."
        ));
    }
    if let Some(w) = all.iter_mut().find(|w| w.name == old) {
        w.name = new.to_string();
    }
    Ok(())
}

/// Numbers the workspace openings, so only the newest one lands.
#[derive(Default)]
pub(super) struct Latest(u64);

impl Latest {
    /// A new opening starts: its number.
    pub(super) fn next(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }

    /// Whether `n` is still the newest.
    pub(super) fn is(&self, n: u64) -> bool {
        self.0 == n
    }
}

/// Which of the computer's `paths` are no longer folders. Touches the disk (a network folder can
/// be slow), so it runs off the UI thread.
pub(super) fn gone_paths(paths: Vec<String>) -> HashSet<String> {
    paths
        .into_iter()
        .filter(|p| !ferry_core::platform::native(p).is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_is_renamed_unless_another_has_the_name() {
        let ws = |n: &str| Workspace {
            name: n.into(),
            ..Default::default()
        };
        let mut all = vec![ws("a"), ws("b")];
        assert!(super::renamed(&mut all, "a", "b").is_err());
        super::renamed(&mut all, "a", "").unwrap();
        super::renamed(&mut all, "a", "a").unwrap();
        assert_eq!(all, [ws("a"), ws("b")]);
        super::renamed(&mut all, "a", "c").unwrap();
        assert_eq!(all, [ws("c"), ws("b")]);
    }

    #[test]
    fn only_the_newest_opening_lands() {
        let mut l = Latest::default();
        let (a, b) = (l.next(), l.next());
        assert!(!l.is(a) && l.is(b));
    }

    #[test]
    fn only_missing_folders_are_gone() {
        let here = std::env::temp_dir().to_string_lossy().to_string();
        let nope = format!("{here}/ferry-ui-no-such-folder-9f3a");
        let gone = gone_paths(vec![here.clone(), nope.clone()]);
        assert!(gone.contains(&nope) && !gone.contains(&here));
    }
}
