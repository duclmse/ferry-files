//! The panes and their tabs: making, showing, stepping through and closing them, one pane or two.

use super::*;

impl Ferry {
    pub(super) fn watch(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(pane, |this, pane, ev: &PaneEvent, cx| {
            this.pane_event(pane, ev, cx)
        });
        self.watches.push(sub);
    }

    /// A new side, showing `pane`.
    pub(super) fn add_pane(&mut self, pane: Entity<Pane>, cx: &mut Context<Self>) {
        self.watch(&pane, cx);
        self.tabs.push(vec![pane.clone()]);
        self.tab_on.push(0);
        self.panes.push(pane);
    }

    /// Every pane, shown or in a tab behind.
    pub(super) fn every(&self) -> Vec<Entity<Pane>> {
        self.tabs.iter().flatten().cloned().collect()
    }

    /// Which side `pane` is on.
    pub(super) fn side_of(&self, pane: &Entity<Pane>) -> Option<usize> {
        self.tabs.iter().position(|t| t.contains(pane))
    }

    /// Shows tab `tab` of side `side`.
    pub(super) fn show_tab(
        &mut self,
        side: usize,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.tabs.get(side).and_then(|t| t.get(tab)).cloned() else {
            return;
        };
        self.tab_on[side] = tab;
        self.panes[side] = p;
        self.activate(side, window, cx);
        self.remember(cx);
    }

    /// A new tab beside the shown one, on `path` of `src` (the shown folder, when not given).
    pub(super) fn open_tab(
        &mut self,
        at: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side = self.active.min(self.panes.len() - 1);
        let (src, path) = at.unwrap_or_else(|| {
            let p = self.panes[side].read(cx);
            (p.src.clone(), p.path.clone())
        });
        let st = self.st.clone();
        let view = self.panes[side].read(cx).view;
        let tab = cx.new(|cx| {
            let mac = src == "mac";
            let start = if mac {
                path.clone()
            } else {
                crate::places::home()
            };
            let mut p = Pane::new(st, start, cx);
            p.view = view;
            if !mac {
                p.go(&src, path, cx);
            }
            p
        });
        self.watch(&tab, cx);
        let at = self.tab_on[side] + 1;
        self.tabs[side].insert(at, tab);
        self.show_tab(side, at, window, cx);
    }

