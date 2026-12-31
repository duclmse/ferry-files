//! The panes and their tabs: making, showing, stepping through and closing them, one pane or two.

use super::*;
use crate::scrollbar::Scrollbars;
use crate::widgets::Named as _;

/// A tab closed this run: where it was, and what it showed, as a workspace keeps a tab (its
/// view, search or database), with its device and folder.
pub(super) struct Closed {
    side: usize,
    at: usize,
    saved: SavedPane,
    src: String,
    path: String,
}

/// How many closed tabs are kept to open again.
const CLOSED_KEPT: usize = 20;

/// A folder the system asked to show, and what to pick in it.
#[derive(Debug, PartialEq)]
struct HandedPlace {
    folder: String,
    pick: Option<String>,
}

/// The most folders opened in tabs at once for another app.
const HANDED_MAX: usize = 10;

/// Where each of `paths` is shown: a folder itself, a file or an app picked in its folder, one
/// tab for a folder however many of its files are asked for. What isn't there is left out.
fn handed_places(paths: &[std::path::PathBuf]) -> Vec<HandedPlace> {
    let mut places: Vec<HandedPlace> = vec![];
    for p in paths {
        // Not followed: a link asked for is what's picked, wherever it leads.
        if p.symlink_metadata().is_err() {
            continue;
        }
        let path = ferry_core::platform::app_path(p);
        let path = match path.trim_end_matches('/') {
            "" => "/".to_string(),
            t => t.to_string(),
        };
        let place = if p.is_dir() && !ferry_core::platform::is_package(p) {
            HandedPlace {
                folder: path,
                pick: None,
            }
        } else {
            HandedPlace {
                folder: dirname(&path),
                pick: Some(path),
            }
        };
        if places.len() < HANDED_MAX && !places.iter().any(|x| x.folder == place.folder) {
            places.push(place);
        }
    }
    places
}

#[cfg(test)]
#[test]
fn what_another_app_asks_to_show_gets_a_tab_for_each_folder() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (d.path().join("a.txt"), d.path().join("b.txt"));
    let sub = d.path().join("sub");
    std::fs::write(&a, "").unwrap();
    std::fs::write(&b, "").unwrap();
    std::fs::create_dir(&sub).unwrap();
    let places = handed_places(&[a.clone(), b, sub.join(""), d.path().join("gone")]);
    let at = |p: &std::path::Path| ferry_core::platform::app_path(p);
    assert_eq!(
        places,
        [
            HandedPlace {
                folder: at(d.path()),
                pick: Some(at(&a))
            },
            HandedPlace {
                folder: at(&sub),
                pick: None
            },
        ]
    );
}

