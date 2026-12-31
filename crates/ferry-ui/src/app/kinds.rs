//! What a pane is, and changing it: the menus that pick a kind for a new pane or tab, or for one
//! that's there.

use super::tab::*;
use super::tabs::kind_icon;
use super::*;
use crate::pane::{Half, Opening, TabKind};
use ferry_core::panes::{Node, Side};
use gpui::SharedString;

/// The button at the start of a pane's status bar, marked with what the pane is: `click` is given
/// where it was clicked.
pub(crate) fn kind_button(
    icon: Icon,
    t: crate::theme::Theme,
    click: impl Fn(gpui::Point<gpui::Pixels>, &mut Window, &mut gpui::App) + 'static,
) -> gpui::AnyElement {
    div()
        .flex_none()
        .debug_selector(|| "pane-kind".into())
        .child(icon_button(
            "pane-kind",
            icon,
            "Change what this pane shows",
            true,
            t,
            move |e: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                click(e.position(), window, cx)
            },
        ))
        .into_any_element()
}

/// The kinds of pane a menu offers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum New {
    Files,
    Term,
    Editor,
    Document,
    Compare,
    Database,
}

impl New {
    const ALL: [New; 6] = [
        New::Files,
        New::Term,
        New::Editor,
        New::Document,
        New::Compare,
        New::Database,
    ];

    fn id(self) -> &'static str {
        match self {
            New::Files => "files",
            New::Term => "term",
            New::Editor => "editor",
            New::Document => "document",
            New::Compare => "compare",
            New::Database => "database",
        }
    }

    fn label(self) -> &'static str {
        match self {
            New::Files => "File browser",
            New::Term => "Terminal",
            New::Editor => "Editor",
            New::Document => "Document",
            New::Compare => "Compare two files",
            New::Database => "Database",
        }
    }

    fn icon(self) -> Icon {
        match self {
            New::Files => Icon::Folder,
            New::Term => Icon::Terminal,
            New::Editor => kind_icon(TabKind::Editor),
            New::Document => kind_icon(TabKind::Document),
            New::Compare => kind_icon(TabKind::Compare),
            New::Database => Icon::Database,
        }
    }

    /// How many files it shows.
    fn files(self) -> usize {
        match self {
            New::Files | New::Term => 0,
            New::Editor | New::Document | New::Database => 1,
            New::Compare => 2,
        }
    }

    fn of(kind: TabKind) -> New {
        match kind {
            TabKind::Files | TabKind::Search | TabKind::Duplicates => New::Files,
            TabKind::Database => New::Database,
            TabKind::Editor => New::Editor,
            TabKind::Document => New::Document,
            TabKind::Compare => New::Compare,
        }
    }
}

/// Where a pane of a kind picked goes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Place {
    /// Beside or under the pane with the keyboard.
    Split(Side),
    /// A tab of its own, after the one shown.
    Tab,
    /// In place of this pane.
    Change(gpui::EntityId),
}

/// The menu of kinds: a pane's, or the New tab button's.
pub(super) struct KindMenu {
    at: gpui::Point<gpui::Pixels>,
    to: Place,
}

/// Files for a pane to show, and the device they're on.
type Files = (String, Vec<String>);

impl Ferry {
    /// A new pane of kind `new` on the `side` of the one with the keyboard.
    pub(super) fn split_pane(
        &mut self,
        new: New,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.make(new, Place::Split(side), window, cx);
    }

    /// Opens the menu that changes the pane `of`.
    pub(super) fn ask_kind(
        &mut self,
        of: gpui::EntityId,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.kind_menu = Some(KindMenu {
            at,
            to: Place::Change(of),
        });
        cx.notify();
    }

    /// Opens the menu that picks what a new tab starts with.
    pub(super) fn ask_tab_kind(&mut self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        self.kind_menu = Some(KindMenu { at, to: Place::Tab });
        cx.notify();
    }

