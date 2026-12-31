//! The Editor view: the pane's folder as a tree beside the text files open in tabs. It's one of the
//! pane's views, picked in the status bar; a text file opened from another view shows it too, and
//! closing its last tab goes back to that view. As in VS Code, a file opened from the tree or the
//! list goes in the preview tab (in italics), in place of the one there, until it's changed or
//! double-clicked.

use super::*;
use crate::scrollbar::Scrollbars;
use crate::widgets::Named as _;
use ferry_core::git::State;

/// The tree's right edge, dragged to make it wider or narrower.
struct TreeEdge;

/// The view the Editor goes back to when its last tab closes: the one a file was opened from.
/// A view picked stays, the Editor too.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Return(Option<View>);

impl Return {
    /// A file was opened while `now` was shown.
    pub(super) fn opened(&mut self, now: View) {
        if now != View::Code {
            self.0 = Some(now);
        }
    }

    /// A view was picked.
    pub(super) fn picked(&mut self) {
        self.0 = None;
    }

    /// The last tab closed: the view to show instead, if any.
    pub(super) fn emptied(&mut self) -> Option<View> {
        self.0.take()
    }
}

/// What an Editor tab's menu item does.
type DocAct = Box<dyn Fn(&mut Pane, &mut Context<Pane>)>;

/// How many of the Editor's closed tabs ⇧⌘T can open again.
const CLOSED_DOCS_KEPT: usize = 20;

/// A tab of the Editor's, closed: the file it showed, on the device it was on.
pub(super) struct ClosedDoc {
    src: String,
    /// A text file is edited again; any other file is shown again as it was, in the preview
    /// tab (`kept` false) or a tab of its own.
    file: ClosedFile,
}

enum ClosedFile {
    Text(String),
    Shown { e: Entry, kept: bool },
}

/// A tab's close button, shown only while the pointer is on the tab, laid over the end of its
/// name (as the panes' tabs have it) on the tab's own colours. A tab with changes not saved
/// keeps a dot at its end, which the button covers.
#[allow(clippy::too_many_arguments)]
fn tab_close(
    group: SharedString,
    id: gpui::ElementId,
    label: String,
    dirty: bool,
    on: bool,
    t: crate::theme::Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Vec<gpui::AnyElement> {
    let dot = dirty.then(|| {
        div()
            .flex_none()
            .size(px(8.))
            .rounded_full()
            .bg(t.text)
            .into_any_element()
    });
    let close = crate::widgets::hover_over(
        group,
        if on { t.bg } else { t.side },
        (!on).then_some(t.hover),
        icon_button(id, Icon::Close, label, true, t, on_click),
    )
    .pr_1()
    .into_any_element();
    dot.into_iter().chain([close]).collect()
}

/// A tab of the Editor view: as wide as its name, from `TAB_MIN` (a short one is still easy to
/// hit) to `TAB_MAX` (a longer one is cut short), as the panes' tabs are; in italics while it's
/// the preview tab, and lit while shown.
fn doc_tab(
    id: gpui::ElementId,
    group: SharedString,
    name: String,
    on: bool,
    loose: bool,
    t: crate::theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .group(group)
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .relative()
        .pl_3()
        .pr_3()
        .h(px(32.))
        .flex_none()
        .min_w(px(crate::app::TAB_MIN))
        .max_w(px(crate::app::TAB_MAX))
        .border_r_1()
        .border_color(t.line)
        .text_sm()
        .when(loose, |d| d.italic())
        .when(on, |d| d.bg(t.bg))
        .when(!on, |d| d.text_color(t.muted).hover(|s| s.bg(t.hover)))
        // One clamped line, as the panes' tabs have: GPUI keeps a nowrap text's first size.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_ellipsis()
                .line_clamp(1)
                .child(name),
        )
}

/// An archive shown as a folder in the tree (`code_rows`) as the file it is, for its menu and
/// for dragging it; anything else as it is.
fn archive_file(e: &Entry) -> Entry {
    match e.path.strip_suffix('!') {
        Some(file) if e.dir && ferry_core::inside::is_inside(&e.path) => Entry {
            dir: false,
            path: file.to_string(),
            ..e.clone()
        },
        _ => e.clone(),
    }
}

/// The folders of the tree topped by `root` to open for `path` to show in it: each it's in
/// below `root`, the nearest first (an archive's folder too, "b.zip!").
fn folders_down(root: &str, path: &str) -> Vec<String> {
    let root = root.trim_end_matches('/');
    let mut out = vec![];
    let mut dir = dirname(path);
    while dir.len() > root.len() && dir != "/" && dir.starts_with(root) {
        let up = dirname(&dir);
        out.push(std::mem::replace(&mut dir, up));
    }
    out
}

/// Folders first, then by name.
fn tree_order(es: &[Entry]) -> Vec<Entry> {
    let mut es = es.to_vec();
    es.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| ferry_core::device::name_order(&a.name, &b.name))
    });
    es
}

impl Pane {
    /// The text file shown in the Editor view, if that's what's shown.
    pub(super) fn doc(&self) -> Option<&Entity<FileEditor>> {
        match self.docs.get(self.doc_at) {
            Some(Doc::Text { ed: e, .. }) if !self.peek_on => Some(e),
            _ => None,
        }
    }

    /// The text files open in the Editor view.
    pub(crate) fn editors(&self) -> impl Iterator<Item = &Entity<FileEditor>> {
        self.docs.iter().filter_map(|d| match d {
            Doc::Text { ed: e, .. } => Some(e),
            Doc::File(..) => None,
        })
    }

    /// The path of the file in tab `d`.
    pub(super) fn doc_path(d: &Doc, cx: &App) -> String {
        match d {
            Doc::Text { ed: e, .. } => e.read(cx).path().to_string(),
            Doc::File(e, _) => e.path.clone(),
        }
    }

    /// The text shown goes to its next change since the last commit (`back`: the one before),
    /// with the keyboard: asked while the keyboard is elsewhere in the pane.
    pub(super) fn go_to_change(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.doc() {
            let text = d.read(cx).text.clone();
            text.update(cx, |e, cx| {
                e.focus(window, cx);
                e.go_to_change(back, cx);
            });
        }
    }

    pub(super) fn show_doc(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.docs.len() {
            self.doc_at = i;
            self.peek_on = false;
            self.focus_next = true;
            cx.notify();
        }
    }

    /// Tab `i` kept open: if it's the preview tab, it's a tab of its own now.
    pub(super) fn keep_doc(&mut self, i: usize, cx: &mut Context<Self>) {
        if matches!(self.docs.get(i), Some(Doc::Text { ed, .. }) if Some(ed) == self.loose.as_ref())
        {
            self.loose = None;
            cx.notify();
        }
    }

    /// Takes the preview tab's text file away, unless it was changed (then it stays, kept), and
    /// says where its tab was.
    pub(super) fn take_loose(&mut self, cx: &App) -> Option<usize> {
        let ed = self.loose.take()?;
        let i = self
            .docs
            .iter()
            .position(|d| matches!(d, Doc::Text { ed: e, .. } if *e == ed))?;
        // Its changes would be lost: `leave` asks, and a preview never does.
        if ed.read(cx).is_dirty(cx) {
            return None;
        }
        drop(self.docs.remove(i));
        if self.doc_at > i {
            self.doc_at -= 1;
        }
        Some(i)
    }

