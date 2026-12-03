//! Workspaces (the panes' tabs, named) and what's remembered between runs.

use super::*;

impl Ferry {
    /// The panes' tabs now, as a workspace called `name`. Only the computer's folders are kept
    /// (a phone or server gets a new id each time): others become the home folder.
    pub(super) fn snapshot(&self, name: String, cx: &gpui::App) -> Workspace {
        let saved = |p: &Entity<Pane>| {
            let p = p.read(cx);
            SavedPane {
                path: if p.src == "mac" {
                    p.path.clone()
                } else {
                    places::home()
                },
                thumbs: p.view == crate::pane::View::Thumbs,
                columns: p.view == crate::pane::View::Columns,
                preview: p.preview_on,
                tree: p.tree,
                group: p.group,
            }
        };
        Workspace {
            name,
            sides: self
                .tabs
                .iter()
                .map(|t| t.iter().map(saved).collect())
                .collect(),
            on: self.tab_on.clone(),
        }
    }

    /// Opens workspace `w`: its tabs in place of these. Folders gone since are left out.
    pub(super) fn apply(&mut self, w: Workspace, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.all_tabs();
        if self.keeps_unsaved(all, window, cx) {
            return;
        }
        let there = |p: &SavedPane| ferry_core::platform::native(&p.path).is_dir();
        let mut sides = vec![];
        let mut on = vec![];
        for (i, side) in w.sides.iter().take(2).enumerate() {
            // The shown tab's number is counted before the missing folders are left out: it's
            // the first kept tab from there on.
            let shown = w.on.get(i).copied().unwrap_or(0);
            let tabs: Vec<Entity<Pane>> = side
                .iter()
                .filter(|p| there(p))
                .map(|sp| {
                    let (sp, st) = (sp.clone(), self.st.clone());
                    cx.new(move |cx| {
                        let mut p = Pane::new(st, sp.path.clone(), cx);
                        p.view = sp.view();
                        p.preview_on = sp.preview;
                        (p.tree, p.group) = (sp.tree, sp.group);
                        p
                    })
                })
                .collect();
            if !tabs.is_empty() {
                let before = side.iter().take(shown).filter(|p| there(p)).count();
                let at = before.min(tabs.len() - 1);
                on.push(at);
                sides.push(tabs);
            }
        }
        if sides.is_empty() {
            self.active_pane().update(cx, |p, cx| {
                p.tell(
                    "None of that workspace's folders are there any more.".into(),
                    true,
                    cx,
                )
            });
            return;
        }
        // The old panes are let go of, with their subscriptions.
        self.watches.clear();
        for t in sides.iter().flatten() {
            self.watch(t, cx);
        }
        self.panes = sides.iter().zip(&on).map(|(t, &i)| t[i].clone()).collect();
        self.tabs = sides;
        self.tab_on = on;
        self.panel = None;
        self.history_on = false;
        self.activate(0, window, cx);
        self.remember(cx);
        cx.notify();
    }

    /// Drops the field for a new workspace's name, as the Cancel key does: its section is no
    /// longer in view, and a field out of sight mustn't keep the keyboard.
    pub(super) fn cancel_workspace_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ws_name.take().is_some() {
            self.active_pane().read(cx).focus(window);
        }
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
                    this.active_pane().read(cx).focus(window);
                    cx.notify();
                }
                crate::text_field::FieldEvent::Cancel => {
                    this.ws_name = None;
                    this.active_pane().read(cx).focus(window);
                    cx.notify();
                }
                crate::text_field::FieldEvent::Changed(_) => {}
            },
        );
        window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx));
        self.sidebar_on = true;
        self.ws_name = Some((f, sub));
        cx.notify();
    }

    /// Keeps what's remembered between runs: the favourites and the panes' folders (those on
    /// the computer).
    pub(super) fn remember(&self, cx: &gpui::App) {
        crate::store::save_soon(self.to_save(cx), cx);
    }

    /// Remembers it now, for quitting.
    pub(super) fn remember_now(&self, cx: &gpui::App) {
        crate::store::save_now(self.to_save(cx));
    }

    fn to_save(&self, cx: &gpui::App) -> Saved {
        let panes = self
            .panes
            .iter()
            .map(|p| p.read(cx))
            .map(|p| SavedPane {
                // A phone's or server's folder can't be found again: the home folder instead.
                path: if p.src == "mac" {
                    p.path.clone()
                } else {
                    places::home()
                },
                thumbs: p.view == crate::pane::View::Thumbs,
                columns: p.view == crate::pane::View::Columns,
                preview: p.preview_on,
                tree: p.tree,
                group: p.group,
            })
            .collect();
        Saved {
            favs: self.favs.clone(),
            panes,
            prefs: prefs(cx),
            pairs: self.pairs.clone(),
            wifi: self.wifi.clone(),
            recent: self.recent.clone(),
            last: self.last.clone(),
            session: Some(self.snapshot(String::new(), cx)),
            workspaces: self.workspaces.clone(),
            warning: None,
        }
    }
}