    pub(super) fn kind_menu_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let menu = self.kind_menu.as_ref()?;
        let prefix = match menu.to {
            Place::Change(_) => "kind",
            _ => "tab-kind",
        };
        let m = crate::widgets::menu_box(theme(cx))
            .children(self.kind_items(prefix, menu.to, cx))
            .id("kind-menu")
            .role(gpui::Role::Menu)
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.kind_menu = None;
                cx.notify();
            }));
        let m = gpui::anchored().position(menu.at).snap_to_window().child(m);
        Some(gpui::deferred(m).with_priority(1).into_any_element())
    }

    /// The kinds as a menu's items: the one a pane is now is ticked, and one that asks for a file
    /// ends in "…".
    pub(super) fn kind_items(
        &self,
        prefix: &'static str,
        to: Place,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        use crate::pane::keys;
        let t = theme(cx);
        let now = match to {
            Place::Change(id) => self.leaf_by(id).map(|(_, _, l)| match l {
                Leaf::Term(_) => New::Term,
                Leaf::Files(p) => New::of(p.read(cx).kind()),
            }),
            _ => None,
        };
        let item = |new: New| {
            let id = SharedString::from(format!("{prefix}-{}", new.id()));
            let asks = Some(new) != now && self.fitting(new, to, cx).1.len() < new.files();
            let label = match asks {
                true => format!("{}…", new.label()),
                false => new.label().to_string(),
            };
            let keys = match (new, to) {
                (New::Files, Place::Split(Side::Right)) => keys("⌘D", "Ctrl+D"),
                (New::Files, Place::Split(Side::Down)) => keys("⇧⌘D", "Ctrl+Shift+D"),
                (New::Files, Place::Tab) => keys("⌘T", "Ctrl+T"),
                _ => "",
            };
            let icon = match Some(new) == now {
                true => Icon::Check,
                false => new.icon(),
            };
            let name = id.to_string();
            crate::widgets::menu_item(
                id,
                icon,
                label,
                keys,
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    (this.kind_menu, this.split_menu) = (None, None);
                    if Some(new) != now {
                        this.make(new, to, window, cx);
                    }
                    cx.notify();
                }),
            )
            .debug_selector(move || name)
            .into_any_element()
        };
        New::ALL.into_iter().map(item).collect()
    }

    /// The pane `id` is: its tab, its place there, and it.
    fn leaf_by(&self, id: gpui::EntityId) -> Option<(usize, usize, Leaf)> {
        let mut tabs = self.tabs.iter().enumerate();
        tabs.find_map(|(i, t)| {
            let at = t.leaf_with(id)?;
            Some((i, at, t.leaf(at)?))
        })
    }

    /// The pane whose folder and files a new one at `to` starts from.
    fn source(&self, to: Place) -> Option<Leaf> {
        match to {
            Place::Change(id) => self.leaf_by(id).map(|l| l.2),
            _ if self.tab().behind() => self.tab().leaf(self.tab().focus),
            _ => Some(Leaf::Files(self.active_pane())),
        }
    }

    /// The files at hand that a pane of kind `new` can show, no more than it shows: the ones
    /// picked in the pane it starts from, or the one that pane shows.
    fn fitting(&self, new: New, to: Place, cx: &gpui::App) -> Files {
        let most = new.files();
        let Some(Leaf::Files(p)) = self.source(to).filter(|_| most > 0) else {
            return ("pc".into(), vec![]);
        };
        let p = p.read(cx);
        let mut files = p.at_hand(most, cx);
        files.retain(|(path, _)| {
            let name = ferry_core::device::basename(path);
            match new {
                New::Editor | New::Compare => Pane::opens_as_text(name) != Some(false),
                New::Database => crate::db::opens(name),
                _ => true,
            }
        });
        // One too big to compare would only say so.
        if new == New::Compare {
            files.retain(|(_, size)| *size <= crate::preview::COMPARE_MAX);
        }
        (p.src.clone(), files.into_iter().map(|f| f.0).collect())
    }

    /// Why there can't be a pane at `to`, said; `false` when there can.
    fn stopped(&mut self, to: Place, cx: &mut Context<Self>) -> bool {
        match to {
            Place::Tab => false,
            Place::Split(side) => {
                if self.full(1, cx) {
                    return true;
                }
                let cramped = !self.can_split(self.tab().focus, side, cx);
                if cramped {
                    self.say_cramped(cx);
                }
                cramped
            }
            Place::Change(id) => {
                let words = match self.leaf_by(id) {
                    None => return true,
                    Some((_, _, Leaf::Files(p))) => p.read(cx).held(cx),
                    Some((_, _, Leaf::Term(t))) => match t.view.read(cx).busy() {
                        Some(false) => None,
                        Some(true) => Some(
                            "A program is running in this terminal. Stop it or wait for it to \
                             finish, then change the pane."
                                .to_string(),
                        ),
                        // Asked for again, it's done.
                        None if self.sure == Some(id) => None,
                        None => {
                            self.sure = Some(id);
                            Some(
                                "Ferry can't tell whether a program is running in this terminal, \
                                 and changing the pane ends it. Choose again to change it anyway."
                                    .to_string(),
                            )
                        }
                    },
                };
                let Some(words) = words else { return false };
                let pane = match self.leaf_by(id) {
                    Some((_, _, Leaf::Files(p))) => p,
                    _ => self.active_pane(),
                };
                pane.update(cx, |p, cx| {
                    p.tell(words, true, cx);
                    p.keep_keys(cx);
                });
                true
            }
        }
    }

    /// Makes a pane of kind `new` at `to`, asking for the files it needs when they aren't at
    /// hand.
    pub(super) fn make(
        &mut self,
        new: New,
        to: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stopped(to, cx) {
            return;
        }
        let (src, mut files) = self.fitting(new, to, cx);
        let more = new.files() - files.len();
        if more == 0 {
            return self.make_with(new, to, (src, files), window, cx);
        }
        // The ones asked for are the computer's: they don't go with a phone's.
        if src != "pc" {
            files.clear();
        }
        let more = new.files() - files.len();
        let prompt: SharedString = match (new, files.first()) {
            (New::Compare, Some(f)) => {
                format!("Compare with {}", ferry_core::device::basename(f)).into()
            }
            (New::Compare, None) => "Compare".into(),
            _ => "Open".into(),
        };
        let picked = crate::browse::paths(
            cx,
            gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: more > 1,
                prompt: Some(prompt),
            },
        );
        cx.spawn_in(window, async move |this, cx| {
            let got = match picked.await {
                Ok(Ok(Some(got))) => got,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.active_pane().update(cx, |p, cx| p.tell(e, true, cx))
                    });
                    return;
                }
                _ => return,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                files.extend(got.iter().map(|p| ferry_core::platform::app_path(p)));
                let wrong = match new {
                    New::Compare if files.len() != 2 => Some("Choose two files to compare."),
                    New::Database if !crate::db::opens(ferry_core::device::basename(&files[0])) => {
                        Some("Ferry can't open that file as a database.")
                    }
                    _ => None,
                };
                if let Some(words) = wrong {
                    return this
                        .active_pane()
                        .update(cx, |p, cx| p.tell(words.into(), true, cx));
                }
                // Work may have started while the files were chosen.
                if !this.stopped(to, cx) {
                    this.make_with(new, to, ("pc".into(), files), window, cx);
                }
            });
        })
        .detach();
    }

    fn make_with(
        &mut self,
        new: New,
        to: Place,
        (src, mut files): Files,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = match new {
            New::Files => {
                // The file browser this pane was before.
                if let Place::Change(id) = to
                    && let Some(p) = self.behind.remove(&id)
                {
                    return self.place(Leaf::Files(p), to, window, cx);
                }
                let pane = self.browser_from(to, cx);
                return self.place(Leaf::Files(pane), to, window, cx);
            }
            New::Term => {
                let (src, dir) = self.folder_of(to, cx);
                let dev = match self.st.source(Some(&src)) {
                    Ok(d) => d,
                    Err(e) => {
                        return self.active_pane().update(cx, |p, cx| p.tell(e, true, cx));
                    }
                };
                let label = dev.label();
                let term = self.new_term(dev, (src, dir, label), window, cx);
                return self.place(Leaf::Term(term), to, window, cx);
            }
            New::Editor => Opening::Text(files.remove(0)),
            New::Document => Opening::File(files.remove(0)),
            New::Compare => {
                let b = files.remove(1);
                Opening::Compare(Half::File(files.remove(0)), Half::File(b))
            }
            New::Database => {
                let path = files.remove(0);
                let pane = self.holder(src, &path, cx);
                pane.update(cx, |p, cx| {
                    p.open_db(
                        crate::folder::Entry {
                            name: ferry_core::device::basename(&path).to_string(),
                            path,
                            ..Default::default()
                        },
                        cx,
                    );
                });
                return self.place(Leaf::Files(pane), to, window, cx);
            }
        };
        let pane = self.holder(src, what.path(), cx);
        pane.update(cx, |p, cx| p.open_one(what, cx));
        self.place(Leaf::Files(pane), to, window, cx);
    }

    /// A pane, in no tab yet, for file `path` on `src`: at its folder.
    fn holder(&mut self, src: String, path: &str, cx: &mut Context<Self>) -> Entity<Pane> {
        let dir = ferry_core::device::dirname(path);
        let pane = self.pane_at(src, dir, crate::pane::View::List, cx);
        self.watch(&pane, cx);
        pane
    }

    /// The folder a pane at `to` starts in, and its device.
    fn folder_of(&self, to: Place, cx: &gpui::App) -> (String, String) {
        match self.source(to) {
            Some(Leaf::Term(t)) => (t.src.clone(), t.view.read(cx).dir().to_string()),
            Some(Leaf::Files(p)) => {
                let p = p.read(cx);
                (p.src.clone(), p.path.clone())
            }
            None => ("pc".into(), crate::places::home()),
        }
    }

    /// A file browser at the folder of the pane it starts from, shown as that one shows it.
    fn browser_from(&mut self, to: Place, cx: &mut Context<Self>) -> Entity<Pane> {
        let (src, dir) = self.folder_of(to, cx);
        let (view, root) = match self.source(to) {
            Some(Leaf::Files(p)) if p.read(cx).shows_files() => {
                let p = p.read(cx);
                (p.view, p.col_root())
            }
            _ => (crate::pane::View::List, None),
        };
        let pane = self.pane_at(src, dir, view, cx);
        if root.is_some() {
            pane.update(cx, |p, cx| p.restore_columns(root, cx));
        }
        self.watch(&pane, cx);
        pane
    }

    /// Puts `leaf` at `to`, with the keyboard in it.
    fn place(&mut self, leaf: Leaf, to: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = None;
        match to {
            Place::Split(side) => self.put(leaf, side, window, cx),
            Place::Tab => {
                let tab = self.tab_from(Node::Leaf(leaf), 0, cx);
                self.tabs.insert(self.tab_on + 1, tab);
                self.show_tab(self.tab_on + 1, window, cx);
                self.remember(cx);
            }
            Place::Change(id) => self.change_leaf(id, leaf, window, cx),
        }
        cx.notify();
    }

    /// Puts `leaf` in place of the pane `id`. A file browser replaced is kept behind it, as it
    /// was, for when the pane is changed back.
    fn change_leaf(
        &mut self,
        id: gpui::EntityId,
        leaf: Leaf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sure = None;
        let Some((tab, at, old)) = self.leaf_by(id) else {
            return;
        };
        let new = leaf.id();
        let browser = |p: &Entity<Pane>| {
            let p = p.read(cx);
            p.shows_files() && p.dupes_view().is_none() && !p.playing(cx)
        };
        let before = self.behind.remove(&id);
        let before = match &old {
            Leaf::Files(p) if browser(p) => Some(p.clone()),
            _ => before,
        };
        let shows = matches!(&leaf, Leaf::Files(p) if p.read(cx).shows_files());
        let (mut leaf, mut i) = (Some(leaf), 0);
        let tree = self.tabs[tab].tree.clone().filter_map(&mut |l| {
            i += 1;
            if i - 1 == at { leaf.take() } else { Some(l) }
        });
        let Some(tree) = tree else { return };
        let (focus, zoom) = (self.tabs[tab].focus, self.tabs[tab].zoom);
        self.tabs[tab] = self.tab_from(tree, focus, cx);
        self.tabs[tab].zoom = zoom;
        if let (false, Some(p)) = (shows, before) {
            self.behind.insert(new, p);
        }
        if let Leaf::Files(p) = &old {
            self.let_db_go(p, cx);
        }
        self.check_sync(cx);
        if tab == self.tab_on {
            self.focus_leaf(at, window, cx);
        }
        self.remember(cx);
    }

    /// Shows `what`, on `src`, in a pane of its own beside the files: under the last such pane
    /// there, or in a new tab when there's no room. One that shows it already comes forward.
    pub(super) fn open_beside(
        &mut self,
        src: String,
        what: Opening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let there = self.find_pane(cx, |p| p.src == src && p.one() == Some(&what));
        if let Some(p) = there {
            return self.show_pane(&p, window, cx);
        }
        let dir = ferry_core::device::dirname(what.path());
        let pane = self.side_pane((src, dir), |p| p.one().is_some(), cx);
        pane.update(cx, |p, cx| p.open_one(what, cx));
    }
}