    pub(super) fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(None, window, cx);
    }

    /// Whether any of `tabs` has changes not saved. The first that has is shown and says so,
    /// so nothing is closed with them.
    pub(super) fn keeps_unsaved(
        &mut self,
        tabs: Vec<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        for (side, i) in tabs {
            let Some(tab) = self.tabs.get(side).and_then(|t| t.get(i)).cloned() else {
                continue;
            };
            if let Some(what) = tab.read(cx).unsaved(cx) {
                if self.tab_on[side] != i {
                    self.show_tab(side, i, window, cx);
                }
                self.activate(side, window, cx);
                tab.update(cx, |p, cx| {
                    p.tell(
                        format!(
                            "{what} has changes that aren't saved: save them, or close it first."
                        ),
                        true,
                        cx,
                    )
                });
                return true;
            }
        }
        false
    }

    /// Every tab, as (side, index).
    pub(super) fn all_tabs(&self) -> Vec<(usize, usize)> {
        self.tabs
            .iter()
            .enumerate()
            .flat_map(|(s, t)| (0..t.len()).map(move |i| (s, i)))
            .collect()
    }

    /// Whether the window may close: not while a tab has changes not saved.
    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let all = self.all_tabs();
        !self.keeps_unsaved(all, window, cx)
    }

    /// Quits, unless a tab has changes not saved.
    pub(super) fn quit(&mut self, _: &crate::Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window, cx) {
            cx.quit();
        }
    }

    /// Closes the shown tab; the last tab of the second side closes that side.
    pub(super) fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.active.min(self.panes.len() - 1);
        self.close_tab_of(side, self.tab_on[side], window, cx);
    }

    /// Closes tab `tab` of `side`. A tab behind the shown one closes without changing which is
    /// shown; the last tab of the second side closes that side.
    fn close_tab_of(
        &mut self,
        side: usize,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.get(side).is_none_or(|t| tab >= t.len()) {
            return;
        }
        if self.keeps_unsaved(vec![(side, tab)], window, cx) {
            return;
        }
        if self.tabs[side].len() > 1 {
            let on = self.tab_on[side];
            self.tabs[side].remove(tab);
            let next = shown_after_close(on, tab, self.tabs[side].len());
            if tab == on {
                self.show_tab(side, next, window, cx);
            } else {
                self.tab_on[side] = next;
                self.remember(cx);
                cx.notify();
            }
        } else if self.panes.len() > 1 {
            self.tabs.remove(side);
            self.tab_on.remove(side);
            self.panes.remove(side);
            self.activate(0, window, cx);
            self.remember(cx);
        }
    }

    /// Moves tab `i` of side `side` to place `to` of side `into`: along the strip, or across to
    /// the other side, where it's then shown. A side keeps one tab at least.
    pub(super) fn move_tab(
        &mut self,
        (side, i): (usize, usize),
        (into, to): (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let n = self.tabs.get(side).map_or(0, Vec::len);
        if i >= n || into >= self.tabs.len() {
            return;
        }
        if side == into {
            let (to, now) = reorder(i, to, self.tab_on[side], n);
            if to == i {
                return;
            }
            let tab = self.tabs[side].remove(i);
            self.tabs[side].insert(to, tab);
            self.tab_on[side] = now;
            self.remember(cx);
            cx.notify();
            return;
        }
        if n < 2 {
            return;
        }
        let tab = self.tabs[side].remove(i);
        let on = self.tab_on[side];
        let on = if i < on { on - 1 } else { on.min(n - 2) };
        self.tab_on[side] = on;
        self.panes[side] = self.tabs[side][on].clone();
        let to = to.min(self.tabs[into].len());
        self.tabs[into].insert(to, tab);
        self.show_tab(into, to, window, cx);
    }

    pub(super) fn step_tab(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.active.min(self.panes.len() - 1);
        let n = self.tabs[side].len() as isize;
        if n > 1 {
            let next = (self.tab_on[side] as isize + by).rem_euclid(n) as usize;
            self.show_tab(side, next, window, cx);
        }
    }

    pub(super) fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_tab(1, window, cx);
    }

    pub(super) fn prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_tab(-1, window, cx);
    }

    pub(super) fn other_pane(
        &mut self,
        _: &OtherPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.panes.len() > 1 {
            let next = (self.active + 1) % self.panes.len();
            self.activate(next, window, cx);
        }
    }

    pub(super) fn toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_on = !self.sidebar_on;
        if !self.sidebar_on {
            self.cancel_workspace_name(window, cx);
        }
        cx.notify();
    }

    /// Closes tab `tab` of side `side`, as its × does.
    pub(super) fn close_tab_at(
        &mut self,
        side: usize,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tab_of(side, tab, window, cx);
    }

    pub(super) fn split(&mut self, _: &Split, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_split(window, cx);
    }

    /// The sidebar's Tabs section is in view: shown, and not folded away.
    pub(super) fn tabs_in_sidebar(&self, cx: &gpui::App) -> bool {
        let p = crate::settings::prefs_ref(cx);
        self.sidebar_on
            && !self.search_on
            && !p.side_hidden.contains("tabs")
            && !p.side_folded.contains("tabs")
    }

    /// A side's tabs above it, when it has more than one and the sidebar isn't listing them:
    /// each the folder's name, with Close.
    pub(super) fn tab_bar(&self, side: usize, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let tabs = self.tabs.get(side)?;
        if tabs.len() < 2 || self.tabs_in_sidebar(cx) {
            return None;
        }
        let t = theme(cx);
        let on = self.tab_on[side];
        Some(
            div()
                .id(("tabs", side))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .h(px(34.))
                .pb_1()
                .overflow_x_scroll()
                .children(tabs.iter().enumerate().map(|(i, p)| {
                    let p = p.read(cx);
                    let name: SharedString = match &p.global {
                        Some(q) => format!("Search: {q}").into(),
                        None => crate::pane::folder_name(&p.label, &p.path),
                    };
                    let shown = i == on;
                    div()
                        .id(("tab", side * 1000 + i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(crate::theme::size::ROW - 2.))
                        .pl_3()
                        .pr_0p5()
                        .max_w(px(200.))
                        .rounded(crate::theme::size::r8())
                        .when(shown, |d| d.bg(t.hover_strong).text_color(t.text))
                        .when(!shown, |d| d.text_color(t.muted).hover(|s| s.bg(t.hover)))
                        .child(div().truncate().child(name.clone()))
                        .child(icon_button(
                            SharedString::from(format!("close-tab-{side}-{i}")),
                            Icon::Close,
                            "Close tab",
                            true,
                            t,
                            cx.listener(move |this, _, window, cx| {
                                // Not the tab's own click, which would show it.
                                cx.stop_propagation();
                                this.close_tab_at(side, i, window, cx)
                            }),
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_tab(side, i, window, cx)
                        }))
                        // Dragged along the strip, or to the other side.
                        .on_drag(DraggedTab { side, i, name }, |d: &DraggedTab, _, _, cx| {
                            cx.new(|_| d.clone())
                        })
                        .drag_over::<DraggedTab>(move |s, _, _, cx| {
                            s.border_l_2().border_color(theme(cx).accent)
                        })
                        .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| {
                            this.move_tab((d.side, d.i), (side, i), window, cx)
                        }))
                }))
                .child(icon_button(
                    SharedString::from(format!("new-tab-{side}")),
                    Icon::Plus,
                    "New tab",
                    true,
                    t,
                    cx.listener(move |this, _, window, cx| {
                        this.active = side;
                        this.open_tab(None, window, cx)
                    }),
                )),
        )
    }

    pub(super) fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = i;
        for (j, p) in self.panes.iter().enumerate() {
            p.update(cx, |p, cx| {
                p.active = i == j;
                cx.notify();
            });
        }
        if let Some(p) = self.panes.get(i) {
            p.read(cx).focus(window);
        }
        cx.notify();
    }

    pub(super) fn active_pane(&self) -> Entity<Pane> {
        self.panes[self.active.min(self.panes.len() - 1)].clone()
    }

    /// One pane or two side by side.
    pub(super) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.len() > 1 {
            let second: Vec<_> = self.all_tabs().into_iter().filter(|t| t.0 > 0).collect();
            if self.keeps_unsaved(second, window, cx) {
                return;
            }
            self.panes.truncate(1);
            self.tabs.truncate(1);
            self.tab_on.truncate(1);
            self.activate(0, window, cx);
        } else {
            let (src, path) = {
                let p = self.active_pane();
                let p = p.read(cx);
                (p.src.clone(), p.path.clone())
            };
            let st = self.st.clone();
            let second = cx.new(|cx| {
                let mut p = Pane::new(st, path.clone(), cx);
                p.go(&src, path, cx);
                p
            });
            self.add_pane(second, cx);
            self.activate(1, window, cx);
        }
    }
}