impl Ferry {
    pub(super) fn watch(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(pane, |this, pane, ev: &PaneEvent, cx| {
            this.pane_event(pane, ev, cx)
        });
        self.watches.push(sub);
        // Its notice is drawn with the window's notifications: drawn again when it changes.
        // The folders it lists are followed as they change.
        let sub = cx.observe(pane, |this, pane, cx| {
            this.follow_shown(cx);
            this.notice_changed(&pane, cx);
            #[cfg(feature = "fsd")]
            this.code_look(&pane, cx);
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

    /// The two sides' shown tabs change places. `activate` follows, as the sides show others.
    pub(super) fn exchange_tabs(&mut self) {
        if let ([a, b], [i, j]) = (self.tabs.as_mut_slice(), self.tab_on.as_slice()) {
            std::mem::swap(&mut a[*i], &mut b[*j]);
            self.panes.swap(0, 1);
        }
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
        self.panes[side] = p.clone();
        // A tab opened behind lists its folder only now.
        p.update(cx, |p, cx| p.wake(cx));
        self.activate(side, window, cx);
        self.remember(cx);
    }

    /// A new tab beside the shown one, on `path` of `src` (the shown folder, when not given).
    pub(super) fn open_tab(
        &mut self,
        at: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let side = self.active.min(self.panes.len() - 1);
        let shown = self.panes[side].read(cx);
        let view = shown.view;
        // The same folder again has the same columns; another starts them.
        let ((src, path), root) = match at {
            Some(at) => (at, None),
            None => ((shown.src.clone(), shown.path.clone()), shown.col_root()),
        };
        let tab = self.pane_at(src, path, view, cx);
        if root.is_some() {
            tab.update(cx, |p, cx| p.restore_columns(root, cx));
        }
        self.watch(&tab, cx);
        let at = self.tab_on[side] + 1;
        self.tabs[side].insert(at, tab.clone());
        self.show_tab(side, at, window, cx);
        tab
    }

    /// A new pane on `path` of `src`, not in a tab yet.
    fn pane_at(
        &self,
        src: String,
        path: String,
        view: crate::pane::View,
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let st = self.st.clone();
        cx.new(|cx| {
            let mac = src == "pc";
            let start = if mac {
                path.clone()
            } else {
                crate::places::home()
            };
            let mut p = Pane::new(st, start, cx);
            p.view = view;
            if mac {
                p.restore_columns(None, cx);
            } else {
                p.open_place(&src, path, cx);
            }
            p
        })
    }

    /// Shows the folder `path` of `src` on side `side` (a second side is made when there's only
    /// one): in the tab that has it, else in a new one.
    pub(super) fn show_folder(
        &mut self,
        side: usize,
        (src, path): (&str, &str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if side >= self.panes.len() {
            let view = self.active_pane().read(cx).view;
            let pane = self.pane_at(src.into(), path.into(), view, cx);
            self.add_pane(pane, cx);
            self.activate(self.panes.len() - 1, window, cx);
            self.remember(cx);
            return;
        }
        let on = self.tab_on[side];
        // The shown tab first: another may have the folder too.
        let found = std::iter::once(on)
            .chain(0..self.tabs[side].len())
            .find(|&i| Self::shows(&self.tabs[side][i], src, path, cx));
        match found {
            Some(i) if i == on => {}
            Some(i) => self.show_tab(side, i, window, cx),
            None => {
                self.active = side;
                self.open_tab(Some((src.into(), path.into())), window, cx);
            }
        }
    }

    /// Shows what the system hands over, as it comes: folders and files other apps ask the default
    /// file browser for.
    pub fn show_handed(
        window: gpui::WindowHandle<Self>,
        mut handed: futures::channel::mpsc::UnboundedReceiver<Vec<std::path::PathBuf>>,
        cx: &mut gpui::App,
    ) {
        use futures::StreamExt as _;
        cx.spawn(async move |cx| {
            while let Some(paths) = handed.next().await {
                // Off the UI thread: a folder may be on a disk or server slow to answer.
                let places = cx
                    .background_executor()
                    .spawn(async move { handed_places(&paths) })
                    .await;
                let shown = window.update(cx, |this, window, cx| {
                    this.show_places(places, window, cx);
                    window.activate_window();
                    cx.activate(true);
                });
                if shown.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn show_places(
        &mut self,
        places: Vec<HandedPlace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if places.is_empty() {
            return self.active_pane().update(cx, |p, cx| {
                p.tell(
                    "What another app asked to show isn't there any more.".into(),
                    true,
                    cx,
                )
            });
        }
        self.close_settings(window, cx);
        for HandedPlace { folder, pick } in places {
            let side = self.active.min(self.panes.len() - 1);
            self.show_folder(side, ("pc", &folder), window, cx);
            if let Some(file) = pick {
                self.active_pane()
                    .update(cx, |p, cx| p.show_file("pc", file, cx));
            }
        }
        cx.notify();
    }

    /// Whether `pane` has the files of the folder `path` of `src`, not a search or a database.
    pub(super) fn shows(pane: &Entity<Pane>, src: &str, path: &str, cx: &gpui::App) -> bool {
        let p = pane.read(cx);
        p.kind() == crate::pane::TabKind::Files && p.src == src && p.path == path
    }

    pub(super) fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(None, window, cx);
    }

    /// Opens the last closed tab again where it was (⇧⌘T): its folder, view, search or
    /// database, on its device when that's still connected.
    pub(super) fn reopen_tab(
        &mut self,
        _: &ReopenTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.closed.pop() else {
            return;
        };
        let (st, sp, src, path) = (self.st.clone(), c.saved, c.src, c.path);
        let tab = cx.new(move |cx| {
            let mut p = Pane::new(st, sp.path.clone(), cx);
            p.view = sp.view();
            p.preview_on = sp.preview;
            (p.tree, p.group) = (sp.tree, sp.group);
            p.list_w = sp.list_w.clone();
            if src == "pc" {
                p.restore_columns(sp.col_root.clone(), cx);
            } else {
                p.open_place(&src, path, cx);
            }
            // Last, as going to a folder drops it.
            p.reopen = sp.reopen();
            p
        });
        let lens: Vec<usize> = self.tabs.iter().map(Vec::len).collect();
        let (side, at) = reopen_place(c.side, c.at, &lens);
        if side == self.tabs.len() {
            self.add_pane(tab, cx);
        } else {
            self.watch(&tab, cx);
            self.tabs[side].insert(at, tab);
            if self.tab_on[side] >= at {
                self.tab_on[side] += 1;
            }
        }
        self.show_tab(side, at, window, cx);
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
            if let Some(words) = tab.read(cx).unsaved(cx) {
                if self.tab_on[side] != i {
                    self.show_tab(side, i, window, cx);
                }
                self.activate(side, window, cx);
                tab.update(cx, |p, cx| {
                    p.show_unsaved(cx);
                    p.tell(words, true, cx)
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

    /// Whether the window may close: not while a tab has changes not saved, or text is being
    /// replaced in files.
    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Its Undo would go with the window.
        if self.replacing {
            let words = "Text is still being replaced in files. Wait, or stop it, then close.";
            self.active_pane()
                .update(cx, |p, cx| p.tell(words.into(), true, cx));
            return false;
        }
        let all = self.all_tabs();
        !self.keeps_unsaved(all, window, cx)
    }

    /// Quits, when the window may close.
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
        let closing = self.tabs[side][tab].clone();
        let closed = {
            let p = closing.read(cx);
            Closed {
                side,
                at: tab,
                saved: self.saved_pane(&closing, cx),
                src: p.src.clone(),
                path: p.path.clone(),
            }
        };
        let gone = self.tabs[side].len() > 1 || self.panes.len() > 1;
        if gone {
            if self.closed.len() >= CLOSED_KEPT {
                self.closed.remove(0);
            }
            self.closed.push(closed);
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
        // A closed tab's database goes with it, so its connection ends: the tab itself may be
        // held a while longer.
        if gone {
            self.check_sync(cx);
            self.let_db_go(&closing, cx);
        }
    }

    /// Moves tab `i` of side `side` to place `to` of side `into`: along the strip, or across to
    /// another side, where it's then shown; `into` past the last side makes a new one. A side
    /// left without tabs closes, with no question: the tab moved, it wasn't closed.
    pub(super) fn move_tab(
        &mut self,
        from: (usize, usize),
        into: (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match move_between(&mut self.tabs, &mut self.tab_on, from, into) {
            None => {}
            Some(Moved::Along) => {
                self.remember(cx);
                cx.notify();
            }
            Some(Moved::Across { side, tab }) => {
                self.panes = self
                    .tabs
                    .iter()
                    .zip(&self.tab_on)
                    .map(|(t, &on)| t[on].clone())
                    .collect();
                self.show_tab(side, tab, window, cx);
            }
        }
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

    /// The key context of the topmost layer over the window, if any.
    pub(super) fn covered(&self, cx: &gpui::App) -> Option<&'static str> {
        use crate::ask::{clash, merge, name, options, password, web};
        [
            (crate::ask::asking(cx), "OverAsk"),
            (options::asking(cx), "OverOptions"),
            (merge::asking(cx), "OverMerge"),
            (clash::asking(cx), "OverClash"),
            (name::asking(cx), "OverName"),
            (password::asking(cx), "OverPassword"),
            (web::asking(cx), "OverWeb"),
            (self.db_form.is_some(), "OverDbForm"),
            (self.form.is_some(), "OverForm"),
            (crate::browse::showing(cx).is_some(), "OverBrowse"),
            (self.palette.is_some(), "OverPalette"),
            (self.settings.is_some(), "OverSettings"),
        ]
        .into_iter()
        .find_map(|(on, name)| on.then_some(name))
    }

    pub(super) fn go_to_control(
        &mut self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.covered(cx) {
            // A question goes between its buttons itself.
            Some("OverAsk") => cx.propagate(),
            over => crate::reach::step(back, over, window, cx),
        }
    }

    pub(super) fn other_pane(
        &mut self,
        _: &OtherPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What covers the window has its own use for Tab, if any.
        if self.covered(cx).is_some() {
            return cx.propagate();
        }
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
        // As the activity bar's Files: shown, or hidden when it's what's shown already.
        self.sidebar_on = self.tool_on(cx) != "files" || !self.sidebar_on;
        self.dev_on = false;
        self.panel = None;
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

    /// Whether a tab is being dragged now (not some other drag), for the split zone.
    pub(super) fn tab_dragging(&self, cx: &mut Context<Self>) -> bool {
        let on = cx.has_active_drag();
        let flag = cx.try_global::<TabDrag>().is_some_and(|g| g.0);
        if flag && !on {
            cx.set_global(TabDrag(false));
        }
        flag && on
    }

    /// A side's tabs above it (or where the layout has them: under it, or in a list on its left,
    /// where "along" is down), always, even with one: each the folder's name and a Close, then
    /// New tab. Tabs are dragged along the strip (dropped on a tab, they go there; on the empty
    /// end, last) or to another side's strip, with an accent line where they land.
    ///
    /// `title` when they're in the window's title bar: the room left before them for the window's
    /// buttons. Their empty end then moves the window.
    pub(super) fn tab_bar(
        &self,
        side: usize,
        title: Option<f32>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let tabs = self.tabs.get(side)?;
        let t = theme(cx);
        let layout = crate::settings::prefs_ref(cx).layout;
        let rail = layout == Layout::Rail;
        // What the tabs are on.
        let frame = if layout == Layout::Studio {
            t.bg
        } else {
            t.side
        };
        let on = self.tab_on[side];
        let lit = side == self.active;
        // The very last tab can't be closed: the app always shows a folder.
        let only = self.tabs.iter().map(Vec::len).sum::<usize>() < 2;
        let new_tab = icon_button(
            SharedString::from(format!("new-tab-{side}")),
            Icon::Plus,
            "New tab",
            true,
            t,
            cx.listener(move |this, _, window, cx| {
                this.active = side;
                this.open_tab(None, window, cx);
            }),
        );
        // The first side's tabs end with the button that splits the window in two, or joins it
        // again; outside the strip, so it stays put when the tabs scroll.
        let split = (side == 0).then(|| {
            icon_button(
                "split",
                Icon::Split,
                if self.panes.len() > 1 {
                    "One pane"
                } else {
                    "Two panes side by side"
                },
                true,
                t,
                cx.listener(|this, _, window, cx| this.toggle_split(window, cx)),
            )
        });
        // Among the tabs where they're in a row, over them where they're in a list.
        let (over, among) = match rail {
            true => (Some(new_tab), None),
            false => (None, Some(new_tab)),
        };
        let strip = div()
            .id(("tabs", side))
            .role(gpui::Role::TabList)
            .aria_label("Tabs")
            .debug_selector(move || format!("tabs-{side}"))
            .flex_1()
            .flex()
            .gap_0p5()
            .map(|d| match rail {
                true => d.min_h_0().w_full().flex_col().overflow_y_scroll(),
                false => d
                    .min_w_0()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .overflow_x_scroll(),
            })
            .children(tabs.iter().enumerate().map(|(i, p)| {
                let p = p.read(cx);
                let name = p.tab_name(cx);
                let tip = p.tab_tip(cx);
                let kind = match p.kind() {
                    crate::pane::TabKind::Files => Icon::Folder,
                    crate::pane::TabKind::Database => Icon::Database,
                    crate::pane::TabKind::Search => Icon::Search,
                    crate::pane::TabKind::Duplicates => Icon::Copy,
                    crate::pane::TabKind::FindIn => Icon::Search,
                };
                let shown = i == on;
                // The shown tab of the side that has the keyboard is on a light wash of the
                // accent; the other side's shown tab is only lighter.
                let accent = shown && lit;
                let ground = if accent {
                    gpui::Rgba {
                        a: 0.18,
                        ..t.accent
                    }
                } else {
                    t.hover_strong
                };
                let playing = p.playing(cx);
                div()
                    .id(("tab", side * 1000 + i))
                    .named(gpui::Role::Tab, name.clone())
                    .reached()
                    .aria_description(tip.clone())
                    .aria_selected(shown)
                    .aria_position_in_set(i + 1)
                    .aria_size_of_set(tabs.len())
                    .debug_selector(move || format!("tab-{side}-{i}"))
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(crate::theme::size::row() - 2.))
                    .pl_3()
                    .pr_3()
                    // Short names don't make a tab too small to hit, long ones are cut.
                    .map(|d| match rail {
                        true => d.w_full(),
                        false => d.min_w(px(TAB_MIN)).max_w(px(TAB_MAX)),
                    })
                    .flex_none()
                    .rounded(crate::theme::size::r8())
                    .when(shown, |d| d.bg(ground).text_color(t.text))
                    .when(!shown, |d| d.text_color(t.muted).hover(|s| s.bg(t.hover)))
                    .group(SharedString::from(format!("tab-{side}-{i}")))
                    .child(crate::widgets::sized_icon(
                        kind,
                        12.,
                        match (accent, shown) {
                            (true, _) => t.accent,
                            (false, true) => t.muted,
                            (false, false) => t.subtle,
                        },
                    ))
                    // Cut with an ellipsis when long; the whole path shows on hovering. One clamped
                    // line, not `truncate`: GPUI keeps a nowrap text's first size, taken before
                    // the tab's width is known, so it was cut with no ellipsis.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .line_clamp(1)
                            .child(name.clone()),
                    )
                    // A video or sound plays in it, as a browser marks a tab making sound.
                    .when(playing, |d| {
                        d.child(crate::widgets::sized_icon(Icon::Louder, 12., t.accent))
                    })
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                    // The close button shows only on the tab under the pointer, over the
                    // name's end, so the name has the whole tab the rest of the time.
                    .when(!only, |d| {
                        d.child(crate::widgets::hover_over(
                            SharedString::from(format!("tab-{side}-{i}")),
                            frame,
                            Some(if shown { ground } else { t.hover }),
                            icon_button(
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
                            ),
                        ))
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.show_tab(side, i, window, cx)),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            this.tab_menu = Some((ev.position, side, i));
                            cx.notify();
                        }),
                    )
                    // A middle click closes it, as in a browser.
                    .when(!only, |d| {
                        d.on_mouse_up(
                            gpui::MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                this.close_tab_at(side, i, window, cx)
                            }),
                        )
                    })
                    // Dragged along the strip, or to another side.
                    .on_drag(DraggedTab { side, i, name }, |d: &DraggedTab, at, _, cx| {
                        start_drag(d, at, cx)
                    })
                    // The line is on the edge the tab will land at: a border on that side
                    // only, with the padding there cut by as much, so the name stays put.
                    .drag_over::<DraggedTab>(move |s, d, _, cx| {
                        let s = s.border_color(theme(cx).accent);
                        match (rail, drop_after(d.side, d.i, side, i)) {
                            (false, true) => s.border_r_2().pr(px(10.)),
                            (false, false) => s.border_l_2().pl(px(10.)),
                            (true, true) => s.border_b_2().pt(px(2.)),
                            (true, false) => s.border_t_2().pb(px(2.)),
                        }
                    })
                    .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| {
                        let to = if drop_after(d.side, d.i, side, i) {
                            i + 1
                        } else {
                            i
                        };
                        this.move_tab((d.side, d.i), (side, to), window, cx)
                    }))
            }))
            .children(among)
            // The strip's empty end: a tab dropped here goes last.
            .child(
                div()
                    .id(("tabs-end", side))
                    .debug_selector(move || format!("tabs-end-{side}"))
                    .map(|d| match title {
                        Some(_) => self.grip(d, cx),
                        None => d,
                    })
                    .flex_1()
                    .map(|d| match rail {
                        true => d.min_h(px(24.)).w_full().border_t_2(),
                        false => d.min_w(px(24.)).h_full().border_l_2(),
                    })
                    .border_color(gpui::transparent_black())
                    .drag_over::<DraggedTab>(|s, _, _, cx| s.border_color(theme(cx).accent))
                    .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| {
                        let end = this.tabs[side].len();
                        this.move_tab((d.side, d.i), (side, end), window, cx)
                    })),
            )
            .scrollbars();
        let menu = self.tab_menu_view(side, cx);
        let (high, under) = super::title::tab_row();
        let row = div().flex().flex_row().items_center().gap_0p5().flex_none();
        if rail {
            let edge = &RAILS[side.min(1)];
            return Some(
                crate::split::column(
                    edge,
                    RAIL,
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .pr(px(4.))
                        .child(row.children(over).child(div().flex_1()).children(split))
                        .child(strip)
                        .children(menu),
                    cx,
                )
                // As wide as it was dragged, but never most of a pane made narrower since.
                .max_w(gpui::relative(0.5))
                .into_any_element(),
            );
        }
        Some(
            row.h(px(high + under))
                .map(|d| match layout {
                    Layout::Dock => d.pt(px(under)),
                    // Nothing around the window's one surface keeps the tabs off its edges.
                    Layout::Studio => d
                        .h(px(high + under + 4.))
                        .pt(px(4.))
                        .px(px(4.))
                        .pb(px(under)),
                    Layout::Tiles | Layout::Rail => d.pb(px(under)),
                })
                .when_some(title.filter(|w| *w > 0.), |d, w| d.pl(px(w)))
                .child(strip)
                .children(menu)
                .children(split)
                .into_any_element(),
        )
    }

    /// A tab's menu, when it's one of `side`'s: closing it or the others, opening a closed tab
    /// again, and copying its folder's path.
    fn tab_menu_view(&self, side: usize, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, s, i) = self.tab_menu?;
        let tab = self.tabs.get(side)?.get(i).filter(|_| s == side)?;
        let t = theme(cx);
        let n = self.tabs[side].len();
        let only = self.tabs.iter().map(Vec::len).sum::<usize>() < 2;
        let path = {
            let p = tab.read(cx);
            (p.kind() == crate::pane::TabKind::Files).then(|| p.tab_tip(cx).to_string())
        };
        let item = |id: &'static str,
                    ic: Icon,
                    label: &'static str,
                    keys: &'static str,
                    enabled: bool,
                    f: fn(&mut Self, usize, usize, &mut Window, &mut Context<Self>),
                    cx: &mut Context<Self>| {
            crate::widgets::menu_item(
                id,
                ic,
                label,
                keys,
                enabled,
                t,
                cx.listener(move |this, _, window, cx| {
                    this.tab_menu = None;
                    f(this, side, i, window, cx);
                    cx.notify();
                }),
            )
        };
        let m = crate::widgets::menu_box(t)
            .child(item(
                "tm-close",
                Icon::Close,
                "Close tab",
                crate::pane::keys("⌘W", "Ctrl+W"),
                !only,
                |this, s, i, w, cx| this.close_tab_of(s, i, w, cx),
                cx,
            ))
            .child(item(
                "tm-others",
                Icon::Close,
                "Close other tabs",
                "",
                n > 1,
                |this, s, i, w, cx| {
                    for j in (0..this.tabs[s].len()).rev().filter(|&j| j != i) {
                        this.close_tab_of(s, j, w, cx);
                    }
                },
                cx,
            ))
            .child(item(
                "tm-right",
                Icon::Close,
                "Close tabs to the right",
                "",
                i + 1 < n,
                |this, s, i, w, cx| {
                    for j in (i + 1..this.tabs[s].len()).rev() {
                        this.close_tab_of(s, j, w, cx);
                    }
                },
                cx,
            ))
            .child(crate::widgets::separator(t))
            .child(item(
                "tm-reopen",
                Icon::Restore,
                "Reopen closed tab",
                crate::pane::keys("⇧⌘T", "Ctrl+Shift+T"),
                !self.closed.is_empty(),
                |this, _, _, w, cx| this.reopen_tab(&ReopenTab, w, cx),
                cx,
            ))
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "tm-copy",
                Icon::Copy,
                "Copy path",
                "",
                path.is_some(),
                t,
                cx.listener(move |this, _, _, cx| {
                    this.tab_menu = None;
                    if let Some(p) = &path {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(p.clone()));
                    }
                    cx.notify();
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("tab-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.tab_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }

    pub(super) fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = i;
        // A sync is between two panes.
        if self.panes.len() < 2 {
            self.stop_sync(cx);
        }
        for (j, p) in self.panes.iter().enumerate() {
            p.update(cx, |p, cx| {
                p.active = i == j;
                p.wake(cx);
                cx.notify();
            });
        }
        if let Some(p) = self.panes.get(i) {
            p.update(cx, |x, cx| x.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn active_pane(&self) -> Entity<Pane> {
        self.panes[self.active.min(self.panes.len() - 1)].clone()
    }

    /// The active pane when its tab shows files, else a new tab beside it: a folder gone to from a
    /// Search or database tab, a book, the player or a preview filling the pane leaves that as it
    /// is.
    pub(super) fn files_pane(&mut self, cx: &mut Context<Self>) -> Entity<Pane> {
        let pane = self.active_pane();
        let p = pane.read(cx);
        if p.kind() == crate::pane::TabKind::Files && !p.covered(cx) {
            return pane;
        }
        self.add_tab(cx)
    }

    /// The active tab at the top of `src` when it lists files, else a new one there: also from
    /// the Editor, which stays as it is, as it has no filter box or results.
    pub(super) fn list_pane(&mut self, src: &str, cx: &mut Context<Self>) -> Entity<Pane> {
        use crate::pane::View;
        if self.active_pane().read(cx).view == View::Code {
            let side = self.active.min(self.panes.len() - 1);
            return self.add_tab_as(side, (src.into(), "/".into(), View::List), cx);
        }
        let pane = self.files_pane(cx);
        pane.update(cx, |p, cx| p.open_place(src, "/".into(), cx));
        pane
    }

    /// As `open_tab` on the shown folder, for where there's no window at hand: the tab is made
    /// and shown now, and gets the keyboard right after.
    pub(super) fn add_tab(&mut self, cx: &mut Context<Self>) -> Entity<Pane> {
        let side = self.active.min(self.panes.len() - 1);
        let (src, path, view) = {
            let p = self.panes[side].read(cx);
            (p.src.clone(), p.path.clone(), p.view)
        };
        self.add_tab_as(side, (src, path, view), cx)
    }

    /// As `add_tab`, on `side`, at `path` of `src`.
    pub(super) fn add_tab_at(
        &mut self,
        side: usize,
        src: String,
        path: String,
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let view = self.panes[side].read(cx).view;
        self.add_tab_as(side, (src, path, view), cx)
    }

    fn add_tab_as(
        &mut self,
        side: usize,
        (src, path, view): (String, String, crate::pane::View),
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let tab = self.pane_at(src, path, view, cx);
        self.watch(&tab, cx);
        let at = self.tab_on[side] + 1;
        self.tabs[side].insert(at, tab.clone());
        self.tab_on[side] = at;
        self.panes[side] = tab.clone();
        self.remember(cx);
        cx.notify();
        let (handle, me, new) = (self.window, cx.entity(), tab.clone());
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                me.update(cx, |this, cx| {
                    if this.active_pane() == new {
                        this.activate(side, window, cx);
                    }
                })
            });
        });
        tab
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
                p.open_place(&src, path, cx);
                p
            });
            self.add_pane(second, cx);
            self.activate(1, window, cx);
        }
    }
}

/// Whether a drag is on, and from where: set when a tab starts to be dragged, so the split zone
/// shows for tabs and not for other drags.
pub(super) struct TabDrag(pub bool);

impl gpui::Global for TabDrag {}

fn start_drag(
    d: &DraggedTab,
    at: gpui::Point<gpui::Pixels>,
    cx: &mut gpui::App,
) -> Entity<crate::widgets::NearPointer> {
    cx.set_global(TabDrag(true));
    cx.refresh_windows();
    crate::widgets::near_pointer(d.clone(), at, cx)
}