    /// Closes tab `i`: with changes not saved, it's shown and closes once asked
    /// (`FileEditor::leave`).
    fn close_doc(&mut self, i: usize, cx: &mut Context<Self>) {
        let ed = match self.docs.get(i) {
            Some(Doc::Text { ed: e, .. }) => e.clone(),
            Some(Doc::File(..)) => return self.drop_doc_at(i, cx),
            None => return,
        };
        if ed.read(cx).is_dirty(cx) {
            self.show_doc(i, cx);
        }
        ed.update(cx, |e, cx| e.leave(cx));
    }

    /// Takes a closed file's tab away; with none left, the view it was opened from comes back.
    pub(super) fn drop_doc(&mut self, ed: &Entity<FileEditor>, cx: &mut Context<Self>) {
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| matches!(d, Doc::Text { ed: e, .. } if e == ed))
        {
            self.drop_doc_at(i, cx);
        }
    }

    fn drop_doc_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let file = match self.docs.get(i) {
            Some(Doc::Text { ed, .. }) => ClosedFile::Text(ed.read(cx).path().to_string()),
            Some(Doc::File(e, _)) => ClosedFile::Shown {
                e: e.clone(),
                kept: true,
            },
            None => return,
        };
        self.sync_one(cx);
        self.closed_doc(file);
        if matches!(&self.docs.get(i), Some(Doc::Text { ed, .. }) if Some(ed) == self.loose.as_ref())
        {
            self.loose = None;
        }
        // A text file's subscription goes with it.
        drop(self.docs.remove(i));
        if self.doc_at > i || self.doc_at >= self.docs.len() {
            self.doc_at = self.doc_at.saturating_sub(1);
        }
        if self.docs.is_empty() && self.peek.is_some() {
            self.peek_on = true;
        }
        self.focus_next = true;
        self.leave_code(cx);
        cx.notify();
    }

    /// With no tab left, the Editor goes back to the view a file was opened from; picked itself,
    /// it stays, empty.
    fn leave_code(&mut self, cx: &mut Context<Self>) {
        // A pane of one file goes with it.
        if self.one.is_some() && self.docs.is_empty() && self.peek.is_none() {
            return cx.emit(PaneEvent::DbClosed);
        }
        if self.docs.is_empty()
            && self.peek.is_none()
            && let Some(v) = self.from_view.emptied()
        {
            self.set_view(v, cx);
        }
    }

    /// Shows the Editor for a file being opened, to go back to the view shown now when its last
    /// tab closes.
    pub(super) fn show_editor(&mut self, cx: &mut Context<Self>) {
        let now = self.view;
        if now != View::Code {
            self.set_view(View::Code, cx);
            self.from_view.opened(now);
        }
    }

    /// The file the Editor shows, if it's shown.
    #[cfg(test)]
    pub(crate) fn shown_editor(&self) -> Option<&Entity<FileEditor>> {
        self.doc().filter(|_| self.view == View::Code)
    }

    /// The computer's files in the Editor with changes not saved: their paths and text.
    pub fn unsaved_texts(&self, cx: &App) -> Vec<(String, ferry_core::find_in::Unsaved)> {
        self.docs
            .iter()
            .filter_map(|d| match d {
                Doc::Text { ed, .. } => ed.read(cx).unsaved(cx),
                _ => None,
            })
            .collect()
    }

    /// Whether `path`, a file of the computer's, is open in the Editor here.
    pub fn has_open(&self, path: &str, cx: &App) -> bool {
        self.docs.iter().any(|d| {
            matches!(d, Doc::Text { ed, .. } if ed.read(cx).on_computer() && ed.read(cx).path() == path)
        })
    }

    /// Shows the first file with changes not saved, in the Editor, or the PDF in the preview, when
    /// there is one: closing the pane or quitting was refused because of it.
    pub fn show_unsaved(&mut self, cx: &mut Context<Self>) {
        if self.preview.read(cx).unsaved_pdf(cx).is_some() {
            // The Editor has no room for the files' preview.
            if self.view == View::Code {
                self.set_view(View::List, cx);
            }
            self.preview_on = true;
            self.preview.update(cx, |p, cx| p.show_unsaved_pdf(cx));
            cx.notify();
            return;
        }
        let dirty = self
            .docs
            .iter()
            .position(|d| matches!(d, Doc::Text { ed, .. } if ed.read(cx).is_dirty(cx)));
        if let Some(i) = dirty {
            if self.view != View::Code {
                self.show_editor(cx);
            }
            self.show_doc(i, cx);
        }
        if let Some((d, _)) = &self.dbv {
            d.update(cx, |d, cx| d.show_unsaved(cx));
        }
    }

    /// ⌘W in the Editor: closes the tab shown, the preview tab included. With none, the pane's
    /// tab closes, as elsewhere.
    pub(super) fn close_shown_doc(&mut self, cx: &mut Context<Self>) {
        if self.peek_on && self.peek.is_some() {
            self.close_peek(cx);
        } else if self.doc_at < self.docs.len() {
            self.close_doc(self.doc_at, cx);
        } else {
            cx.propagate();
        }
    }

    fn closed_doc(&mut self, file: ClosedFile) {
        if self.closed_docs.len() >= CLOSED_DOCS_KEPT {
            self.closed_docs.remove(0);
        }
        self.closed_docs.push(ClosedDoc {
            src: self.src.clone(),
            file,
        });
    }

    /// ⌥⇧⌘T in the Editor: opens its last closed tab again, of those on the pane's device.
    pub(super) fn reopen_doc(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.closed_docs.iter().rposition(|c| c.src == self.src) else {
            return;
        };
        match self.closed_docs.remove(at).file {
            ClosedFile::Text(path) => self.open_editor(path, cx),
            ClosedFile::Shown { e, kept } => {
                self.peek_doc(e, cx);
                if kept && self.peek_on {
                    self.keep_peek(cx);
                }
            }
        }
    }

    /// Where quick open looks: the device, the folder shown, whether hidden files are, and the
    /// folder's name.
    pub fn quick_source(&self) -> (String, Arc<Device>, String, bool, String) {
        let name = match self.path.as_str() {
            "/" => self.label.clone(),
            p => ferry_core::inside::shown_name(basename(p)).to_string(),
        };
        (
            self.src.clone(),
            self.dev.clone(),
            self.path.clone(),
            self.hidden,
            name,
        )
    }

    /// A file picked in quick open: a text file edited in the Editor; any other shown in the
    /// Editor's preview tab when that's shown, else picked in its folder.
    pub fn open_found(&mut self, src: &str, e: Entry, cx: &mut Context<Self>) {
        if src != self.src {
            return;
        }
        self.if_text(
            e,
            |this, e, cx| this.open_editor(e.path, cx),
            |this, e, cx| {
                if this.view == View::Code {
                    this.peek_doc(e, cx);
                } else {
                    let src = this.src.clone();
                    this.show_file(&src, e.path, cx);
                }
            },
            cx,
        );
    }

    /// Opens the tree's file `e`: text in a tab that stays open, any other as Open does.
    fn open_kept(&mut self, e: Entry, cx: &mut Context<Self>) {
        self.if_text(
            e,
            |this, e, cx| this.open_editor(e.path, cx),
            Self::open_not_text,
            cx,
        );
    }

    /// The file in tab `at` (None for the preview tab).
    fn tab_file(&self, at: Option<usize>, cx: &App) -> Option<String> {
        match at {
            Some(i) => self.docs.get(i).map(|d| Self::doc_path(d, cx)),
            None => self.peek.as_ref().map(|(e, _)| e.path.clone()),
        }
    }

    /// The file shown in the Editor, if one is.
    pub(super) fn shown_file(&self, cx: &App) -> Option<String> {
        self.tab_file((!self.peek_on).then_some(self.doc_at), cx)
    }

    /// The tree's Search: the address box opened with the folder's path picked, so words
    /// typed over it search this folder (Enter, or the line offering it).
    fn search_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.type_path(&TypePath, window, cx);
    }

    /// Opens the tree's folders down to `path` and scrolls it there. A file outside the tree's
    /// folder makes its own folder the tree's.
    pub(super) fn reveal_in_tree(&mut self, path: String, cx: &mut Context<Self>) {
        let root = self.path.trim_end_matches('/').to_string();
        let inside = root.is_empty() || path.starts_with(&format!("{root}/"));
        if self.found.is_none() && !inside {
            let src = self.src.clone();
            self.go(&src, dirname(&path), cx);
        } else {
            for dir in folders_down(&self.path, &path) {
                if !self.code_open.contains_key(&dir) {
                    self.code_open.insert(dir.clone(), None);
                    self.list_code_dir(dir, false, cx);
                }
            }
            self.code_rows = None;
        }
        self.tree_reveal = Some(path);
        self.tree_folded = false;
        cx.notify();
    }

    /// Scrolls the tree to the file asked for by [`reveal_in_tree`](Self::reveal_in_tree), once
    /// it's among `rows`; dropped once every folder is read and it still isn't.
    fn follow_reveal(&mut self, rows: &[(Entry, folder::Place)]) {
        let Some(p) = &self.tree_reveal else {
            return;
        };
        let on =
            |(e, at): &(Entry, folder::Place)| e.path == *p || at.over.iter().any(|o| o.path == *p);
        if let Some(i) = rows.iter().position(on) {
            // Clear of the folders it's in, which stay at the top.
            let over = rows[i].1.depth.min(crate::sticky::MOST);
            self.tree_scroll
                .scroll_to_item_with_offset(i, gpui::ScrollStrategy::Center, over);
            self.tree_reveal = None;
        } else if !self.loading && self.code_open.values().all(Option::is_some) {
            self.tree_reveal = None;
        }
    }

    /// Closes the Editor's tabs that `close` picks, but not one with changes not saved, which
    /// stays open, said; the tab `then` (None: the preview tab) is shown after.
    fn close_docs(
        &mut self,
        close: impl Fn(Option<usize>) -> bool,
        then: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let keep = self.tab_file(then, cx);
        let mut kept = 0;
        for i in (0..self.docs.len()).rev().filter(|&i| close(Some(i))) {
            if matches!(&self.docs[i], Doc::Text { ed, .. } if ed.read(cx).is_dirty(cx)) {
                kept += 1;
            } else {
                self.drop_doc_at(i, cx);
            }
        }
        if self.peek.is_some() && close(None) {
            self.close_peek(cx);
        }
        match then {
            None => self.peek_on = self.peek.is_some(),
            Some(_) => {
                let at = self
                    .docs
                    .iter()
                    .position(|d| Some(Self::doc_path(d, cx)) == keep);
                if let Some(at) = at {
                    self.show_doc(at, cx);
                }
            }
        }
        if kept > 0 {
            let tabs = if kept == 1 { "tab" } else { "tabs" };
            self.tell(
                format!("{kept} {tabs} with changes not saved stayed open."),
                false,
                cx,
            );
        }
        cx.notify();
    }

    /// An Editor tab's menu: closing it or others, opening a closed one again, its path, and
    /// where it is in the tree.
    pub(super) fn doc_menu_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, tab) = self.doc_menu?;
        let path = self.tab_file(tab, cx)?;
        let t = theme(cx);
        let n = self.docs.len() + usize::from(self.peek.is_some());
        // The preview tab is drawn last.
        let right = match tab {
            Some(i) => i + 1 < self.docs.len() || self.peek.is_some(),
            None => false,
        };
        let reopen = self.closed_docs.iter().any(|c| c.src == self.src);
        let item = |id: &'static str,
                    ic: Icon,
                    label: &'static str,
                    keys: &'static str,
                    enabled: bool,
                    f: DocAct,
                    cx: &mut Context<Self>| {
            menu_item(
                id,
                ic,
                label,
                keys,
                enabled,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.doc_menu = None;
                    f(this, cx);
                    cx.notify();
                }),
            )
        };
        let whole = self.real_path(&path);
        let m = menu_box(t)
            .child(item(
                "dm-close",
                Icon::Close,
                "Close",
                crate::pane::keys("⌘W", "Ctrl+W"),
                true,
                Box::new(move |this, cx| match tab {
                    Some(i) => this.close_doc(i, cx),
                    None => this.close_peek(cx),
                }),
                cx,
            ))
            .child(item(
                "dm-others",
                Icon::Close,
                "Close others",
                "",
                n > 1,
                Box::new(move |this, cx| this.close_docs(|j| j != tab, tab, cx)),
                cx,
            ))
            .child(item(
                "dm-right",
                Icon::Close,
                "Close tabs to the right",
                "",
                right,
                Box::new(move |this, cx| {
                    let i = tab.unwrap_or(usize::MAX);
                    this.close_docs(|j| j.is_none_or(|j| j > i), tab, cx)
                }),
                cx,
            ))
            .child(separator(t))
            .child(item(
                "dm-reopen",
                Icon::Restore,
                "Reopen closed tab",
                crate::pane::keys("⌥⇧⌘T", "Alt+Ctrl+Shift+T"),
                reopen,
                Box::new(|this, cx| this.reopen_doc(cx)),
                cx,
            ))
            .child(separator(t))
            .child(item(
                "dm-copy",
                Icon::Copy,
                "Copy path",
                "",
                true,
                Box::new(move |_, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(whole.clone()))
                }),
                cx,
            ))
            .child(item(
                "dm-tree",
                Icon::Path,
                "Show in tree",
                "",
                true,
                Box::new(move |this, cx| this.reveal_in_tree(path.clone(), cx)),
                cx,
            ));
        Some(
            deferred(
                anchored().position(at).snap_to_window().child(
                    m.id("doc-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.doc_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }

    /// Shows `e`, a file that isn't text, in the preview tab, or its own tab when it has one.
    pub(super) fn peek_doc(&mut self, e: Entry, cx: &mut Context<Self>) {
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| matches!(d, Doc::File(f, _) if f.path == e.path))
        {
            return self.show_doc(i, cx);
        }
        let pv = match &self.peek {
            Some((_, pv)) => pv.clone(),
            None => {
                // The tree's edge is its line.
                let pv = cx.new(|cx| {
                    let mut p = Preview::new(cx);
                    p.edged = false;
                    p
                });
                // Its buttons do what the files' preview's do (`preview_event`).
                cx.subscribe(&pv, |this, pv, ev, cx| this.preview_event(&pv, ev, cx))
                    .detach();
                pv
            }
        };
        let (key, dev) = (self.cache_key(), self.dev.clone());
        pv.update(cx, |p, cx| p.show(key, dev, Some(e.clone()), cx));
        self.place_in_folder(&pv, &e, cx);
        // One file previewed at a time: the text file in the preview tab goes.
        if self.take_loose(cx).is_some() {
            self.doc_at = self.doc_at.min(self.docs.len().saturating_sub(1));
        }
        self.peek = Some((e, pv));
        self.peek_on = true;
        self.sync_one(cx);
        cx.notify();
    }

    /// The files like `e` in its folder, as the tree lists them: pictures, or (`media`) videos
    /// and sounds.
    fn file_doc_kin(&self, e: &Entry, media: bool) -> Vec<Entry> {
        let dir = dirname(&e.path);
        let listed = if dir == self.path {
            tree_order(if self.found.is_some() {
                &self.entries
            } else {
                &self.all
            })
        } else {
            match self.code_open.get(&dir) {
                Some(Some(es)) => es.clone(),
                _ => vec![],
            }
        };
        listed
            .into_iter()
            .filter(|f| super::helpers::steps_to(f, media))
            .collect()
    }

    /// Tells preview `pv`, showing `e`, where it is among its folder's like it: the way past
    /// the first or last is greyed.
    fn place_in_folder(&self, pv: &Entity<Preview>, e: &Entry, cx: &mut Context<Self>) {
        let media = crate::player::plays(&e.name);
        let kin = self.file_doc_kin(e, media);
        let place = kin
            .iter()
            .position(|f| f.path == e.path)
            .map(|i| (i + 1, kin.len()));
        pv.update(cx, |p, cx| p.set_near(vec![], place, (0, vec![]), cx));
    }

    /// ← or → in the preview tab or a file's own tab (`pv`): the picture, or video, before or
    /// after it in its folder (at the place `to` gives for the one shown), in the same tab.
    pub(super) fn step_file_doc(
        &mut self,
        pv: &Entity<Preview>,
        to: impl FnOnce(usize) -> Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let peek = self
            .peek
            .as_ref()
            .filter(|(_, p)| p == pv)
            .map(|(e, _)| e.clone());
        let kept = self
            .docs
            .iter()
            .position(|d| matches!(d, Doc::File(_, p) if p == pv));
        let Some(e) = peek.clone().or_else(|| match kept.map(|i| &self.docs[i]) {
            Some(Doc::File(e, _)) => Some(e.clone()),
            _ => None,
        }) else {
            return;
        };
        let kin = self.file_doc_kin(&e, pv.read(cx).showing_media());
        let Some(at) = kin.iter().position(|f| f.path == e.path) else {
            return;
        };
        let Some(next) = to(at).and_then(|i| kin.get(i)).cloned() else {
            return;
        };
        // Already open in a tab of its own: that tab.
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| matches!(d, Doc::File(f, _) if f.path == next.path))
        {
            return self.show_doc(i, cx);
        }
        let (key, dev) = (self.cache_key(), self.dev.clone());
        pv.update(cx, |p, cx| p.show(key, dev, Some(next.clone()), cx));
        self.place_in_folder(pv, &next, cx);
        if peek.is_some() {
            self.peek = Some((next, pv.clone()));
        } else if let Some(i) = kept {
            self.docs[i] = Doc::File(next, pv.clone());
        }
        self.sync_one(cx);
        cx.emit(PaneEvent::Moved);
        cx.notify();
    }

    /// The preview tab's file, kept open in a tab of its own.
    pub(super) fn keep_peek(&mut self, cx: &mut Context<Self>) {
        if let Some((e, pv)) = self.peek.take() {
            self.docs.push(Doc::File(e, pv));
            self.doc_at = self.docs.len() - 1;
            self.peek_on = false;
            cx.notify();
        }
    }

    fn close_peek(&mut self, cx: &mut Context<Self>) {
        if let Some((e, _)) = self.peek.take() {
            self.closed_doc(ClosedFile::Shown { e, kept: false });
        }
        self.peek_on = false;
        self.focus_next = true;
        self.leave_code(cx);
        cx.notify();
    }

    /// What a click on the tree's row of `e`, at `at`, opens or closes, and whether it's open: the
    /// folder, or once that's open, the outermost of those joined with it.
    pub(super) fn code_turns(&self, e: &Entry, at: &folder::Place) -> Option<(String, bool)> {
        let open = self.code_open.contains_key(&e.path);
        match at.over.first() {
            Some(head) if open => Some((head.path.clone(), true)),
            _ => e.dir.then(|| (e.path.clone(), open)),
        }
    }

    /// Opens or closes a folder of the tree, reading what's in it each time it's opened. One
    /// whose only item is a folder is opened down to where there's more than one.
    pub(super) fn toggle_code_dir(&mut self, path: String, cx: &mut Context<Self>) {
        self.code_rows = None;
        if self.code_open.remove(&path).is_some() {
            cx.notify();
            return;
        }
        self.code_open.insert(path.clone(), None);
        self.list_code_dir(path, true, cx);
        // It may be a repository of its own.
        self.read_git(cx);
        cx.notify();
    }

    /// Reads the tree's folders open again, after a change; they show what they had meanwhile.
    pub(super) fn relist_tree(&mut self, cx: &mut Context<Self>) {
        let open: Vec<String> = self.code_open.keys().cloned().collect();
        for p in open {
            self.list_code_dir(p, false, cx);
        }
    }

    /// Reads what's in the tree's folder `path`, when it's still open by then; with `down`, in the
    /// folders joined with it too, which open.
    fn list_code_dir(&mut self, path: String, down: bool, cx: &mut Context<Self>) {
        let (dev, hidden) = (self.dev.clone(), self.hidden);
        cx.spawn(async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_executor()
                    .spawn(async move {
                        let read = |p: &str| folder::read_with(&dev, p, hidden);
                        if down {
                            folder::read_down(&path, read)
                        } else {
                            Ok(vec![(path.clone(), read(&path)?)])
                        }
                    })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                if !this.code_open.contains_key(&path) {
                    return;
                }
                // One that can't be read shows nothing in it.
                for (p, es) in read.unwrap_or_else(|_: String| vec![(path, vec![])]) {
                    this.code_open.insert(p, Some(tree_order(&es)));
                }
                this.code_rows = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// After `old` was renamed `new`: the open files in it (or it) have their new paths, and
    /// the tree's folder stays open.
    pub fn doc_moved(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        let inside = format!("{old}/");
        let moved = |p: &str| {
            if p == old {
                Some(new.to_string())
            } else {
                p.strip_prefix(&inside).map(|rest| join(new, rest))
            }
        };
        for d in &mut self.docs {
            if let Doc::File(e, _) = d
                && let Some(p) = moved(&e.path)
            {
                e.name = basename(&p).to_string();
                e.path = p;
            }
        }
        if let Some((e, _)) = &mut self.peek
            && let Some(p) = moved(&e.path)
        {
            e.name = basename(&p).to_string();
            e.path = p;
        }
        let mut histories = vec![];
        for ed in self.editors() {
            ed.update(cx, |e, cx| {
                if let Some(p) = moved(e.path()) {
                    let from = e.history_of();
                    e.set_path(p, cx);
                    // Its local history goes with it.
                    histories.push((from, e.history_of()));
                }
            });
        }
        if !histories.is_empty() {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .spawn(async move {
                        for (from, to) in histories {
                            if let Err(e) = ferry_core::local_history::moved(&from, &to) {
                                eprintln!("Couldn't move {}'s local history: {e}", from.path);
                            }
                        }
                    })
                    .await;
                // Listed again once moved.
                let _ = this.update(cx, |this, cx| {
                    this.timeline.stale();
                    cx.notify();
                });
            })
            .detach();
        }
        self.one_moved(moved);
        self.sync_one(cx);
        self.code_rows = None;
        let was_open = self.code_open.contains_key(old);
        self.code_open
            .retain(|p, _| p != old && !p.starts_with(&inside));
        if was_open {
            self.code_open.insert(new.to_string(), None);
        }
    }

    /// `path` from the tree's top folder; one outside it whole.
    pub(super) fn relative(&self, path: &str) -> String {
        let root = self.path.trim_end_matches('/');
        path.strip_prefix(root)
            .and_then(|p| p.strip_prefix('/'))
            .unwrap_or(path)
            .to_string()
    }

    /// A line of the tree's menu, which closes it and runs `f`.
    fn tree_item(
        &self,
        id: &'static str,
        i: Icon,
        label: impl Into<SharedString>,
        enabled: bool,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        menu_item(
            id,
            i,
            label,
            "",
            enabled,
            theme(cx),
            cx.listener(move |this, _, window, cx| {
                this.tree_menu = None;
                f(this, window, cx);
                cx.notify();
            }),
        )
        .into_any_element()
    }

    /// The tree's menu: for an item, or for the tree's folder.
    pub(super) fn tree_menu_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, on) = self.tree_menu.clone()?;
        let t = theme(cx);
        let mac = self.on_disk();
        let show_in = format!("Show in {}", platform::FILE_MANAGER);
        // `None` is a line between groups.
        let mut parts: Vec<Option<gpui::AnyElement>> = Vec::new();
        match on {
            Some(e) => {
                let p = e.path.clone();
                // Not an item inside an archive opened as a folder: on disk. One in a ZIP can
                // still be changed.
                let real = !ferry_core::inside::is_inside(&p);
                let fixed = ferry_core::inside::fixed(&p).is_some();
                let mac = mac && real;
                // Its place in the tree, opening it, copying its name, changing it, the rest.
                if e.dir {
                    let rows = self.code_rows.as_deref();
                    let (turns, open) = rows
                        .and_then(|rows| rows.iter().find(|(x, _)| x.path == p))
                        .and_then(|(e, at)| self.code_turns(e, at))
                        .unwrap_or_else(|| (p.clone(), self.code_open.contains_key(&p)));
                    parts.push(Some(self.tree_item(
                        "t-toggle",
                        if open { Icon::Down } else { Icon::Right },
                        if open { "Collapse" } else { "Expand" },
                        true,
                        move |this, _, cx| this.toggle_code_dir(turns.clone(), cx),
                        cx,
                    )));
                    parts.push(Some(self.tree_item(
                        "t-root",
                        Icon::Folder,
                        "Set root here",
                        true,
                        {
                            let p = p.clone();
                            move |this, _, cx| {
                                let src = this.src.clone();
                                this.go(&src, p.clone(), cx)
                            }
                        },
                        cx,
                    )));
                    parts.push(Some(self.tree_item(
                        "t-refresh",
                        Icon::Refresh,
                        "Refresh",
                        true,
                        |this, _, cx| this.changed(cx),
                        cx,
                    )));
                    if self.src == "pc" && real {
                        let p = p.clone();
                        parts.push(Some(self.tree_item(
                            "t-find-in",
                            Icon::Search,
                            "Find in folder…",
                            true,
                            move |_, window, cx| {
                                window
                                    .dispatch_action(Box::new(crate::app::FindInDir(p.clone())), cx)
                            },
                            cx,
                        )));
                    }
                    parts.push(None);
                    parts.push(Some(self.tree_item(
                        "t-tab",
                        Icon::NewTab,
                        "Open in new tab",
                        true,
                        {
                            let p = p.clone();
                            move |_, _, cx| cx.emit(PaneEvent::OpenTab(p.clone()))
                        },
                        cx,
                    )));
                } else {
                    let text = Self::opens_as_text(&e.name);
                    if text != Some(false) {
                        parts.push(Some(self.tree_item(
                            "t-open",
                            Icon::FileText,
                            "Open",
                            true,
                            {
                                let e = e.clone();
                                move |this, _, cx| this.open_kept(e.clone(), cx)
                            },
                            cx,
                        )));
                    }
                    if text != Some(true) || mac {
                        parts.push(Some(self.tree_item(
                            "t-app",
                            Icon::OpenOut,
                            "Open in default app",
                            true,
                            {
                                let e = e.clone();
                                move |this, _, cx| {
                                    this.open_local(e.clone(), "open it", platform::open, cx)
                                }
                            },
                            cx,
                        )));
                    }
                }
                if mac {
                    parts.push(Some(self.tree_item(
                        "t-reveal",
                        Icon::OpenOut,
                        show_in,
                        true,
                        {
                            let p = p.clone();
                            move |_, _, cx| cx.reveal_path(&platform::native(&p))
                        },
                        cx,
                    )));
                }
                if e.dir && real {
                    parts.push(Some(self.tree_item(
                        "t-term",
                        Icon::Terminal,
                        "Open in terminal",
                        true,
                        {
                            let p = p.clone();
                            move |this, _, cx| {
                                cx.emit(PaneEvent::OpenTerm {
                                    src: this.src.clone(),
                                    path: p.clone(),
                                    how: OpenTerm::New,
                                })
                            }
                        },
                        cx,
                    )));
                }
                parts.push(None);
                let rel = self.relative(&p);
                parts.push(Some(self.tree_item(
                    "t-copy-name",
                    Icon::Copy,
                    "Copy name",
                    true,
                    {
                        let name = e.name.clone();
                        move |_, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(name.clone()))
                        }
                    },
                    cx,
                )));
                parts.push(Some(self.tree_item(
                    "t-copy-path",
                    Icon::Path,
                    "Copy path",
                    true,
                    {
                        let p = p.clone();
                        move |this, _, cx| this.copy_paths(std::slice::from_ref(&p), cx)
                    },
                    cx,
                )));
                parts.push(Some(self.tree_item(
                    "t-copy-rel",
                    Icon::Path,
                    "Copy relative path",
                    true,
                    move |_, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(rel.clone()))
                    },
                    cx,
                )));
                parts.push(None);
                if !fixed {
                    parts.push(Some(self.tree_item(
                        "t-rename",
                        Icon::Rename,
                        "Rename…",
                        true,
                        {
                            let e = e.clone();
                            move |this, window, cx| this.rename_entry(&e, window, cx)
                        },
                        cx,
                    )));
                }
                if !e.dir {
                    parts.push(Some(self.tree_item(
                        "t-refresh",
                        Icon::Refresh,
                        "Refresh",
                        true,
                        |this, _, cx| this.changed(cx),
                        cx,
                    )));
                }
                parts.push(None);
                if mac {
                    if e.dir {
                        parts.push(Some(self.tree_item(
                            "t-fav",
                            Icon::Star,
                            "Add to Favourites",
                            true,
                            {
                                let p = p.clone();
                                move |_, _, cx| cx.emit(PaneEvent::AddFav("pc".into(), p.clone()))
                            },
                            cx,
                        )));
                    }
                    parts.push(Some(self.tree_item(
                        "t-info",
                        Icon::Info,
                        PROPERTIES,
                        true,
                        {
                            let p = p.clone();
                            move |this, _, cx| this.show_info(p.clone(), cx)
                        },
                        cx,
                    )));
                }
            }
            None => {
                let p = self.path.clone();
                let real = !ferry_core::inside::is_inside(&p);
                parts.push(Some(self.tree_item(
                    "t-up",
                    Icon::ArrowUp,
                    "Set root to the folder above",
                    p != "/",
                    |this, _, cx| {
                        let (src, up) = (this.src.clone(), dirname(&this.path));
                        this.go(&src, up, cx)
                    },
                    cx,
                )));
                parts.push(Some(self.tree_item(
                    "t-collapse",
                    Icon::Down,
                    "Collapse all folders",
                    !self.code_open.is_empty(),
                    |this, _, _| {
                        this.code_open.clear();
                        this.code_rows = None;
                    },
                    cx,
                )));
                parts.push(Some(self.tree_item(
                    "t-refresh",
                    Icon::Refresh,
                    "Refresh",
                    true,
                    |this, _, cx| this.changed(cx),
                    cx,
                )));
                parts.push(None);
                if ferry_core::inside::fixed(&p).is_none() {
                    parts.push(Some(self.tree_item(
                        "t-new-folder",
                        Icon::FolderPlus,
                        "New folder…",
                        true,
                        |this, window, cx| this.new_folder(&NewFolder, window, cx),
                        cx,
                    )));
                    parts.push(Some(self.tree_item(
                        "t-new-file",
                        Icon::FileText,
                        "New text file…",
                        true,
                        |this, window, cx| this.new_text_file(&NewTextFile, window, cx),
                        cx,
                    )));
                }
                parts.push(None);
                if mac {
                    parts.push(Some(self.tree_item(
                        "t-reveal",
                        Icon::OpenOut,
                        show_in,
                        true,
                        {
                            let p = p.clone();
                            move |_, _, cx| cx.reveal_path(&platform::native(&p))
                        },
                        cx,
                    )));
                }
                if real {
                    parts.push(Some(self.tree_item(
                        "t-term",
                        Icon::Terminal,
                        "Open in terminal",
                        true,
                        {
                            let p = p.clone();
                            move |this, _, cx| {
                                cx.emit(PaneEvent::OpenTerm {
                                    src: this.src.clone(),
                                    path: p.clone(),
                                    how: OpenTerm::New,
                                })
                            }
                        },
                        cx,
                    )));
                }
                parts.push(None);
                parts.push(Some(self.tree_item(
                    "t-copy-path",
                    Icon::Path,
                    "Copy path",
                    true,
                    {
                        let p = p.clone();
                        move |this, _, cx| this.copy_paths(std::slice::from_ref(&p), cx)
                    },
                    cx,
                )));
                if mac {
                    parts.push(Some(self.tree_item(
                        "t-info",
                        Icon::Info,
                        PROPERTIES,
                        true,
                        move |this, _, cx| this.show_info(p.clone(), cx),
                        cx,
                    )));
                }
            }
        }
        let m = menu_box(t).children(super::menu::tidy(parts, || separator(t).into_any_element()));
        Some(
            deferred(
                anchored().position(at).snap_to_window().child(
                    m.id("tree-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.tree_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }

    /// The tree's rows, top to bottom: each item and where it is. An open folder with only a
    /// folder in it is joined with it on one row. Files git has that were deleted are among them
    /// (`tree_gone`).
    pub(super) fn code_rows(&mut self) -> Rc<Vec<(Entry, folder::Place)>> {
        if let Some(rows) = &self.code_rows {
            return rows.clone();
        }
        fn add(
            out: &mut Vec<(Entry, folder::Place)>,
            es: &[Entry],
            depth: usize,
            open: &HashMap<String, Option<Vec<Entry>>>,
        ) {
            for e in es {
                let (e, over) = folder::join_down(e, open);
                // An archive is a folder of its files here too.
                let e = &if !e.dir && ferry_core::inside::is_archive(&e.name) {
                    Entry {
                        dir: true,
                        path: ferry_core::inside::folder_of(&e.path),
                        ..e.clone()
                    }
                } else {
                    e.clone()
                };
                out.push((e.clone(), folder::Place { depth, over }));
                if let Some(Some(kids)) = open.get(&e.path).filter(|_| e.dir) {
                    add(out, kids, depth + 1, open);
                }
            }
        }
        let mut out = vec![];
        // A search's results in place of the folder's files.
        let mut top = if self.found.is_some() {
            self.entries.clone()
        } else {
            self.all.clone()
        };
        self.tree_gone.clear();
        let deleted = self.git_deleted();
        if deleted.is_empty() {
            add(&mut out, &tree_order(&top), 0, &self.code_open);
        } else {
            let (hidden, marks) = (self.hidden, &mut self.tree_gone);
            let mut fill = |dir: &str, es: &mut Vec<Entry>| {
                for (name, is_dir) in deleted.get(dir).into_iter().flatten() {
                    if (name.starts_with('.') && !hidden) || es.iter().any(|e| e.name == *name) {
                        continue;
                    }
                    let path = join(dir, name);
                    marks.insert(path.clone());
                    es.push(Entry {
                        name: name.clone(),
                        path,
                        dir: *is_dir,
                        ..Default::default()
                    });
                }
            };
            // Not known to be missing until the folder is listed.
            if self.found.is_none() && !self.loading {
                fill(&self.path, &mut top);
            }
            let mut open = self.code_open.clone();
            for (dir, es) in &mut open {
                if let Some(es) = es {
                    fill(dir, es);
                    *es = tree_order(es);
                }
            }
            add(&mut out, &tree_order(&top), 0, &open);
        }
        let out = Rc::new(out);
        self.code_rows = Some(out.clone());
        out
    }

    /// A row of the tree. Only those in view are built: with a big folder open, building them all
    /// made every scroll and hover slow.
    fn code_row(
        &self,
        i: usize,
        (e, at): (Entry, folder::Place),
        shown: Option<&str>,
        renaming: Option<&(String, Entity<crate::text_field::TextField>)>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        // At the row's end: a file's letter, and a dot on a folder git has with changes in it.
        let mark = |s: State, folder: bool| {
            let c = super::git::colour(s, t);
            s.letter().map(|l| {
                div()
                    .flex_none()
                    .w(px(14.))
                    .flex()
                    .justify_center()
                    .text_xs()
                    .text_color(c)
                    .child(if folder { "•" } else { l })
            })
        };
        if self.tree_gone.contains(&e.path) {
            // Nothing on the disk to open, drag or change.
            let tip: SharedString =
                format!("{} · {}", self.relative(&e.path), State::Deleted.label()).into();
            return div()
                .w_full()
                .id(("code-row", i))
                .named(gpui::Role::TreeItem, format!("{}, deleted", e.name))
                .aria_level(at.depth + 1)
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .h(px(24.))
                .pl(px(6. + 14. * at.depth as f32))
                .pr_2()
                .text_sm()
                .text_color(super::git::colour(State::Deleted, t))
                .child(div().size(px(16.)).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .line_through()
                        .child(e.name.clone()),
                )
                .children(mark(State::Deleted, false))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                // The menu under it is the tree's folder's.
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .into_any_element();
        }
        // One only its content tells isn't said to be anything else.
        let text = e.dir || Self::opens_as_text(&e.name) != Some(false);
        let turns = self.code_turns(&e, &at);
        let active = shown == Some(e.path.as_str());
        let dragged = Dragged {
            src: self.src.clone(),
            paths: vec![archive_file(&e).path],
            folders: e.dir,
        };
        let file = archive_file(&e);
        let git = self.git_state(&file.path);
        let rel = self.relative(&file.path);
        let said = match git {
            Some(State::Deleted) if !file.dir => " · Removed from git, still on disk".into(),
            // A folder git has isn't untracked for a new file in it.
            Some(s) if self.git_within(&file.path) => format!(" · {}", s.within()),
            Some(s) => format!(" · {}", s.label()),
            None => String::new(),
        };
        let tip: SharedString = if text {
            (rel + &said).into()
        } else {
            format!(
                "{rel}{said}\nNot a text file: shown in the preview tab; double-click to open it"
            )
            .into()
        };
        div()
            .w_full()
            .id(("code-row", i))
            .named(gpui::Role::TreeItem, e.name.clone())
            .aria_selected(active)
            .aria_level(at.depth + 1)
            .when_some(turns.as_ref(), |d, (_, open)| d.aria_expanded(*open))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(24.))
            .pl(px(6. + 14. * at.depth as f32))
            .pr_2()
            .rounded(crate::theme::size::r6())
            .text_sm()
            .when(active, |d| d.bg(t.selected))
            .when(!text, |d| d.text_color(t.muted))
            .when_some(git, |d, s| d.text_color(super::git::colour(s, t)))
            .hover(|s| s.bg(t.hover))
            .child(
                div()
                    .id(("code-twisty", i))
                    .size(px(16.))
                    .flex_none()
                    .when_some(turns.as_ref(), |d, (_, open)| {
                        d.child(icon(if *open { Icon::Down } else { Icon::Right }, t.muted))
                    }),
            )
            .map(|d| {
                let field = renaming.and_then(|(p, f)| {
                    folder::around(&at.over, &e, p).map(|around| (around, f.clone()))
                });
                if let Some((around, f)) = field {
                    return d.child(crate::text_field::in_row_between(around, f));
                }
                let whole = folder::over_names(&at.over) + &e.name;
                let name = div().flex_1().min_w_0().truncate().child(whole);
                if at.over.is_empty() {
                    return d.child(name);
                }
                let me = cx.entity().downgrade();
                let names = at.over.iter().map(|o| o.name.clone()).collect();
                let over = at.over.clone();
                let menu =
                    move |k: usize, ev: &MouseDownEvent, _: &mut Window, cx: &mut gpui::App| {
                        let _ = me.update(cx, |this, cx| {
                            this.tree_menu = Some((ev.position, over.get(k).cloned()));
                            cx.notify();
                        });
                    };
                d.child(crate::widgets::joined_name(name, names, None, t, menu).flex_1())
            })
            .children(git.and_then(|s| mark(s, self.git_within(&file.path))))
            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
            // Dragged as a pane's items are, and a folder takes what's dropped on it.
            .on_drag(dragged, |d: &Dragged, at, _, cx| {
                super::drag::start_drag(d, at, cx)
            })
            .drags_out()
            .when(e.dir, |d| {
                let target = e.path.clone();
                d.drag_over::<Dragged>(|s, _, _, cx| s.bg(theme(cx).selected))
                    .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
                        cx.stop_propagation();
                        this.dropped(d, target.clone(), window, cx)
                    }))
            })
            .on_mouse_down(MouseButton::Right, {
                // An archive's menu is the archive file's, not its folder's.
                let e = archive_file(&e);
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.tree_menu = Some((ev.position, Some(e.clone())));
                    cx.notify();
                })
            })
            .on_click({
                let e = e.clone();
                cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    if e.dir {
                        if let Some((dir, _)) = &turns
                            && ev.click_count() < 2
                        {
                            this.toggle_code_dir(dir.clone(), cx);
                        }
                    } else if ev.click_count() >= 2 {
                        this.open_kept(e.clone(), cx);
                    } else {
                        this.if_text(
                            e.clone(),
                            |this, e, cx| this.preview_text(e.path, cx),
                            Self::peek_doc,
                            cx,
                        );
                    }
                })
            })
            .into_any_element()
    }

    pub(super) fn code_view(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        self.follow_timeline(cx);
        self.owed_git(cx);
        // The preview tab's file, once changed, is kept: saved, it isn't replaced either.
        if self.loose.as_ref().is_some_and(|e| e.read(cx).is_dirty(cx)) {
            self.loose = None;
        }
        let shown = match &self.peek {
            Some((e, _)) if self.peek_on => Some(e.path.clone()),
            _ => self.docs.get(self.doc_at).map(|d| Self::doc_path(d, cx)),
        };
        let root = match (&self.found, self.path.as_str()) {
            (Some((q, _)), _) => format!("Found for {q}"),
            (None, "/") => self.label.clone(),
            (None, p) => basename(p).to_string(),
        };
        let renaming = match &self.edit {
            Some((Edit::Rename(p, f), _)) => Some((p.clone(), f.clone())),
            _ => None,
        };
        let adding = match &self.edit {
            Some((Edit::NewFile(f) | Edit::NewFolder(f), _)) => Some(f.clone()),
            _ => None,
        };
        let rows = self.code_rows();
        self.follow_reveal(&rows);
        let has_shown = shown.is_some();
        let tree_w = crate::settings::prefs(cx).tree_w;
        let tree = div()
            .relative()
            .w(px(tree_w))
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(t.line)
            .bg(t.side)
            .child(
                // A section headed by the folder, folded as the Timeline is; its buttons show
                // while the pointer is on it.
                div()
                    .id("tree-head")
                    .fold_named(root.clone(), !self.tree_folded)
                    .group("tree-head")
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(28.))
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.muted)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover))
                    .child(icon(
                        if self.tree_folded {
                            Icon::Right
                        } else {
                            Icon::Down
                        },
                        t.muted,
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(root))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tree_folded = !this.tree_folded;
                        cx.notify();
                    }))
                    .child(crate::widgets::hover_over(
                        "tree-head",
                        t.side,
                        Some(t.hover),
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(icon_button(
                                "tree-search",
                                Icon::Search,
                                "Search in this folder",
                                true,
                                t,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.search_here(window, cx)
                                }),
                            ))
                            .child(icon_button(
                                "tree-reveal",
                                Icon::Path,
                                "Show the open file in the tree",
                                has_shown,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(p) = this.shown_file(cx) {
                                        this.reveal_in_tree(p, cx)
                                    }
                                }),
                            )),
                    )),
            )
            .when(self.tree_folded, |d| d.child(div().flex_1()))
            .when(!self.tree_folded, |d| {
                d.child(
                    div()
                        .id("code-tree")
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        // A new file's or folder's name, typed in the top folder.
                        .children(adding.map(|f| {
                            div()
                                .flex_none()
                                .h(px(24.))
                                .flex()
                                .pl(px(26.))
                                .pr_3()
                                .child(crate::text_field::in_row(f))
                        }))
                        // Its bar keeps the position in `tree_scroll`, which Show in tree scrolls.
                        .child(crate::scrollbar::uniform(
                            crate::sticky::tree(
                                "code-rows",
                                rows.len(),
                                &self.tree_scroll,
                                t.side,
                                {
                                    let rows = rows.clone();
                                    move |top, most, _| {
                                        crate::sticky::stuck(top, most, rows.len(), |i| {
                                            rows[i].1.depth
                                        })
                                    }
                                },
                                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                    range
                                        .filter_map(|i| {
                                            let row = rows.get(i)?.clone();
                                            let named = renaming.as_ref();
                                            Some(this.code_row(i, row, shown.as_deref(), named, cx))
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .flex_1()
                            .min_h_0()
                            .px_1()
                            .pb_2(),
                            Some(&self.tree_scroll),
                        ))
                        // Dropped elsewhere in the tree: into its top folder.
                        .drag_over::<Dragged>(|s, _, _, cx| s.bg(theme(cx).hover))
                        .on_drop(cx.listener(|this, d: &Dragged, window, cx| {
                            let here = this.path.clone();
                            this.dropped(d, here, window, cx)
                        }))
                        .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                            this.dropped_outside(paths, cx)
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                this.tree_menu = Some((ev.position, None));
                                cx.notify();
                            }),
                        ),
                )
            })
            .children(self.timeline_view(cx))
            .child(
                crate::split::with_tip(div().id("tree-edge"))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(6.))
                    .cursor_col_resize()
                    .on_drag(TreeEdge, |_, _, _, cx| cx.new(|_| gpui::Empty))
                    .on_click(cx.listener(|_, ev: &gpui::ClickEvent, _, cx| {
                        if ev.click_count() >= 2 {
                            let mut p = crate::settings::prefs(cx);
                            p.tree_w = crate::settings::Prefs::default().tree_w;
                            cx.set_global(p);
                            cx.emit(PaneEvent::Moved);
                            cx.notify();
                        }
                    })),
            );
        let names: Vec<String> = self.docs.iter().map(|d| Self::doc_path(d, cx)).collect();
        let tabs = div()
            .id("code-tabs")
            .flex_none()
            .flex()
            .flex_row()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(t.line)
            .bg(t.side)
            .children(self.docs.iter().enumerate().map(|(i, d)| {
                let path = &names[i];
                let name = basename(path).to_string();
                // Its folder's name, when another tab's file has the same name.
                let clash = names.iter().filter(|p| basename(p) == name).count() > 1;
                let where_ = clash.then(|| basename(&dirname(path)).to_string());
                let dirty = matches!(d, Doc::Text { ed, .. } if ed.read(cx).is_dirty(cx));
                let on = i == self.doc_at && !self.peek_on;
                let loose = matches!(d, Doc::Text { ed, .. } if Some(ed) == self.loose.as_ref());
                let tip: SharedString = if loose {
                    format!("{}\nDouble-click to keep it open", self.shown_path(path)).into()
                } else {
                    self.shown_path(path).into()
                };
                let group: SharedString = format!("code-tab-{i}").into();
                doc_tab(
                    ("code-tab", i).into(),
                    group.clone(),
                    name.clone(),
                    on,
                    loose,
                    t,
                )
                .children(where_.map(|w| div().text_xs().text_color(t.subtle).child(w)))
                .children(tab_close(
                    group,
                    ("code-tab-close", i).into(),
                    if dirty {
                        "Unsaved changes. Close…".to_string()
                    } else {
                        format!("Close {name}")
                    },
                    dirty,
                    on,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_doc(i, cx)
                    }),
                ))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    if ev.click_count() >= 2 {
                        this.keep_doc(i, cx);
                    }
                    this.show_doc(i, cx)
                }))
                // A middle click closes it.
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, _, cx| this.close_doc(i, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.doc_menu = Some((ev.position, Some(i)));
                        cx.notify();
                    }),
                )
            }))
            // The preview tab, for a file that isn't text: its name in italics. Double-clicked,
            // it's kept open in a tab of its own.
            .children(self.peek.as_ref().map(|(e, _)| {
                let on = self.peek_on;
                let tip: SharedString =
                    format!("{}\nDouble-click to keep it open", self.shown_path(&e.path)).into();
                doc_tab(
                    "code-peek".into(),
                    "code-peek".into(),
                    e.name.clone(),
                    on,
                    true,
                    t,
                )
                .children(tab_close(
                    "code-peek".into(),
                    "code-peek-close".into(),
                    format!("Close {}", e.name),
                    false,
                    on,
                    t,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_peek(cx)
                    }),
                ))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                    if ev.click_count() >= 2 {
                        this.keep_peek(cx);
                    } else {
                        this.peek_on = true;
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(|this, _, _, cx| this.close_peek(cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        this.doc_menu = Some((ev.position, None));
                        cx.notify();
                    }),
                )
            }))
            .scrollbars();
        let has_tabs = !self.docs.is_empty() || self.peek.is_some();
        let main: Option<gpui::AnyView> = match &self.peek {
            Some((_, pv)) if self.peek_on => Some(pv.clone().into()),
            _ => self.docs.get(self.doc_at).map(|d| match d {
                Doc::Text { ed, .. } => ed.clone().into(),
                Doc::File(_, pv) => pv.clone().into(),
            }),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .on_drag_move(cx.listener(|_, e: &gpui::DragMoveEvent<TreeEdge>, _, cx| {
                let room = f32::from(e.bounds.size.width);
                let w = f32::from(e.event.position.x - e.bounds.left());
                let mut p = crate::settings::prefs(cx);
                p.tree_w = crate::settings::tree_width(w, room);
                cx.set_global(p);
                cx.notify();
            }))
            // Kept with the other settings.
            .on_drop(cx.listener(|_, _: &TreeEdge, _, cx| cx.emit(PaneEvent::Moved)))
            .child(tree)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    // No tabs, no strip: its edge would be a line over the empty view.
                    .when(has_tabs, |d| d.child(tabs))
                    .child(match self.compare_view(cx).map(Ok).unwrap_or(Err(main)) {
                        Ok(compare) => compare,
                        Err(main) => match main {
                            Some(v) => div()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .child(v)
                                .into_any_element(),
                            None => div()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .text_color(t.subtle)
                                .child("Open a text file from the tree.")
                                .into_any_element(),
                        },
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn showing_a_file_opens_each_folder_down_to_it() {
        use super::folders_down;
        assert_eq!(
            folders_down("/p", "/p/src/pane/code.rs"),
            ["/p/src/pane", "/p/src"]
        );
        assert_eq!(folders_down("/p/", "/p/src/a.rs"), ["/p/src"]);
        assert!(folders_down("/p", "/p/a.rs").is_empty());
        // The tree at the top of the disk: "/" itself isn't one of its folders.
        assert_eq!(folders_down("/", "/a/b.rs"), ["/a"]);
        // In an archive shown as a folder.
        assert_eq!(
            folders_down("/p", "/p/b.zip!/docs/c.txt"),
            ["/p/b.zip!/docs", "/p/b.zip!"]
        );
    }

    use super::*;

    #[test]
    fn a_file_opened_from_another_view_goes_back_to_it() {
        let mut r = Return::default();
        r.opened(View::Thumbs);
        // Another file opened from the tree meanwhile doesn't change where it goes back to.
        r.opened(View::Code);
        assert_eq!(r.emptied(), Some(View::Thumbs));
        assert_eq!(r.emptied(), None);
    }

    #[test]
    fn the_editor_picked_stays() {
        let mut r = Return::default();
        r.opened(View::Code);
        assert_eq!(r.emptied(), None);
    }

    #[test]
    fn a_view_picked_stays() {
        let mut r = Return::default();
        r.opened(View::List);
        r.picked();
        assert_eq!(r.emptied(), None);
    }
}
