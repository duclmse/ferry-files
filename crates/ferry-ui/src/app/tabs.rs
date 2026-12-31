//! The tabs: making, showing, stepping through, moving and closing them. What's in one is
//! `tab.rs`'s.

use super::kinds::New;
use super::tab::{Leaf, Tab};
use super::*;
use crate::widgets::Named as _;
use ferry_core::panes::{Node, Side};

/// A tab or a pane closed this run: where it was, and its panes, with the one that had the
/// keyboard.
pub(super) struct Closed {
    at: usize,
    tree: Node<ClosedLeaf>,
    focus: usize,
}

/// What a closed pane showed, as a workspace keeps it (its view, search or database), with its
/// device and folder.
#[derive(Clone)]
pub(super) struct ClosedLeaf {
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

    /// A tab at the end, showing `pane`.
    pub(super) fn add_pane(&mut self, pane: Entity<Pane>, cx: &mut Context<Self>) {
        self.watch(&pane, cx);
        self.tabs.push(Tab::one(pane));
        self.refresh_panes();
    }

    /// Every file browser, shown or in a tab behind.
    pub(super) fn every(&self) -> Vec<Entity<Pane>> {
        self.tabs.iter().flat_map(Tab::panes).collect()
    }

    /// The first file browser, of any tab, that `f` says yes to.
    pub(super) fn find_pane(
        &self,
        cx: &gpui::App,
        f: impl Fn(&Pane) -> bool,
    ) -> Option<Entity<Pane>> {
        self.every().into_iter().find(|p| f(p.read(cx)))
    }

    /// Which tab `pane` is in.
    pub(super) fn tab_of(&self, pane: &Entity<Pane>) -> Option<usize> {
        self.tabs.iter().position(|t| t.leaf_of(pane).is_some())
    }

    /// Whether `pane` is the only one there is, which can't close.
    pub(super) fn alone(&self, pane: &Entity<Pane>) -> bool {
        self.tabs.len() < 2 && self.tab().count() == 1 && self.tab().panes() == [pane.clone()]
    }

    /// Shows `pane`'s tab, with the keyboard in it.
    pub(super) fn show_pane(
        &mut self,
        pane: &Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab_of(pane) else { return };
        if let Some(leaf) = self.tabs[tab].leaf_of(pane) {
            self.tabs[tab].focus_on(leaf);
        }
        self.show_tab(tab, window, cx);
    }

    /// Closes `pane`, and its tab when it's the only one in it.
    pub(super) fn close_pane(
        &mut self,
        pane: &Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tab_of(pane)
            && let Some(leaf) = self.tabs[tab].leaf_of(pane)
        {
            self.close_leaf(tab, leaf, window, cx);
        }
    }

    pub(super) fn show_tab(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if tab >= self.tabs.len() {
            return;
        }
        self.tab_on = tab;
        // Tabs opened behind list their folders only now.
        self.focus_leaf(self.tabs[tab].focus, window, cx);
        self.remember(cx);
    }

    /// A new tab beside the shown one, on `path` of `src` (the shown folder, when not given).
    pub(super) fn open_tab(
        &mut self,
        at: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let shown = self.active_pane();
        let shown = shown.read(cx);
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
        self.tabs.insert(self.tab_on + 1, Tab::one(tab.clone()));
        self.show_tab(self.tab_on + 1, window, cx);
        tab
    }

