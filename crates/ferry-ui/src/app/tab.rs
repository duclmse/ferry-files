//! What a tab holds: file browsers and terminals beside and over each other, the lines between
//! them to drag, and the one with the keyboard. With only terminals in it, a tab keeps a file
//! browser behind them, not drawn, which stands for its folder where one is asked for.

use super::kinds::Place;
use super::*;
use crate::terminal::{TermEvent, TermView};
use ferry_core::panes::{Axis, Node, Side, fair};
use std::rc::Rc;

/// The most panes in a tab: more are too small to use.
const MOST: usize = 12;

/// The least a pane can be dragged to, across and down.
const LEAST: (f32, f32) = (200., 120.);

/// How high the line over a file browser that shares its tab is.
const PANE_HEAD: f32 = 26.;

/// The tooltip of what a pane is dragged by.
pub(crate) const DRAG_PANE: &str = "Drag to another pane's edge, or to the tabs";

/// What pane `id`, called `name`, is dragged by to another place, at the start of its bar.
pub(crate) fn pane_grip(
    id: gpui::EntityId,
    name: gpui::SharedString,
    t: crate::theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id("pane-grip")
        .flex_none()
        .w(px(16.))
        .h(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(crate::theme::size::r6())
        .cursor_grab()
        .hover(|s| s.bg(t.hover))
        .child(crate::widgets::sized_icon(Icon::Grip, 12., t.subtle))
        .tooltip(|_, cx| crate::widgets::Tip::view(DRAG_PANE.into(), cx))
        .on_drag(DraggedPane { id, name }, |d, at, _, cx| {
            crate::widgets::near_pointer(d.clone(), at, cx)
        })
}

/// A pane in a tab.
#[derive(Clone)]
pub(super) enum Leaf {
    Files(Entity<Pane>),
    Term(Term),
}

/// A terminal with a pane to itself, and the device its shell is on.
#[derive(Clone)]
pub(super) struct Term {
    pub(super) view: Entity<TermView>,
    pub(super) src: String,
    /// The pane it was opened from, which goes to it again.
    pub(super) from: Option<gpui::EntityId>,
    _sub: Rc<Subscription>,
}

#[derive(Clone)]
pub(super) struct Tab {
    pub(super) tree: Node<Leaf>,
    /// The pane with the keyboard, of `tree`'s leaves.
    pub(super) focus: usize,
    /// The file browser used last, and the one before it. With only terminals in `tree`, this one
    /// is behind them (`behind`).
    pub(super) files: Entity<Pane>,
    before: Option<Entity<Pane>>,
    /// Only the pane with the keyboard shows.
    pub(super) zoom: bool,
}

/// The line between two parts of a tab, being dragged: which split's.
struct PaneEdge(usize);

impl Tab {
    pub(super) fn one(pane: Entity<Pane>) -> Tab {
        Tab {
            tree: Node::Leaf(Leaf::Files(pane.clone())),
            focus: 0,
            files: pane,
            before: None,
            zoom: false,
        }
    }

    /// The tab of `tree`, with the keyboard in leaf `focus`, and with only terminals in it,
    /// `spare` behind them.
    pub(super) fn of(tree: Node<Leaf>, focus: usize, spare: impl FnOnce() -> Entity<Pane>) -> Tab {
        let files = tree.leaves().into_iter().find_map(Leaf::pane).cloned();
        let files = files.unwrap_or_else(spare);
        let mut tab = Tab {
            tree,
            focus: 0,
            files,
            before: None,
            zoom: false,
        };
        tab.focus_on(focus);
        tab
    }

    /// Its file browser isn't drawn: it has only terminals.
    pub(super) fn behind(&self) -> bool {
        self.leaf_of(&self.files).is_none()
    }

    /// Its file browsers, in reading order.
    pub(super) fn panes(&self) -> Vec<Entity<Pane>> {
        let all = self.tree.leaves().into_iter();
        all.filter_map(Leaf::pane).cloned().collect()
    }

    pub(super) fn count(&self) -> usize {
        self.tree.count()
    }

    pub(super) fn leaf(&self, at: usize) -> Option<Leaf> {
        self.tree.leaves().get(at).map(|l| (*l).clone())
    }

    pub(super) fn leaf_of(&self, pane: &Entity<Pane>) -> Option<usize> {
        let all = self.tree.leaves();
        all.iter().position(|l| l.pane() == Some(pane))
    }

    fn term_at(&self, view: &Entity<TermView>) -> Option<usize> {
        let all = self.tree.leaves();
        all.iter()
            .position(|l| matches!(l, Leaf::Term(t) if t.view == *view))
    }

    /// The file browser that "the other pane" is to `pane`: with more than two, the one used last
    /// besides it, else the next. Never a database, whose folder isn't seen.
    pub(super) fn other(&self, pane: &Entity<Pane>, cx: &gpui::App) -> Option<Entity<Pane>> {
        let all = self.panes();
        let fits = |p: &&Entity<Pane>| *p != pane && p.read(cx).shows_files();
        let last = [Some(&self.files), self.before.as_ref()];
        last.into_iter()
            .flatten()
            .find(|p| fits(p) && all.contains(p))
            .or_else(|| {
                let at = all.iter().position(|p| p == pane)?;
                all[at + 1..].iter().chain(&all[..at]).find(fits)
            })
            .cloned()
    }

    /// The file browser used last, or with a database used since, the one before it; None with only
    /// terminals.
    pub(super) fn listing(&self, cx: &gpui::App) -> Option<Entity<Pane>> {
        if self.behind() {
            return None;
        }
        if self.files.read(cx).shows_files() {
            return Some(self.files.clone());
        }
        self.other(&self.files, cx)
    }

    /// Gives leaf `at` the keyboard (the last one, past the end).
    pub(super) fn focus_on(&mut self, at: usize) {
        self.focus = at.min(self.count() - 1);
        if let Some(Leaf::Files(p)) = self.leaf(self.focus)
            && p != self.files
        {
            self.before = Some(std::mem::replace(&mut self.files, p));
        }
    }

    /// Puts `new` on the `side` of leaf `at`, with the keyboard in its leaf `focus`.
    fn insert(&mut self, at: usize, side: Side, new: Node<Leaf>, focus: usize) {
        let at = at.min(self.count() - 1);
        let first = match side {
            Side::Left | Side::Up => at,
            Side::Right | Side::Down => at + 1,
        };
        self.tree = self.tree.clone().insert(at, side, new);
        self.zoom = false;
        self.focus_on(first + focus);
        // The one behind goes when others come in, with the keyboard in a terminal.
        if self.behind()
            && let Some(p) = self.panes().into_iter().next()
        {
            self.files = p;
        }
    }

    /// Takes leaf `at` out; not the last leaf. The keyboard goes from it to the file browser used
    /// last. When that was the last one, `spare` goes behind the terminals.
    fn take(&mut self, at: usize, spare: impl FnOnce() -> Entity<Pane>) -> Option<Leaf> {
        let behind = self.behind();
        let (Some(left), Some(gone)) = self.tree.clone().remove(at) else {
            return None;
        };
        let has = |p: &Entity<Pane>| left.leaves().iter().any(|l| l.pane() == Some(p));
        let last = [Some(&self.files), self.before.as_ref()];
        let files = last
            .into_iter()
            .flatten()
            .find(|p| has(p))
            .or_else(|| left.leaves().into_iter().find_map(Leaf::pane))
            .cloned()
            .unwrap_or_else(|| match behind {
                true => self.files.clone(),
                false => spare(),
            });
        self.before = self.before.take().filter(|p| has(p) && *p != files);
        self.files = files;
        self.tree = left;
        self.zoom = false;
        match at.cmp(&self.focus) {
            std::cmp::Ordering::Less => self.focus -= 1,
            std::cmp::Ordering::Equal => {
                let next = self.focus.min(self.count() - 1);
                self.focus = self.leaf_of(&self.files).unwrap_or(next);
            }
            std::cmp::Ordering::Greater => {}
        }
        Some(gone)
    }

    /// Which leaf the file browser or terminal `id` is.
    pub(super) fn leaf_with(&self, id: gpui::EntityId) -> Option<usize> {
        let all = self.tree.leaves();
        all.iter().position(|l| l.id() == id)
    }

    /// Two file browsers change places.
    pub(super) fn swap(&mut self, a: &Entity<Pane>, b: &Entity<Pane>) {
        let new = self.tree.clone().filter_map(&mut |l| {
            Some(match l {
                Leaf::Files(p) if p == *a => Leaf::Files(b.clone()),
                Leaf::Files(p) if p == *b => Leaf::Files(a.clone()),
                l => l,
            })
        });
        if let Some(t) = new {
            self.tree = t;
        }
    }
}

impl Leaf {
    pub(super) fn pane(&self) -> Option<&Entity<Pane>> {
        match self {
            Leaf::Files(p) => Some(p),
            Leaf::Term(_) => None,
        }
    }

    pub(super) fn id(&self) -> gpui::EntityId {
        match self {
            Leaf::Files(p) => p.entity_id(),
            Leaf::Term(t) => t.view.entity_id(),
        }
    }

    fn handle(&self, cx: &gpui::App) -> gpui::FocusHandle {
        match self {
            Leaf::Files(p) => p.read(cx).focus_handle(cx),
            Leaf::Term(t) => t.view.read(cx).focus_handle(cx),
        }
    }
}

/// Where a submenu's item is, and how wide the window is: to open the submenu where there's room.
type SubRoom = (gpui::Bounds<gpui::Pixels>, gpui::Pixels);

/// The split button's menu.
pub(super) struct SplitMenu {
    /// Where it was opened.
    at: gpui::Point<gpui::Pixels>,
    /// Split right ▸ or Split down ▸, when it's open.
    sub: Option<Side>,
    /// Where those two items are.
    items: [Rc<std::cell::Cell<Option<SubRoom>>>; 2],
    /// Where the open submenu is: a click in it isn't outside the menu.
    sub_at: Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
}

impl SplitMenu {
    fn new(at: gpui::Point<gpui::Pixels>) -> SplitMenu {
        SplitMenu {
            at,
            sub: None,
            items: Default::default(),
            sub_at: Default::default(),
        }
    }
}

impl Ferry {
    pub(super) fn tab(&self) -> &Tab {
        &self.tabs[self.tab_on.min(self.tabs.len() - 1)]
    }

    pub(super) fn tab_mut(&mut self) -> &mut Tab {
        let on = self.tab_on.min(self.tabs.len() - 1);
        &mut self.tabs[on]
    }

    /// Takes the shown tab's file browsers up again, after its panes or the tab shown changed.
    pub(super) fn refresh_panes(&mut self) {
        let tab = self.tab();
        let mut panes = tab.panes();
        if panes.is_empty() {
            panes.push(tab.files.clone());
        }
        let active = panes.iter().position(|p| *p == tab.files).unwrap_or(0);
        (self.panes, self.active) = (panes, active);
        // A file browser kept behind a pane goes with it.
        if !self.behind.is_empty() {
            let there: HashSet<_> = (self.tabs.iter())
                .flat_map(|t| t.tree.leaves().into_iter().map(Leaf::id))
                .collect();
            self.behind.retain(|id, _| there.contains(id));
        }
    }

    /// Gives leaf `at` of the shown tab the keyboard, a dialog over it put away.
    pub(super) fn focus_leaf(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_dialog();
        self.tab_mut().focus_on(at);
        self.refresh_panes();
        self.mark_active(true, cx);
        self.refocus(window, cx);
        cx.notify();
    }

    /// Tells the shown tab's file browsers which of them has the keyboard; `wake` those that
    /// haven't listed their folder yet.
    pub(super) fn mark_active(&mut self, wake: bool, cx: &mut Context<Self>) {
        let on = self.tab().leaf(self.tab().focus);
        // One behind terminals lists its folder when it's first shown.
        let wake = wake && !self.tab().behind();
        for p in &self.panes {
            let active = on.as_ref().and_then(Leaf::pane) == Some(p);
            p.update(cx, |p, cx| {
                p.active = active;
                if wake {
                    p.wake(cx);
                }
                cx.notify();
            });
        }
    }

    /// Puts the keyboard back in the pane that has it, a file browser or a terminal, or in the
    /// dialog over it.
    pub(super) fn refocus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((v, _)) = self.find_in.as_ref().filter(|_| self.find_in_on) {
            return v.update(cx, |v, cx| v.focus_text(window, cx));
        }
        if let Some((v, _)) = &self.space {
            return window.focus(&v.read(cx).focus_handle(cx), cx);
        }
        match self.tab().leaf(self.tab().focus) {
            Some(Leaf::Term(t)) => t.view.update(cx, |t, cx| t.focus(window, cx)),
            _ => self.active_pane().update(cx, |p, cx| p.focus(window, cx)),
        }
    }

    /// The focus of the pane with the keyboard.
    pub(super) fn focus_home(&self, cx: &gpui::App) -> gpui::FocusHandle {
        match self.tab().leaf(self.tab().focus) {
            Some(l) => l.handle(cx),
            None => self.active_pane().read(cx).focus_handle(cx),
        }
    }

    /// A terminal on `dev`, whose shell starts in `dir` when it's first drawn.
    pub(super) fn new_term(
        &self,
        dev: Arc<ferry_core::device::Device>,
        (src, dir, label): (String, String, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Term {
        let on_computer = src == "pc" && !ferry_core::inside::is_inside(&dir);
        let view = cx.new(|cx| TermView::new(dev, dir, label, on_computer, cx));
        let on = src.clone();
        let sub = cx.subscribe_in(&view, window, move |this, v, ev: &TermEvent, window, cx| {
            let dir = this.term_folder(v, &on, cx);
            match ev {
                TermEvent::Hide => {
                    // Later: closing it drops this subscription, which is running.
                    let v = v.clone();
                    cx.defer_in(window, move |this, window, cx| {
                        let at = this.tabs.iter().enumerate();
                        let at = at.filter_map(|(i, t)| Some((i, t.term_at(&v)?))).next();
                        if let Some((tab, leaf)) = at {
                            this.close_leaf(tab, leaf, window, cx);
                        }
                    });
                }
                TermEvent::New => v.update(cx, |t, cx| t.new_shell(&dir, cx)),
                TermEvent::CdHere => v.update(cx, |t, cx| t.cd(&dir, cx)),
                TermEvent::Kinds(at) => this.ask_kind(v.entity_id(), *at, cx),
            }
        });
        Term {
            view,
            src,
            from: None,
            _sub: Rc::new(sub),
        }
    }

    /// The folder terminal `v`, whose shell is on `src`, is sent to: that of the pane it was opened
    /// from, else of the file browser used last, when they're beside it and on its device; else its
    /// own.
    fn term_folder(&self, v: &Entity<TermView>, src: &str, cx: &gpui::App) -> String {
        let tab = self.tab();
        let from = tab.tree.leaves().into_iter().find_map(|l| match l {
            Leaf::Term(t) if t.view == *v => t.from,
            _ => None,
        });
        let from = from.and_then(|id| tab.panes().into_iter().find(|p| p.entity_id() == id));
        let last = (!tab.behind()).then(|| tab.files.clone());
        let mut there = from.into_iter().chain(last);
        there
            .find_map(|p| {
                let p = p.read(cx);
                (p.src == src).then(|| p.path.clone())
            })
            .unwrap_or_else(|| v.read(cx).dir().to_string())
    }

    /// A file browser for `tab` to have behind its terminals, in the folder one of them is in. It
    /// lists it when it's shown.
    pub(super) fn spare(&mut self, tree: &Node<Leaf>, cx: &mut Context<Self>) -> Entity<Pane> {
        let dir = tree.leaves().into_iter().find_map(|l| match l {
            Leaf::Term(t) if t.src == "pc" => Some(t.view.read(cx).dir().to_string()),
            _ => None,
        });
        let dir = dir.unwrap_or_else(crate::places::home);
        let st = self.st.clone();
        let pane = cx.new(|cx| Pane::idle(st, dir, cx));
        self.watch(&pane, cx);
        pane
    }

    /// Takes leaf `at` out of tab `tab`, not its last.
    fn take_leaf(&mut self, tab: usize, at: usize, cx: &mut Context<Self>) -> Option<Leaf> {
        let t = &self.tabs[tab];
        // Its last file browser: another goes behind the terminals left.
        let last = t.panes().len() == 1 && t.leaf(at).is_some_and(|l| l.pane().is_some());
        let spare = match last && t.count() > 1 {
            true => self.spare(&t.tree.clone(), cx),
            false => t.files.clone(),
        };
        self.tabs[tab].take(at, || spare)
    }

    /// A terminal under `pane`, in `path` of `src`: the one opened from it before, which gets the
    /// keyboard again, or a new one, as `how` asks.
    pub(super) fn open_term(
        &mut self,
        pane: &Entity<Pane>,
        (src, path): (String, String),
        how: crate::pane::OpenTerm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::pane::OpenTerm;
        if self
            .tab()
            .leaf(self.tab().focus)
            .and_then(|l| l.pane().cloned())
            .as_ref()
            != Some(pane)
        {
            self.show_pane(pane, window, cx);
        }
        let from = Some(pane.entity_id());
        let all = self.tab().tree.leaves().into_iter().enumerate();
        let there = all.filter_map(|(i, l)| match l {
            Leaf::Term(t) if t.from == from && t.src == src => Some((i, t.view.clone())),
            _ => None,
        });
        let there = there.into_iter().find(|(_, v)| match how {
            OpenTerm::Go => true,
            OpenTerm::New => false,
            // Typed into a program, a command would be what it reads.
            OpenTerm::Run(_) => v.read(cx).busy() != Some(true),
        });
        if let Some((at, view)) = there {
            if let OpenTerm::Run(c) = &how {
                view.update(cx, |t, cx| t.run(&path, c, cx));
            }
            return self.focus_leaf(at, window, cx);
        }
        if self.full(1, cx) {
            return;
        }
        if !self.can_split(self.tab().focus, Side::Down, cx) {
            return self.say_cramped(cx);
        }
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => return pane.update(cx, |p, cx| p.tell(e, true, cx)),
        };
        let label = dev.label();
        let mut term = self.new_term(dev, (src, path.clone(), label), window, cx);
        term.from = from;
        if let OpenTerm::Run(c) = &how {
            term.view.update(cx, |t, cx| t.run(&path, c, cx));
        }
        self.panel = None;
        self.put(Leaf::Term(term), Side::Down, window, cx);
    }

    /// From terminal leaf `at` back to the pane it was opened from, or the file browser used last.
    fn leave_term(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab();
        let from = match tab.leaf(at) {
            Some(Leaf::Term(t)) => t.from.and_then(|id| tab.leaf_with(id)),
            _ => None,
        };
        if let Some(to) = from.or_else(|| tab.leaf_of(&tab.files)) {
            self.focus_leaf(to, window, cx);
        }
    }

    /// Whether the shown tab has no room for `more` panes, which is said.
    pub(super) fn full(&self, more: usize, cx: &mut Context<Self>) -> bool {
        let full = self.tab().count() + more > MOST;
        if full {
            let words = format!("A tab holds up to {MOST} panes. Close one, or open a new tab.");
            self.active_pane()
                .update(cx, |p, cx| p.tell(words, true, cx));
        }
        full
    }

    /// Whether leaf `at` of the shown tab has room for another pane on its `side`.
    pub(super) fn can_split(&self, at: usize, side: Side, cx: &gpui::App) -> bool {
        !self.cramps(|t| t.insert(at, side, Node::Leaf(None)), cx)
    }

    /// Whether the shown tab, changed by `f`, would have a pane too small to use. `f` is given its
    /// panes' ids; a new pane has none.
    fn cramps(
        &self,
        f: impl FnOnce(Node<Option<gpui::EntityId>>) -> Node<Option<gpui::EntityId>>,
        cx: &gpui::App,
    ) -> bool {
        let room = self.tab_room.get();
        // Not drawn yet.
        if room.width <= px(0.) || room.height <= px(0.) {
            return false;
        }
        let gap = match crate::settings::prefs_ref(cx).layout {
            Layout::Studio => 1.,
            _ => crate::theme::size::inset(),
        };
        let was = ids(&self.tab().tree);
        let new = f(was.clone());
        was.cramps(&new, (room.width.into(), room.height.into()), gap)
    }

    pub(super) fn say_cramped(&self, cx: &mut Context<Self>) {
        let words = "There's no room for another pane there. Make the pane larger, or open a new \
                     tab.";
        self.active_pane()
            .update(cx, |p, cx| p.tell(words.into(), true, cx));
    }

    /// Puts `leaf` on the `side` of the pane with the keyboard, which goes to it.
    pub(super) fn put(
        &mut self,
        leaf: Leaf,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tab_mut();
        tab.insert(tab.focus, side, Node::Leaf(leaf), 0);
        let at = tab.focus;
        self.focus_leaf(at, window, cx);
        self.remember(cx);
    }

    /// A new pane for a database, in the shown tab: beside the file browser used last, which
    /// keeps its files, or under the databases already there. It gets the keyboard. With no room left
    /// in the tab, it's a new one.
    pub(super) fn side_pane(
        &mut self,
        (src, path): (String, String),
        like: impl Fn(&Pane) -> bool,
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let view = crate::pane::View::List;
        if self.tab().count() >= MOST {
            return self.add_tab_as(self.tab_on + 1, (src, path, view), cx);
        }
        let tab = self.tab();
        let leaves = tab.tree.leaves();
        let same = |l: &&Leaf| l.pane().is_some_and(|p| like(p.read(cx)));
        let (at, side) = match leaves.iter().rposition(same) {
            Some(at) => (at, Side::Down),
            None => (tab.leaf_of(&tab.files).unwrap_or(tab.focus), Side::Right),
        };
        if !self.can_split(at, side, cx) {
            return self.add_tab_as(self.tab_on + 1, (src, path, view), cx);
        }
        let new = self.pane_at(src, path, view, cx);
        self.watch(&new, cx);
        let leaf = Node::Leaf(Leaf::Files(new.clone()));
        self.tab_mut().insert(at, side, leaf, 0);
        self.show_new(&new, cx);
        new
    }

    /// Closes leaf `leaf` of tab `tab`: the tab with its last one. The window's last terminal leaves
    /// a file browser.
    pub(super) fn close_leaf(
        &mut self,
        tab: usize,
        leaf: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.tabs.get(tab) else { return };
        let last = t.count() < 2;
        let gone = match t.leaf(leaf) {
            None => return,
            Some(Leaf::Term(_)) if last && self.tabs.len() < 2 => {
                self.tabs[tab] = Tab::one(t.files.clone());
                self.focus_leaf(0, window, cx);
                return self.remember(cx);
            }
            Some(_) if last => return self.close_tab_of(tab, window, cx),
            Some(Leaf::Term(_)) => None,
            Some(Leaf::Files(p)) => {
                if self.keeps_unsaved(vec![p.clone()], window, cx) {
                    return;
                }
                let kept = Node::Leaf(self.closed_leaf(&Leaf::Files(p.clone()), cx));
                self.keep_closed(tab + 1, kept, 0);
                Some(p)
            }
        };
        self.take_leaf(tab, leaf, cx);
        if tab == self.tab_on {
            let at = self.tabs[tab].focus;
            self.focus_leaf(at, window, cx);
        }
        if let Some(p) = gone {
            self.check_sync(cx);
            self.let_db_go(&p, cx);
        }
        self.remember(cx);
        cx.notify();
    }

    /// Closes leaf `at` of the shown tab, leaving the rest of the tab.
    pub(super) fn close_one(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_leaf(self.tab_on, at, window, cx);
    }

    /// Closes the shown tab's panes but the file browser used last, or with only terminals, the one
    /// with the keyboard.
    pub(super) fn close_others(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keep = self.active_pane();
        let others: Vec<_> = self.panes.iter().filter(|p| **p != keep).cloned().collect();
        if self.keeps_unsaved(others, window, cx) {
            return;
        }
        let stays = self.tab().leaf_of(&keep).unwrap_or(self.tab().focus);
        for at in (0..self.tab().count()).rev() {
            if at != stays {
                self.close_leaf(self.tab_on, at, window, cx);
            }
        }
    }

    /// The pane with the keyboard fills the tab, or all of them show again.
    pub(super) fn toggle_zoom(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        tab.zoom = !tab.zoom && tab.count() > 1;
        self.panel = None;
        cx.notify();
    }

    /// Moves the pane with the keyboard to a tab of its own, after this one.
    pub(super) fn pane_to_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab();
        if let Some(leaf) = tab.leaf(tab.focus) {
            self.pane_to_strip(leaf.id(), self.tab_on + 1, window, cx);
        }
    }

    /// Makes pane `id` of the shown tab a tab of its own, before tab `to`.
    pub(super) fn pane_to_strip(
        &mut self,
        id: gpui::EntityId,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.tab().leaf_with(id) else {
            return;
        };
        // Alone, it's a tab of its own already.
        if self.tab().count() < 2 {
            return;
        }
        let Some(leaf) = self.take_leaf(self.tab_on, at, cx) else {
            return;
        };
        let new = match leaf {
            Leaf::Files(p) => Tab::one(p),
            leaf => {
                let tree = Node::Leaf(leaf);
                let spare = self.spare(&tree, cx);
                Tab::of(tree, 0, || spare)
            }
        };
        let to = to.min(self.tabs.len());
        self.tabs.insert(to, new);
        if to <= self.tab_on {
            self.tab_on += 1;
        }
        self.show_tab(to, window, cx);
        self.remember(cx);
    }

    /// Puts pane `id` of the shown tab on the `side` of leaf `to` there.
    fn move_pane(
        &mut self,
        id: gpui::EntityId,
        (to, side): (usize, Side),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.tab().leaf_with(id).filter(|from| *from != to) else {
            return;
        };
        if self.cramps(|t| t.moved(from, to, side).0, cx) {
            return self.say_cramped(cx);
        }
        let tab = self.tab_mut();
        let at;
        (tab.tree, at) = tab.tree.clone().moved(from, to, side);
        tab.zoom = false;
        self.focus_leaf(at, window, cx);
        self.remember(cx);
    }

    /// Something is dragged at `p` over leaf `at`, which has `b`: the side of it nearest to `p` is
    /// where it would go, unless it's the leaf's own (`own`).
    fn drag_over_leaf(
        &mut self,
        at: usize,
        (p, b): (gpui::Point<gpui::Pixels>, gpui::Bounds<gpui::Pixels>),
        own: bool,
        cx: &mut Context<Self>,
    ) {
        let now = (b.contains(&p) && !own).then(|| {
            let (x, y) = (p.x - b.left(), p.y - b.top());
            let (w, h) = (b.size.width, b.size.height);
            Side::nearest(x.into(), y.into(), w.into(), h.into())
        });
        let was = self.drop_at;
        match now {
            Some(side) => self.drop_at = Some((at, side)),
            None if was.is_some_and(|d| d.0 == at) => self.drop_at = None,
            None => {}
        }
        if self.drop_at != was {
            cx.notify();
        }
    }

    /// Gives the pane on the `side` of the one with the keyboard the keyboard.
    pub(super) fn focus_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if self.covered(cx).is_some() {
            return cx.propagate();
        }
        let tab = self.tab();
        if let Some(at) = tab.tree.neighbour(tab.focus, side) {
            self.focus_leaf(at, window, cx);
        }
    }

    /// Puts tab `from`'s panes on the `side` of leaf `at` of the shown tab.
    fn join_tab(
        &mut self,
        from: usize,
        (at, side): (usize, Side),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from == self.tab_on || from >= self.tabs.len() || self.full(self.tabs[from].count(), cx)
        {
            return;
        }
        let more = ids(&self.tabs[from].tree);
        if self.cramps(|t| t.insert(at, side, more), cx) {
            return self.say_cramped(cx);
        }
        let new = self.tabs.remove(from);
        if from < self.tab_on {
            self.tab_on -= 1;
        }
        let tab = self.tab_mut();
        tab.insert(at, side, new.tree, new.focus);
        let at = tab.focus;
        self.focus_leaf(at, window, cx);
        self.remember(cx);
    }

    /// The shown tab's panes, each on its own sheet, with the lines between them to drag.
    pub(super) fn tab_body(
        &self,
        paper: &dyn Fn(bool) -> gpui::Div,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let tab = self.tab().clone();
        let draw = Draw { tab: &tab, paper };
        let body = match tab.leaf(tab.focus).filter(|_| tab.zoom) {
            Some(l) => self.draw_leaf(&l, tab.focus, &draw, cx),
            None => self.draw_node(&tab.tree, &mut 0, &mut 0, &draw, cx),
        };
        let room = self.tab_room.clone();
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .relative()
            .flex()
            .child(
                gpui::canvas(move |b, _, _| room.set(b.size), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(body)
            .into_any_element()
    }

    fn draw_node(
        &self,
        node: &Node<Leaf>,
        leaf: &mut usize,
        split: &mut usize,
        draw: &Draw,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (axis, share, a, b) = match node {
            Node::Leaf(l) => {
                let at = *leaf;
                *leaf += 1;
                return self.draw_leaf(l, at, draw, cx);
            }
            Node::Split { axis, share, a, b } => (*axis, fair(*share), a, b),
        };
        let at = *split;
        *split += 1;
        let first = self.draw_node(a, leaf, split, draw, cx);
        let second = self.draw_node(b, leaf, split, draw, cx);
        let row = axis == Axis::Row;
        let part = |grow: f32, el: gpui::AnyElement| {
            div()
                .flex_1()
                .map(|mut d| {
                    d.style().flex_grow = Some(grow);
                    d
                })
                .min_w_0()
                .min_h_0()
                .flex()
                .child(el)
        };
        div()
            .size_full()
            .flex()
            .map(|d| if row { d.flex_row() } else { d.flex_col() })
            // Every edge's drag is heard here: only this split's own changes it.
            .on_drag_move(
                cx.listener(move |this, e: &gpui::DragMoveEvent<PaneEdge>, _, cx| {
                    if e.drag(cx).0 != at {
                        return;
                    }
                    let (p, b) = (e.event.position, e.bounds);
                    let (to, room, least) = match axis {
                        Axis::Row => (p.x - b.left(), b.size.width, LEAST.0),
                        Axis::Column => (p.y - b.top(), b.size.height, LEAST.1),
                    };
                    let share = dragged_share(f32::from(to), f32::from(room), least);
                    if let Some(s) = this.tab_mut().tree.share_mut(at)
                        && *s != share
                    {
                        *s = share;
                        cx.notify();
                    }
                }),
            )
            .child(part(share, first))
            .child(self.pane_edge(at, axis, cx))
            .child(part(1. - share, second))
            .into_any_element()
    }

    /// The gap between split `at`'s two parts, to drag; in Studio, a line.
    fn pane_edge(&self, at: usize, axis: Axis, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let flush = crate::settings::prefs_ref(cx).layout == Layout::Studio;
        let gap = px(crate::theme::size::inset());
        let d = div()
            .id(("pane-edge", at))
            .debug_selector(move || format!("pane-edge-{at}"))
            .flex_none();
        let d = match (axis, flush) {
            (Axis::Row, false) => d.h_full().w(gap),
            (Axis::Column, false) => d.w_full().h(gap),
            // A line alone is too thin to hit: it's also over the end of the part before it.
            (Axis::Row, true) => d
                .h_full()
                .w(px(4.))
                .ml(px(-3.))
                .border_r_1()
                .border_color(t.line),
            (Axis::Column, true) => d.w_full().h(px(4.)).mt(px(-3.)),
        };
        let d = match axis {
            Axis::Row => d.cursor_col_resize(),
            Axis::Column => d.cursor_row_resize(),
        };
        crate::split::with_tip(d)
            .on_drag(PaneEdge(at), |_, _, _, cx| cx.new(|_| gpui::Empty))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                if e.click_count() < 2 {
                    return;
                }
                if let Some(s) = this.tab_mut().tree.share_mut(at) {
                    *s = 0.5;
                }
                this.remember(cx);
                cx.notify();
            }))
            .into_any_element()
    }

    fn draw_leaf(
        &self,
        leaf: &Leaf,
        at: usize,
        draw: &Draw,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        // Of several, the one with the keyboard is edged with the accent.
        let on = at == draw.tab.focus;
        let sheet = match leaf {
            Leaf::Files(p) => {
                let several = draw.tab.count() > 1;
                let place = several.then_some(at);
                let (moved, bar) = p.update(cx, |p, _| {
                    let moved = std::mem::replace(&mut p.place, place) != place;
                    (moved, p.has_bar())
                });
                // Drawn again only when it (or something in it) changed, or the whole window is
                // refreshed: the choices, colours, focus and a drag in progress all do that. Its
                // place in the tab is told it here, so with another it's drawn whatever it kept.
                let view = gpui::AnyView::from(p.clone());
                let view = if moved {
                    view.into_any_element()
                } else {
                    view.cached(gpui::StyleRefinement::default().size_full())
                        .into_any_element()
                };
                (draw.paper)(on && several)
                    .flex()
                    .flex_col()
                    .when(several && !bar, |d| d.child(self.pane_head(p, at, on, cx)))
                    .child(div().flex_1().min_h_0().child(view))
                    .into_any_element()
            }
            // Its own sheet, edged while it has the keyboard.
            Leaf::Term(x) => div()
                .size_full()
                .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                    if this.tab().focus != at {
                        this.focus_leaf(at, window, cx);
                    }
                }))
                .on_action(
                    cx.listener(move |this, _: &crate::pane::ToggleTerminal, window, cx| {
                        this.leave_term(at, window, cx)
                    }),
                )
                .child(x.view.clone())
                .into_any_element(),
        };
        let over = self
            .drop_at
            .filter(|d| d.0 == at && cx.has_active_drag())
            .map(|d| d.1);
        div()
            .id(("leaf", at))
            .debug_selector(move || format!("paper-{at}"))
            .relative()
            .size_full()
            .flex()
            // A tab or another pane dropped on a pane shares its room, on the side it's dropped
            // nearest to.
            .on_drag_move(
                cx.listener(move |this, e: &gpui::DragMoveEvent<DraggedTab>, _, cx| {
                    let own = e.drag(cx).i == this.tab_on;
                    this.drag_over_leaf(at, (e.event.position, e.bounds), own, cx);
                }),
            )
            .on_drag_move(
                cx.listener(move |this, e: &gpui::DragMoveEvent<DraggedPane>, _, cx| {
                    let own = this.tab().leaf_with(e.drag(cx).id) == Some(at);
                    this.drag_over_leaf(at, (e.event.position, e.bounds), own, cx);
                }),
            )
            .on_drop(cx.listener(move |this, d: &DraggedPane, window, cx| {
                if let Some(to) = this.drop_at.take().filter(|to| to.0 == at) {
                    this.move_pane(d.id, to, window, cx);
                }
            }))
            .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| {
                if let Some(to) = this.drop_at.take().filter(|to| to.0 == at) {
                    this.join_tab(d.i, to, window, cx);
                }
            }))
            .child(sheet)
            .when_some(over, |d, side| {
                let half = gpui::relative(0.5);
                d.child(
                    div()
                        .debug_selector(|| "drop-here".into())
                        .absolute()
                        .map(|d| match side {
                            Side::Left => d.left_0().top_0().bottom_0().w(half),
                            Side::Right => d.right_0().top_0().bottom_0().w(half),
                            Side::Up => d.left_0().right_0().top_0().h(half),
                            Side::Down => d.left_0().right_0().bottom_0().h(half),
                        })
                        .rounded(crate::theme::size::r12())
                        .border_2()
                        .border_color(t.accent)
                        .bg(gpui::Hsla::from(t.accent).opacity(0.12)),
                )
            })
            .into_any_element()
    }

    /// The line over a pane that shares its tab and has no bar for its grip and Close: a book or
    /// Find duplicates.
    fn pane_head(
        &self,
        pane: &Entity<Pane>,
        at: usize,
        on: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let p = pane.read(cx);
        let (name, kind) = (p.tab_name(cx), p.kind());
        let focus = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if this.tab().focus != at {
                this.focus_leaf(at, window, cx);
            }
        };
        div()
            .id(("pane-head", at))
            .flex_none()
            .h(px(PANE_HEAD))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_1()
            .border_b_1()
            .border_color(t.line)
            .text_xs()
            .text_color(if on { t.text } else { t.muted })
            .child(
                pane_grip(pane.entity_id(), name.clone(), t)
                    .debug_selector(move || format!("grip-pane-{at}")),
            )
            .child(crate::widgets::sized_icon(
                super::tabs::kind_icon(kind),
                12.,
                if on { t.accent } else { t.subtle },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .line_clamp(1)
                    .child(name),
            )
            .child(
                div()
                    .debug_selector(move || format!("close-pane-{at}"))
                    .child(icon_button(
                        ("close-pane", at),
                        Icon::Close,
                        crate::pane::keys("Close pane (⌘W)", "Close pane (Ctrl+W)"),
                        true,
                        t,
                        cx.listener(move |this, _, window, cx| this.close_one(at, window, cx)),
                    )),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, window, cx| focus(this, window, cx)),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    focus(this, window, cx);
                    this.split_menu = Some(SplitMenu::new(e.position));
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// The button that splits a tab, and its menu when it's open.
    pub(super) fn split_button(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let button = icon_button(
            "split",
            Icon::Split,
            "Split this tab: another file browser or a terminal beside it",
            true,
            t,
            cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                this.split_menu = match this.split_menu {
                    Some(_) => None,
                    None => Some(SplitMenu::new(e.position())),
                };
                cx.notify();
            }),
        );
        div()
            .flex_none()
            .debug_selector(|| "split".into())
            .child(button)
            .into_any_element()
    }

    /// The split button's menu, when it's open, and its open submenu, which is drawn beside it.
    pub(super) fn split_menu_view(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        use crate::pane::keys;
        let Some(menu) = &self.split_menu else {
            return vec![];
        };
        let t = theme(cx);
        let tab = self.tab();
        let several = tab.count() > 1;
        type Do = fn(&mut Ferry, &mut Window, &mut Context<Ferry>);
        let item = |id: &'static str,
                    ic: Icon,
                    label: &'static str,
                    keys: &'static str,
                    enabled: bool,
                    f: Do,
                    cx: &mut Context<Self>| {
            crate::widgets::menu_item(
                id,
                ic,
                label,
                keys,
                enabled,
                t,
                cx.listener(move |this, _, window, cx| {
                    this.split_menu = None;
                    f(this, window, cx);
                    cx.notify();
                }),
            )
            .debug_selector(move || id.into())
        };
        let zoom = match tab.zoom {
            true => "Show all panes",
            false => "Maximise pane",
        };
        let right = self.can_split(tab.focus, Side::Right, cx);
        let down = self.can_split(tab.focus, Side::Down, cx);
        let sub = match menu.sub {
            Some(Side::Right) if right => Some((&menu.items[0], "sp-right", Side::Right)),
            Some(Side::Down) if down => Some((&menu.items[1], "sp-down", Side::Down)),
            _ => None,
        };
        // Beside the menu, not in it: GPUI panics on a `deferred` in another.
        let sub = sub.and_then(|(place, prefix, side)| {
            let items = self.kind_items(prefix, Place::Split(side), cx);
            let at = menu.sub_at.clone();
            let sub = crate::widgets::menu_box(t)
                .id("split-sub")
                .role(gpui::Role::Menu)
                .children(items);
            let set = move |b| at.set(Some(b));
            Some(crate::pane::menu::placed_beside(place.get()?, sub, set, 2))
        });
        let m = crate::widgets::menu_box(t)
            .child(self.split_item(
                "sp-right",
                (Icon::Split, "Split right"),
                Side::Right,
                right,
                cx,
            ))
            .child(self.split_item(
                "sp-down",
                (Icon::SplitDown, "Split down"),
                Side::Down,
                down,
                cx,
            ))
            .child(crate::widgets::separator(t))
            .child(item(
                "sp-zoom",
                Icon::FullScreen,
                zoom,
                keys("⇧⌘↩", "Ctrl+Shift+Enter"),
                several,
                |this, _, cx| this.toggle_zoom(cx),
                cx,
            ))
            .child(item(
                "sp-tab",
                Icon::NewTab,
                "Move pane to a new tab",
                "",
                several,
                |this, w, cx| this.pane_to_tab(w, cx),
                cx,
            ))
            .child(item(
                "sp-close",
                Icon::Close,
                "Close pane",
                keys("⌘W", "Ctrl+W"),
                several,
                |this, w, cx| this.close_one(this.tab().focus, w, cx),
                cx,
            ))
            .child(item(
                "sp-others",
                Icon::Close,
                "Close the other panes",
                keys("⌘\\", "Ctrl+\\"),
                several,
                |this, w, cx| this.close_others(w, cx),
                cx,
            ));
        let m = gpui::deferred(
            gpui::anchored().position(menu.at).snap_to_window().child(
                m.id("split-menu")
                    .role(gpui::Role::Menu)
                    .occlude()
                    .on_mouse_down_out(cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                        let in_sub = this.split_menu.as_ref().is_some_and(|m| {
                            m.sub.is_some()
                                && m.sub_at.get().is_some_and(|b| b.contains(&e.position))
                        });
                        if !in_sub {
                            this.split_menu = None;
                            cx.notify();
                        }
                    })),
            ),
        )
        .with_priority(1)
        .into_any_element();
        std::iter::once(m).chain(sub).collect()
    }

    /// Split right ▸ or Split down ▸, which opens the kinds of pane beside it: with the pointer on
    /// its chevron, or a click. Not `enabled`, there's no room for another pane there.
    fn split_item(
        &self,
        id: &'static str,
        (icon, label): (Icon, &'static str),
        side: Side,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let Some(menu) = &self.split_menu else {
            return gpui::Empty.into_any_element();
        };
        let keys = if enabled { "" } else { "›" };
        let d = crate::widgets::menu_item(id, icon, label, keys, enabled, t, |_, _, _| {})
            .debug_selector(move || id.into());
        if !enabled {
            return d.into_any_element();
        }
        let open = menu.sub == Some(side);
        let place = menu.items[usize::from(side == Side::Down)].clone();
        let show = move |this: &mut Self, cx: &mut Context<Self>| {
            if let Some(m) = this.split_menu.as_mut().filter(|m| m.sub != Some(side)) {
                m.sub = Some(side);
                m.sub_at.set(None);
                cx.notify();
            }
        };
        let me = cx.entity().downgrade();
        d.relative()
            .child(
                gpui::canvas(
                    move |b, window, _| place.set(Some((b, window.viewport_size().width))),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(crate::widgets::submenu_button(
                gpui::SharedString::from(format!("{id}-more")),
                open,
                t,
                move |_, cx| {
                    let _ = me.update(cx, |this, cx| show(this, cx));
                },
            ))
            .when(open, |d| d.bg(t.hover_strong))
            // The pointer on the other one closes this one's.
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                if let Some(m) = &mut this.split_menu
                    && *on
                    && m.sub.is_some_and(|s| s != side)
                {
                    m.sub = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| show(this, cx)))
            .into_any_element()
    }
}

/// `tree` with each pane's id for it.
fn ids(tree: &Node<Leaf>) -> Node<Option<gpui::EntityId>> {
    let ids = tree.clone().filter_map(&mut |l| Some(Some(l.id())));
    ids.expect("every leaf is kept")
}

/// What drawing a tab's panes needs of the window.
struct Draw<'a> {
    tab: &'a Tab,
    /// A raised sheet, edged with the accent or not.
    paper: &'a dyn Fn(bool) -> gpui::Div,
}

/// The first part's share when the line after it is dragged `to` px into a `room` of px, neither
/// part under `least` px while there's room for both.
fn dragged_share(to: f32, room: f32, least: f32) -> f32 {
    if room <= 0. {
        return 0.5;
    }
    let lo = (least / room).min(0.5);
    fair((to / room).clamp(lo, 1. - lo))
}

#[cfg(test)]
#[test]
fn a_dragged_line_leaves_both_panes_usable() {
    assert_eq!(dragged_share(300., 1000., 200.), 0.3);
    assert_eq!(dragged_share(-50., 1000., 200.), 0.2);
    assert_eq!(dragged_share(990., 1000., 200.), 0.8);
    // Too narrow for two: half each.
    assert_eq!(dragged_share(10., 300., 200.), 0.5);
    assert_eq!(dragged_share(10., 0., 200.), 0.5);
}