    /// A new pane on `path` of `src`, not in a tab yet.
    pub(super) fn pane_at(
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

    /// Shows the folder `path` of `src`: in the pane that has it, the one with the keyboard first,
    /// else in a new tab.
    fn show_folder(
        &mut self,
        (src, path): (&str, &str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tab().behind() && Self::shows(&self.active_pane(), src, path, cx) {
            return;
        }
        let there = self.every().into_iter();
        match there.into_iter().find(|p| Self::shows(p, src, path, cx)) {
            Some(p) => self.show_pane(&p, window, cx),
            None => {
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
            self.show_folder(("pc", &folder), window, cx);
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
        let terms = c.tree.leaves().into_iter();
        let dirs: Vec<ClosedLeaf> = terms.filter(|l| l.saved.term).cloned().collect();
        let mut terms = vec![];
        for l in dirs {
            let at = (l.src, l.path, self.st.pc.label());
            terms.push(self.new_term(self.st.pc.clone(), at, window, cx));
        }
        let (mut terms, mut opened) = (terms.into_iter(), vec![]);
        let st = self.st.clone();
        let tree = c.tree.filter_map(&mut |ClosedLeaf {
                                               saved: sp,
                                               src,
                                               path,
                                           }| {
            if sp.term {
                return terms.next().map(Leaf::Term);
            }
            let st = st.clone();
            let pane = cx.new(move |cx| {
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
            opened.push(pane.clone());
            Some(Leaf::Files(pane))
        });
        let Some(tree) = tree else {
            return;
        };
        let tab = self.tab_from(tree, c.focus, cx);
        for p in &opened {
            self.watch(p, cx);
        }
        let at = c.at.min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.show_tab(at, window, cx);
    }

    /// The tab of `tree`, with the keyboard in leaf `focus`.
    pub(super) fn tab_from(
        &mut self,
        tree: Node<Leaf>,
        focus: usize,
        cx: &mut Context<Self>,
    ) -> Tab {
        let terms = tree.leaves().into_iter().all(|l| l.pane().is_none());
        let spare = terms.then(|| self.spare(&tree, cx));
        Tab::of(tree, focus, || {
            spare.expect("one is made for terminals alone")
        })
    }

    /// Whether any of `panes` has changes not saved. The first that has is shown and says so,
    /// so nothing is closed with them.
    pub(super) fn keeps_unsaved(
        &mut self,
        panes: Vec<Entity<Pane>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        for pane in panes {
            if let Some(words) = pane.read(cx).unsaved(cx) {
                self.show_pane(&pane, window, cx);
                pane.update(cx, |p, cx| {
                    p.show_unsaved(cx);
                    p.tell(words, true, cx)
                });
                return true;
            }
        }
        false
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
        let all = self.every();
        !self.keeps_unsaved(all, window, cx)
    }

    /// Quits, when the window may close.
    pub(super) fn quit(&mut self, _: &crate::Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window, cx) {
            cx.quit();
        }
    }

    /// Closes the pane with the keyboard, or the tab when it's the only one in it; first, the
    /// dialog over them.
    pub(super) fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.covered(cx), Some("OverFind" | "OverSpace")) {
            return self.close_dialog(window, cx);
        }
        self.close_leaf(self.tab_on, self.tab().focus, window, cx);
    }

    /// What a pane being closed showed, to open it again.
    pub(super) fn closed_leaf(&self, leaf: &Leaf, cx: &gpui::App) -> ClosedLeaf {
        match leaf {
            Leaf::Files(p) => {
                let saved = self.saved_pane(p, cx);
                let p = p.read(cx);
                ClosedLeaf {
                    saved,
                    src: p.src.clone(),
                    path: p.path.clone(),
                }
            }
            Leaf::Term(t) => {
                let path = t.view.read(cx).dir().to_string();
                ClosedLeaf {
                    saved: SavedPane {
                        path: path.clone(),
                        term: true,
                        ..Default::default()
                    },
                    src: t.src.clone(),
                    path,
                }
            }
        }
    }

    /// Keeps what was closed from place `at` of the tabs, for Reopen closed tab.
    pub(super) fn keep_closed(&mut self, at: usize, tree: Node<ClosedLeaf>, focus: usize) {
        if self.closed.len() >= CLOSED_KEPT {
            self.closed.remove(0);
        }
        self.closed.push(Closed { at, tree, focus });
    }

    /// Closes tab `tab` with all its panes; not the only one. A tab behind the shown one closes
    /// without changing which is shown.
    pub(super) fn close_tab_of(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if tab >= self.tabs.len() || self.tabs.len() < 2 {
            return;
        }
        let panes = self.tabs[tab].panes();
        if self.keeps_unsaved(panes.clone(), window, cx) {
            return;
        }
        let t = self.tabs.remove(tab);
        // A shell on a phone or server isn't started again: it may be another one by then.
        let focus = t.focus;
        let kept = t.tree.filter_map(&mut |l| match &l {
            Leaf::Term(x) if x.src != "pc" => None,
            l => Some(self.closed_leaf(l, cx)),
        });
        if let Some(tree) = kept {
            self.keep_closed(tab, tree, focus);
        }
        let next = shown_after_close(self.tab_on, tab, self.tabs.len());
        if tab == self.tab_on {
            self.show_tab(next, window, cx);
        } else {
            self.tab_on = next;
            self.remember(cx);
            cx.notify();
        }
        // A closed tab's databases go with it, so their connections end: the panes themselves may
        // be held a while longer.
        self.check_sync(cx);
        for p in &panes {
            self.let_db_go(p, cx);
        }
    }

    /// Moves tab `i` along the strip, to before place `to` (counted before it left). The tab shown
    /// stays shown.
    pub(super) fn move_tab(&mut self, i: usize, to: usize, cx: &mut Context<Self>) {
        let n = self.tabs.len();
        if i >= n {
            return;
        }
        let (to, now) = reorder(i, to, self.tab_on, n);
        if to != i {
            let tab = self.tabs.remove(i);
            self.tabs.insert(to, tab);
            self.tab_on = now;
            self.remember(cx);
            cx.notify();
        }
    }

    pub(super) fn step_tab(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tabs.len() as isize;
        if n > 1 {
            let next = (self.tab_on as isize + by).rem_euclid(n) as usize;
            self.show_tab(next, window, cx);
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
            (self.find_in_on, "OverFind"),
            (self.space.is_some(), "OverSpace"),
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
        let tab = self.tab();
        if tab.count() > 1 {
            let next = (tab.focus + 1) % tab.count();
            self.focus_leaf(next, window, cx);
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

    pub(super) fn split(&mut self, _: &Split, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_split(window, cx);
    }

    /// The tabs, over the panes (or where the layout has them: under them, or in a list on the
    /// left, where "along" is down), always, even with one: each its folder's name and a Close,
    /// then New tab, which is beside the split button when there are more tabs than fit and they
    /// scroll. Tabs
    /// are dragged along the strip (dropped on a tab, they go there; on the empty end, last), with
    /// an accent line where they land, or to a pane to share its room (`tab.rs`).
    ///
    /// `title` when they're in the window's title bar: the room left before them for the window's
    /// buttons. Their empty end then moves the window.
    pub(super) fn tab_bar(&self, title: Option<f32>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let tabs = &self.tabs;
        let t = theme(cx);
        let layout = crate::settings::prefs_ref(cx).layout;
        let rail = layout == Layout::Rail;
        // What the tabs are on.
        let frame = if layout == Layout::Studio {
            t.bg
        } else {
            t.side
        };
        let on = self.tab_on;
        let at = Some((on, tabs.len(), layout));
        if self.strip_at.replace(at) != at {
            self.strip.scroll_to_item(on);
        }
        // The very last tab can't be closed: the app always shows a folder.
        let only = tabs.len() < 2;
        let new_tab = div()
            .flex_none()
            .debug_selector(|| "new-tab".into())
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.ask_tab_kind(e.position, cx)
                }),
            )
            .child(icon_button(
                "new-tab",
                Icon::Plus,
                "New tab (right-click for a terminal, a file…)",
                true,
                t,
                cx.listener(|this, _, window, cx| {
                    this.open_tab(None, window, cx);
                }),
            ));
        let split = self.split_button(cx);
        let strip = div()
            .id("tabs")
            .role(gpui::Role::TabList)
            .aria_label("Tabs")
            .debug_selector(|| "tabs".into())
            .flex()
            .gap_0p5()
            .map(|d| match rail {
                true => d.flex_1().min_h_0().w_full().flex_col().overflow_y_scroll(),
                // As wide as its tabs, and no wider than what New tab and the end leave.
                false => d
                    .flex_initial()
                    .min_w_0()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .overflow_x_scroll(),
            })
            .children(tabs.iter().enumerate().map(|(i, tab)| {
                let p = tab.files.read(cx);
                // Only terminals: named for the folder the first one's shell started in.
                let shell = tab.tree.leaves().into_iter().find_map(|l| match l {
                    Leaf::Term(t) if tab.behind() => Some(t.view.read(cx).dir().to_string()),
                    _ => None,
                });
                let name = match &shell {
                    Some(d) => crate::pane::folder_name("", d),
                    None => p.tab_name(cx),
                };
                let panes = tab.panes();
                let several = tab.count() > 1;
                let tip = if several {
                    let mut all: Vec<String> = panes
                        .iter()
                        .map(|p| p.read(cx).tab_tip(cx).to_string())
                        .collect();
                    match tab.count() - panes.len() {
                        0 => {}
                        1 => all.push("a terminal".into()),
                        n => all.push(format!("{n} terminals")),
                    }
                    all.join("  |  ").into()
                } else if let Some(d) = &shell {
                    format!("Terminal in {d}").into()
                } else {
                    p.tab_tip(cx)
                };
                let kind = match p.kind() {
                    _ if several => Icon::Split,
                    _ if shell.is_some() => Icon::Terminal,
                    kind => kind_icon(kind),
                };
                let shown = i == on;
                // The shown tab is on a light wash of the accent.
                let ground = if shown {
                    gpui::Rgba {
                        a: 0.18,
                        ..t.accent
                    }
                } else {
                    t.hover_strong
                };
                let playing = panes.iter().any(|p| p.read(cx).playing(cx));
                div()
                    .id(("tab", i))
                    .named(gpui::Role::Tab, name.clone())
                    .reached()
                    .aria_description(tip.clone())
                    .aria_selected(shown)
                    .aria_position_in_set(i + 1)
                    .aria_size_of_set(tabs.len())
                    .debug_selector(move || format!("tab-{i}"))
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
                    .group(SharedString::from(format!("tab-{i}")))
                    .child(crate::widgets::sized_icon(
                        kind,
                        12.,
                        if shown { t.accent } else { t.subtle },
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
                            SharedString::from(format!("tab-{i}")),
                            frame,
                            Some(if shown { ground } else { t.hover }),
                            icon_button(
                                SharedString::from(format!("close-tab-{i}")),
                                Icon::Close,
                                "Close tab",
                                true,
                                t,
                                cx.listener(move |this, _, window, cx| {
                                    // Not the tab's own click, which would show it.
                                    cx.stop_propagation();
                                    this.close_tab_of(i, window, cx)
                                }),
                            ),
                        ))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| this.show_tab(i, window, cx)))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            this.tab_menu = Some((ev.position, i));
                            cx.notify();
                        }),
                    )
                    // A middle click closes it, as in a browser.
                    .when(!only, |d| {
                        d.on_mouse_up(
                            gpui::MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                this.close_tab_of(i, window, cx)
                            }),
                        )
                    })
                    // Dragged along the strip, or to a pane.
                    .on_drag(DraggedTab { i, name }, |d: &DraggedTab, at, _, cx| {
                        crate::widgets::near_pointer(d.clone(), at, cx)
                    })
                    // The line is on the edge the tab will land at: a border on that side
                    // only, with the padding there cut by as much, so the name stays put.
                    .drag_over::<DraggedTab>(move |s, d, _, cx| {
                        let s = s.border_color(theme(cx).accent);
                        match (rail, drop_after(d.i, i)) {
                            (false, true) => s.border_r_2().pr(px(10.)),
                            (false, false) => s.border_l_2().pl(px(10.)),
                            (true, true) => s.border_b_2().pt(px(2.)),
                            (true, false) => s.border_t_2().pb(px(2.)),
                        }
                    })
                    .on_drop(cx.listener(move |this, d: &DraggedTab, _, cx| {
                        let to = if drop_after(d.i, i) { i + 1 } else { i };
                        this.move_tab(d.i, to, cx)
                    }))
                    // A pane dropped on it is a tab of its own before it.
                    .drag_over::<DraggedPane>(move |s, _, _, cx| {
                        let s = s.border_color(theme(cx).accent);
                        match rail {
                            false => s.border_l_2().pl(px(10.)),
                            true => s.border_t_2().pb(px(2.)),
                        }
                    })
                    .on_drop(cx.listener(move |this, d: &DraggedPane, window, cx| {
                        this.pane_to_strip(d.id, i, window, cx)
                    }))
            }));
        // The strip's empty end: a tab or a pane dropped here goes last.
        let end = div()
            .id("tabs-end")
            .debug_selector(|| "tabs-end".into())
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
            .on_drop(
                cx.listener(|this, d: &DraggedTab, _, cx| this.move_tab(d.i, this.tabs.len(), cx)),
            )
            .drag_over::<DraggedPane>(|s, _, _, cx| s.border_color(theme(cx).accent))
            .on_drop(cx.listener(|this, d: &DraggedPane, window, cx| {
                this.pane_to_strip(d.id, this.tabs.len(), window, cx)
            }));
        let menu = self.tab_menu_view(cx).map(|m| m.into_any_element());
        let menus = menu
            .into_iter()
            .chain(self.split_menu_view(cx))
            .chain(self.kind_menu_view(cx));
        let (high, under) = super::title::tab_row();
        let row = div().flex().flex_row().items_center().gap_0p5().flex_none();
        if rail {
            return crate::split::column(
                &RAIL_LIST,
                RAIL,
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .pr(px(4.))
                    .child(row.child(new_tab).child(div().flex_1()).child(split))
                    .child(crate::scrollbar::div_with(strip.child(end), &self.strip))
                    .children(menus),
                cx,
            )
            // As wide as it was dragged, but never most of a pane made narrower since.
            .max_w(gpui::relative(0.5))
            .into_any_element();
        }
        // More tabs than fit: New tab goes beside the split button, after the empty end. Known once
        // the strip is laid out, so when that changes it's drawn again. The strip is as wide either
        // way, so this can't go back and forth.
        let full = self.strip_full.clone();
        let (strip_now, me) = (self.strip.clone(), cx.entity().downgrade());
        let look = gpui::canvas(
            move |_, _, cx| {
                let now = strip_now.max_offset().x > px(0.);
                if full.replace(now) != now {
                    cx.defer(move |cx| {
                        let _ = me.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute();
        let (one, two) = match self.strip_full.get() {
            true => (end.into_any_element(), new_tab.into_any_element()),
            false => (new_tab.into_any_element(), end.into_any_element()),
        };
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
            .child(crate::scrollbar::div_with(strip, &self.strip))
            .child(look)
            .child(one)
            .child(two)
            .child(split)
            .children(menus)
            .into_any_element()
    }

    /// A tab's menu, when it's open: closing it or the others, opening a closed tab again, and
    /// copying its folder's path.
    fn tab_menu_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (at, i) = self.tab_menu?;
        let tab = self.tabs.get(i)?;
        let shell = tab.behind();
        let tab = tab.files.clone();
        let t = theme(cx);
        let n = self.tabs.len();
        let only = n < 2;
        let path = {
            let p = tab.read(cx);
            (!shell && p.kind() == crate::pane::TabKind::Files).then(|| p.tab_tip(cx).to_string())
        };
        let item = |id: &'static str,
                    ic: Icon,
                    label: &'static str,
                    keys: &'static str,
                    enabled: bool,
                    f: fn(&mut Self, usize, &mut Window, &mut Context<Self>),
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
                    f(this, i, window, cx);
                    cx.notify();
                }),
            )
        };
        let m = crate::widgets::menu_box(t)
            .child(item(
                "tm-close",
                Icon::Close,
                "Close tab",
                // With several panes, those keys close one of them.
                match self.tabs[i].count() {
                    1 => crate::pane::keys("⌘W", "Ctrl+W"),
                    _ => "",
                },
                !only,
                |this, i, w, cx| this.close_tab_of(i, w, cx),
                cx,
            ))
            .child(item(
                "tm-others",
                Icon::Close,
                "Close other tabs",
                "",
                n > 1,
                |this, i, w, cx| {
                    for j in (0..this.tabs.len()).rev().filter(|&j| j != i) {
                        this.close_tab_of(j, w, cx);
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
                |this, i, w, cx| {
                    for j in (i + 1..this.tabs.len()).rev() {
                        this.close_tab_of(j, w, cx);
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
                |this, _, w, cx| this.reopen_tab(&ReopenTab, w, cx),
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

    /// Gives file browser `i` of the shown tab the keyboard.
    pub(super) fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.panes.get(i).and_then(|p| self.tab().leaf_of(p));
        self.focus_leaf(at.unwrap_or(0), window, cx);
    }

    pub(super) fn active_pane(&self) -> Entity<Pane> {
        self.panes[self.active.min(self.panes.len() - 1)].clone()
    }

    /// The pane a folder is shown in from outside it: the active one, or with a database active,
    /// the file browser beside it; None when that's a Search tab, a book, the player or a preview
    /// filling the pane, which stay as they are.
    fn files_here(&self, cx: &gpui::App) -> Option<Entity<Pane>> {
        let pane = self.tab().listing(cx)?;
        let p = pane.read(cx);
        (p.kind() == crate::pane::TabKind::Files && !p.covered(cx)).then_some(pane)
    }

    /// The tab's pane that shows files, with the keyboard, else a new tab.
    pub(super) fn files_pane(&mut self, cx: &mut Context<Self>) -> Entity<Pane> {
        let Some(pane) = self.files_here(cx) else {
            return self.add_tab(cx);
        };
        if pane != self.active_pane()
            && let Some(at) = self.tab().leaf_of(&pane)
        {
            self.tab_mut().focus_on(at);
            self.show_new(&pane, cx);
        }
        pane
    }

    /// The active tab at the top of `src` when it lists files, else a new one there: also from
    /// the Editor, which stays as it is, as it has no filter box or results.
    pub(super) fn list_pane(&mut self, src: &str, cx: &mut Context<Self>) -> Entity<Pane> {
        use crate::pane::View;
        let here = self.files_here(cx).unwrap_or_else(|| self.active_pane());
        if here.read(cx).view == View::Code {
            let to = (src.into(), "/".into(), View::List);
            return self.add_tab_as(self.tab_on + 1, to, cx);
        }
        let pane = self.files_pane(cx);
        pane.update(cx, |p, cx| p.open_place(src, "/".into(), cx));
        pane
    }

    /// As `open_tab` on the shown folder, for where there's no window at hand: the tab is made
    /// and shown now, and gets the keyboard right after.
    pub(super) fn add_tab(&mut self, cx: &mut Context<Self>) -> Entity<Pane> {
        let (src, path, view) = {
            let p = self.active_pane();
            let p = p.read(cx);
            (p.src.clone(), p.path.clone(), p.view)
        };
        self.add_tab_as(self.tab_on + 1, (src, path, view), cx)
    }

    /// As `add_tab`, after `pane`'s, at `path` of `src`.
    pub(super) fn add_tab_at(
        &mut self,
        pane: &Entity<Pane>,
        src: String,
        path: String,
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let view = pane.read(cx).view;
        let at = self.tab_of(pane).unwrap_or(self.tab_on) + 1;
        self.add_tab_as(at, (src, path, view), cx)
    }

    pub(super) fn add_tab_as(
        &mut self,
        at: usize,
        (src, path, view): (String, String, crate::pane::View),
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let tab = self.pane_at(src, path, view, cx);
        self.watch(&tab, cx);
        self.tabs.insert(at, Tab::one(tab.clone()));
        self.tab_on = at;
        self.show_new(&tab, cx);
        tab
    }

    /// After file browser `pane` was made the shown tab's active one with no window at hand: it's
    /// drawn as that now, and gets the keyboard right after.
    pub(super) fn show_new(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        self.refresh_panes();
        self.mark_active(false, cx);
        self.remember(cx);
        cx.notify();
        let (handle, me, new) = (self.window, cx.entity(), pane.clone());
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                me.update(cx, |this, cx| {
                    if this.active_pane() == new {
                        this.activate(this.active, window, cx);
                    }
                })
            });
        });
    }

    /// A second file browser on the right, or with several panes, only the one used last.
    pub(super) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().count() > 1 {
            self.close_others(window, cx);
        } else {
            self.split_pane(New::Files, Side::Right, window, cx);
        }
    }
}

/// What a tab or a pane of `kind` is marked with.
pub(crate) fn kind_icon(kind: crate::pane::TabKind) -> Icon {
    use crate::pane::TabKind;
    match kind {
        TabKind::Files => Icon::Folder,
        TabKind::Database => Icon::Database,
        TabKind::Search => Icon::Search,
        TabKind::Duplicates => Icon::Copy,
        TabKind::Editor => Icon::FileText,
        TabKind::Document => Icon::Eye,
        TabKind::Compare => Icon::Compare,
    }
}
