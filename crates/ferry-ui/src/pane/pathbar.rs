//! The path bar: the folder's path as buttons, or typed (⌘L) with `~` expanded and the
//! subfolders of the typed folder listed to choose from.

use super::*;
use crate::scrollbar::{Scrollbars, WheelOnAxis};
use crate::widgets::Named as _;
use gpui::{ElementId, Rgba};

/// How many matching folders the list under the field shows.
const MAX_SHOWN: usize = 12;

/// What the path field has beyond the text: the folders listed under it and the one picked.
#[derive(Default)]
pub(super) struct PathUi {
    /// The folder whose subfolders are in `names`, and their names (none while being read).
    parent: String,
    names: Option<Vec<String>>,
    /// The names matching what's typed after the last `/`, and the one picked (↑ ↓).
    shown: Vec<String>,
    picked: Option<usize>,
    /// Bumped by each listing or check, so an answer that comes late is dropped.
    lookup_gen: u64,
}

/// Whether what's typed in the address box, when it isn't a folder or file there, is words to
/// search for rather than a path mistyped: no separator in it, and not `~`, a variable, `.` or
/// `..`, which name places.
pub(super) fn searchable(text: &str, pc: bool) -> bool {
    let t = text.trim();
    !t.is_empty()
        && !t.contains('/')
        && !(pc && t.contains('\\'))
        && !t.starts_with('~')
        && !t.starts_with('$')
        && !t.starts_with('%')
        && t != "."
        && t != ".."
        && !t.starts_with('>')
}

/// The command typed after a `>`, to run in the folder shown ("" when there's none yet). Words
/// alone are searched for, so a command needs the mark.
pub(super) fn command(text: &str) -> Option<&str> {
    text.trim().strip_prefix('>').map(str::trim)
}

/// What the list under the field offers when it has no folders: its one line.
#[derive(Clone)]
enum Offer {
    /// Search for these words.
    Search(String),
    /// Run this command.
    Run(String),
}

impl Offer {
    fn words(&self) -> String {
        match self {
            Offer::Search(q) => format!("Search for “{q}” here and in the subfolders"),
            Offer::Run(c) if c.is_empty() => "Type a command to run in this folder".into(),
            Offer::Run(c) => format!("Run “{c}” in this folder"),
        }
    }
}

/// The subfolders of a folder in the path, listed from the arrow after it to go to one.
pub(in crate::pane) struct SubList {
    /// The folder, and its subfolders' names in name order (none while being read).
    pub(in crate::pane) dir: String,
    pub(in crate::pane) names: Option<Vec<String>>,
}

/// The widest a subfolder's name is in the list from a path bar arrow; longer ones end in "…".
const SUB_LIST_WIDTH: f32 = 200.;

/// What a typed path turned out to be.
enum Typed {
    Folder,
    File,
    Nothing,
}

/// Cleans a path: no `.` or empty parts, `..` goes up, no `/` at the end (but the root stays).
pub(super) fn clean(path: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

/// A typed path as a whole one: as it is when it starts with `/`, else under `base`.
pub(super) fn resolve(base: &str, typed: &str) -> String {
    if typed.starts_with('/') {
        clean(typed)
    } else {
        clean(&format!("{base}/{typed}"))
    }
}

/// What's typed split at its last `/`: the folder part (up to and with the `/`, none when
/// there is no `/`) and what's typed after it.
pub(super) fn split_typed(text: &str) -> (Option<&str>, &str) {
    match text.rfind('/') {
        Some(i) => (Some(&text[..=i]), &text[i + 1..]),
        None => (None, text),
    }
}

/// The names starting with `prefix`, ignoring case, in name order (numbers by value), at most `max`. A
/// name with a leading dot is only listed when `prefix` starts with one.
pub(super) fn matching(names: &[String], prefix: &str, max: usize) -> Vec<String> {
    let want = prefix.to_lowercase();
    let dots = prefix.starts_with('.');
    let mut out: Vec<String> = names
        .iter()
        .filter(|n| (dots || !n.starts_with('.')) && n.to_lowercase().starts_with(&want))
        .cloned()
        .collect();
    out.sort_by(|a, b| ferry_core::device::name_order(a, b));
    out.truncate(max);
    out
}

/// The most the names all start with, ignoring case, as the first one spells it.
pub(super) fn common_prefix(names: &[String]) -> String {
    let Some(first) = names.first() else {
        return String::new();
    };
    let mut len = first.len();
    for n in &names[1..] {
        let same: usize = first
            .chars()
            .zip(n.chars())
            .take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
            .map(|(a, _)| a.len_utf8())
            .sum();
        len = len.min(same);
    }
    first[..len].to_string()
}

/// Which of a path's folders show, with `budget` characters to spare: the top, then `None`
/// ("…") when some in the middle are left out, then as many of the last ones as fit. The
/// folder itself is always there, and a single folder left out shows rather than "…".
#[cfg(test)]
pub(super) fn collapse(names: &[String], budget: usize) -> Vec<Option<usize>> {
    let costs: Vec<usize> = names.iter().map(|n| n.chars().count() + 3).collect();
    collapse_costs(&costs, budget)
}

/// `collapse`, with what each folder takes up (its button) given in `costs`.
pub(super) fn collapse_costs(costs: &[usize], budget: usize) -> Vec<Option<usize>> {
    let n = costs.len();
    if n == 0 {
        return vec![];
    }
    let cost = |i: usize| costs[i];
    let mut left = budget.saturating_sub(cost(0));
    let mut from = n;
    while from > 1 {
        let c = cost(from - 1);
        if c > left && from < n {
            break;
        }
        left = left.saturating_sub(c);
        from -= 1;
    }
    if from == 2 {
        from = 1;
    }
    let mut out = vec![Some(0)];
    if from > 1 {
        out.push(None);
    }
    out.extend((from.max(1)..n).map(Some));
    out
}

/// A path button's padding and the arrow before it, besides its name.
const CRUMB_EXTRA: f32 = 12. + 16. + 2.;

impl Pane {
    /// A folder of the pane as the field shows it: as the computer writes it, `~` for home.
    /// For showing: `real_path` is what's copied.
    pub(in crate::pane) fn shown_path(&self, app: &str) -> String {
        platform::shown_on(&self.src, app)
    }

    /// A path of the pane whole, for other programs: native on the computer.
    pub(in crate::pane) fn real_path(&self, app: &str) -> String {
        if self.src == "pc" {
            platform::native(app).display().to_string()
        } else {
            app.to_string()
        }
    }

    /// What's typed with `~` and variables filled in on the computer.
    fn expanded(&self, text: &str) -> String {
        let text = text.trim_start();
        if self.src == "pc" {
            platform::expand(text)
        } else {
            text.to_string()
        }
    }

    /// What's typed as a path of the pane's device, under the folder shown when it isn't a
    /// whole one.
    fn typed_path(&self, text: &str) -> String {
        resolve(&self.path, self.expanded(text).trim())
    }

    /// A box in place of the folder's buttons, to type a path to go to (⌘L).
    pub(super) fn type_path(&mut self, _: &TypePath, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.shown_path(&self.bar_path());
        let field = cx.new(|cx| TextField::new(&now, 0..now.len(), cx));
        let events = cx.subscribe_in(&field, window, |this, _, ev: &FieldEvent, window, cx| {
            match ev {
                FieldEvent::Changed(text) => this.path_changed(text, cx),
                FieldEvent::Submit(text) => this.path_submit(text, window, cx),
                FieldEvent::Cancel => {
                    this.path_close();
                    this.focus(window, cx);
                }
            }
            cx.notify();
        });
        // Clicking elsewhere cancels, and leaves the focus where it was clicked.
        let away = cx.on_focus_out(&field.focus_handle(cx), window, |this, _, _, cx| {
            this.path_close();
            cx.notify();
        });
        window.focus(&field.focus_handle(cx), cx);
        self.path_ui = PathUi::default();
        self.typing = Some((field, vec![events, away]));
        self.path_changed(&now, cx);
        cx.notify();
    }

    fn path_close(&mut self) {
        self.typing = None;
        self.path_ui = PathUi::default();
    }

    /// The text changed: lists the folders it could go on to. The folder they're in is read
    /// once, while what's typed before the last `/` stays the same.
    fn path_changed(&mut self, text: &str, cx: &mut Context<Self>) {
        if command(text).is_some() {
            // No folder to go on to; one being read is dropped, and read again for a path.
            self.path_ui = PathUi {
                lookup_gen: self.path_ui.lookup_gen + 1,
                ..PathUi::default()
            };
            return;
        }
        let expanded = self.expanded(text);
        let parent = match split_typed(&expanded).0 {
            Some(f) => resolve(&self.path, f),
            None => self.path.clone(),
        };
        if self.path_ui.names.is_some() && self.path_ui.parent == parent {
            self.path_match(text);
            return;
        }
        self.path_ui.parent = parent.clone();
        self.path_ui.names = None;
        self.path_ui.shown.clear();
        self.path_ui.picked = None;
        self.path_ui.lookup_gen += 1;
        let lookup_gen = self.path_ui.lookup_gen;
        let dev = self.dev.clone();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { folder::read_with(&dev, &parent, true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.path_ui.lookup_gen != lookup_gen {
                    return;
                }
                // A folder that can't be read has none to offer.
                let names = read
                    .map(|es| es.into_iter().filter(|e| e.dir).map(|e| e.name).collect())
                    .unwrap_or_default();
                this.path_ui.names = Some(names);
                if let Some((f, _)) = &this.typing {
                    let text = f.read(cx).text().to_string();
                    this.path_match(&text);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Picks from the folder's names those starting with what's typed after the last `/`.
    fn path_match(&mut self, text: &str) {
        let expanded = self.expanded(text);
        let prefix = split_typed(&expanded).1;
        let names = self.path_ui.names.as_deref().unwrap_or_default();
        self.path_ui.shown = matching(names, prefix, MAX_SHOWN);
        self.path_ui.picked = None;
    }

    /// What the list offers instead of folders: to run the command typed, or to search for what's
    /// typed when no folder starts with it. Picked as a folder's line would be.
    fn offer(&self, cx: &App) -> Option<Offer> {
        let (field, _) = self.typing.as_ref()?;
        let text = field.read(cx).text().to_string();
        if let Some(c) = command(&text) {
            return Some(Offer::Run(c.to_string()));
        }
        (self.path_ui.shown.is_empty()
            && self.path_ui.names.is_some()
            && searchable(&text, self.src == "pc"))
        .then(|| Offer::Search(text.trim().to_string()))
    }

    /// Does what the list offered.
    fn take_offer(&mut self, offer: Offer, window: &mut Window, cx: &mut Context<Self>) {
        match offer {
            Offer::Search(q) => {
                self.path_close();
                self.search_typed(q, cx);
            }
            // Nothing typed after the `>` yet.
            Offer::Run(c) if c.is_empty() => {}
            Offer::Run(c) => {
                self.path_close();
                self.run_command(&c, window, cx);
            }
        }
        cx.notify();
    }

    /// ↑ ↓ through the list: its folders, or the line it offers.
    pub(super) fn path_step(&mut self, down: bool, cx: &mut Context<Self>) {
        let n = match self.offer(cx) {
            Some(_) => 1,
            None => self.path_ui.shown.len(),
        };
        if n == 0 {
            return;
        }
        self.path_ui.picked = Some(match (self.path_ui.picked, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        });
        cx.notify();
    }

    /// Tab: the picked folder, else the only one, else what they all start with, in the field
    /// (with a `/` after a whole name, so the next level is listed).
    pub(super) fn path_complete(&mut self, cx: &mut Context<Self>) {
        let Some((field, _)) = &self.typing else {
            return;
        };
        let field = field.clone();
        let text = field.read(cx).text().to_string();
        let expanded = self.expanded(&text);
        let (folder, prefix) = split_typed(&expanded);
        let shown = &self.path_ui.shown;
        let (word, whole_name) = match self.path_ui.picked.filter(|&i| i < shown.len()) {
            Some(i) => (shown[i].clone(), true),
            None if shown.len() == 1 => (shown[0].clone(), true),
            None => {
                let common = common_prefix(shown);
                if common.chars().count() <= prefix.chars().count() {
                    return;
                }
                (common, false)
            }
        };
        let parent = match folder {
            Some(f) => resolve(&self.path, f),
            None => self.path.clone(),
        };
        let mut done = self.shown_path(&join(&parent, &word));
        if whole_name {
            done.push(if self.src == "pc" {
                std::path::MAIN_SEPARATOR
            } else {
                '/'
            });
        }
        field.update(cx, |f, cx| f.set_text(&done, cx));
        self.path_changed(&done, cx);
        cx.notify();
    }

    /// Enter: opens the picked folder, else what's typed when it's a folder, as a place: the
    /// column view then starts there. A file's path shows it picked in its folder, and words
    /// that are neither search the folder shown and its subfolders, as the filter box does. After
    /// a `>`, a command runs in the terminal.
    fn path_submit(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = command(text) {
            self.take_offer(Offer::Run(c.to_string()), window, cx);
            return;
        }
        if let Some(i) = self.path_ui.picked {
            self.path_pick(i, window, cx);
            return;
        }
        if text.trim().is_empty() {
            self.notice = Some(Notice::Error("Type the path of a folder.".into()));
            return;
        }
        let to = self.typed_path(text);
        let words = searchable(text, self.src == "pc").then(|| text.trim().to_string());
        self.path_ui.lookup_gen += 1;
        let lookup_gen = self.path_ui.lookup_gen;
        let dev = self.dev.clone();
        cx.spawn(async move |this, cx| {
            let what = {
                let to = to.clone();
                cx.background_executor()
                    .spawn(async move {
                        if folder::read_with(&dev, &to, true).is_ok() {
                            return Typed::Folder;
                        }
                        let name = to.rsplit('/').next().unwrap_or_default();
                        match folder::read_with(&dev, &dirname(&to), true) {
                            Ok(es) if es.iter().any(|e| !e.dir && e.name == name) => Typed::File,
                            _ => Typed::Nothing,
                        }
                    })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                if this.path_ui.lookup_gen != lookup_gen || this.typing.is_none() {
                    return;
                }
                let src = this.src.clone();
                match (what, words) {
                    (Typed::Folder, _) => {
                        this.path_close();
                        this.open_place(&src, to, cx);
                    }
                    (Typed::File, _) => {
                        this.path_close();
                        this.show_file(&src, to, cx);
                    }
                    (Typed::Nothing, Some(q)) => {
                        this.path_close();
                        this.search_typed(q, cx);
                    }
                    (Typed::Nothing, None) => {
                        this.notice = Some(Notice::Error(
                            "There's nothing at that path. Check it, or pick a folder from the \
                             list."
                                .into(),
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the folder `i` in the list as a place, as Enter does.
    fn path_pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        // The line offered, picked.
        if let Some(offer) = self.offer(cx) {
            self.take_offer(offer, window, cx);
            return;
        }
        let Some(name) = self.path_ui.shown.get(i) else {
            return;
        };
        let to = join(&self.path_ui.parent, name);
        self.path_close();
        let src = self.src.clone();
        self.open_place(&src, to, cx);
        cx.notify();
    }

    /// The folder the path bar names: the last column's in the column view (the folder picked,
    /// when it has one), else the one shown.
    pub(in crate::pane) fn bar_path(&self) -> String {
        match &self.next_col {
            Some((dir, _)) if self.view == View::Columns => dir.clone(),
            _ => self.path.clone(),
        }
    }

    /// The folder's path, a button per folder in it, from the left; a press on the space after
    /// them types a path. When they don't all fit in the room they had when last drawn, the ones
    /// in the middle are left out.
    pub(in crate::pane) fn crumbs(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let top = if self.src == "pc" {
            platform::COMPUTER.to_string()
        } else {
            self.label.clone()
        };
        // Each folder's name and its path, the top first.
        let mut folders = vec![(top, "/".to_string())];
        let mut at = String::new();
        for name in self.bar_path().split('/').filter(|s| !s.is_empty()) {
            at = format!("{at}/{name}");
            folders.push((ferry_core::inside::shown_name(name).to_string(), at.clone()));
        }
        // Each button takes its name's width as drawn (text_sm), its padding and the arrow before
        // it, and room is kept for a "…".
        let size = window.rem_size() * 0.875;
        let font = window.text_style().font();
        let costs: Vec<usize> = folders
            .iter()
            .map(|(name, _)| {
                let run = gpui::TextRun {
                    len: name.len(),
                    font: font.clone(),
                    color: t.text.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let w = f32::from(
                    window
                        .text_system()
                        .shape_line(name.clone().into(), size, &[run], None)
                        .width,
                );
                (w + CRUMB_EXTRA).ceil() as usize
            })
            .collect();
        let room = match self.crumb_room.get() {
            r if r > 0. => r,
            _ => self.bar_room,
        };
        let shown = collapse_costs(&costs, (room - CRUMB_EXTRA - 12.).max(0.) as usize);
        let measured = self.crumb_room.clone();
        let me = cx.entity().downgrade();
        let all: Vec<(String, String)> = shown
            .iter()
            .enumerate()
            .map(|(k, s)| match s {
                Some(i) => folders[*i].clone(),
                // "…" goes to the folder just above the one after it.
                None => {
                    let next = shown[k + 1].map_or("/", |i| folders[i].1.as_str());
                    ("…".to_string(), dirname(next))
                }
            })
            .collect();
        let n = all.len();
        // The folder each arrow lists the subfolders of (the one before it), and the name of
        // the one after it, ticked in the list.
        let before: Vec<String> = all.iter().map(|(_, p)| p.clone()).collect();
        let after: Vec<Option<String>> = all
            .iter()
            .map(|(name, p)| (name != "…").then(|| p.rsplit('/').next().unwrap_or("").to_string()))
            .collect();
        div()
            .id("crumbs")
            .role(gpui::Role::Group)
            .aria_label("Path")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_start()
            .overflow_hidden()
            .text_sm()
            // The room the buttons have: drawn again when it changes, with as many as now fit.
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let w = f32::from(bounds.size.width);
                        if (w - measured.get()).abs() > 1. {
                            measured.set(w);
                            let me = me.clone();
                            cx.defer(move |cx| {
                                let _ = me.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .cursor(gpui::CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    // The pane under it takes the focus on a click unless told not to, which
                    // would take it straight from the box opened here.
                    window.prevent_default();
                    this.type_path(&TypePath, window, cx)
                }),
            )
            .children(all.into_iter().enumerate().map(|(i, (name, path))| {
                let last = i + 1 == n;
                // The archive and the folders in it, in the accent.
                let archived = name != "…" && ferry_core::inside::is_inside(&path);
                // An archive that's only read takes nothing.
                let drops = name != "…" && ferry_core::inside::fixed(&path).is_none();
                let src = self.src.clone();
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .when(i > 0, |d| {
                        d.child(self.crumb_arrow(i, &before[i - 1], after[i].clone(), cx))
                    })
                    .child(
                        div()
                            .id(("crumb", i))
                            .button_named(name.clone())
                            .debug_selector({
                                let name = name.clone();
                                move || format!("crumb-{name}")
                            })
                            .px_1p5()
                            .h(px(crate::theme::size::CTL_XS))
                            .flex()
                            .items_center()
                            .rounded(crate::theme::size::r4())
                            .cursor(gpui::CursorStyle::PointingHand)
                            .when(last, |d| d.font_weight(gpui::FontWeight::MEDIUM))
                            .text_color(match (archived, last) {
                                (true, _) => t.accent,
                                (false, true) => t.text,
                                (false, false) => t.muted,
                            })
                            .hover(move |s| {
                                s.bg(t.hover_strong).text_color(if archived {
                                    t.accent
                                } else {
                                    t.text
                                })
                            })
                            .child(name.clone())
                            // A press here is a click on the folder, not on the bar.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            // A folder in the path is dragged as one in a list is (to move or
                            // copy it), and what's dropped on it goes into it. Not the top, which
                            // can't go anywhere, nor "…", which stands for several.
                            .when(i > 0 && name != "…" && !archived, |d| {
                                d.on_drag(
                                    Dragged {
                                        src: self.src.clone(),
                                        paths: vec![path.clone()],
                                        folders: true,
                                    },
                                    |d: &Dragged, at, _, cx| super::drag::start_drag(d, at, cx),
                                )
                                .drags_out()
                            })
                            .when(drops && !(i == 0 && self.src == "pc"), |d| {
                                d.drag_over::<Dragged>(|s, _, _, cx| s.bg(theme(cx).selected))
                                    .on_drop({
                                        let path = path.clone();
                                        cx.listener(move |this, d: &Dragged, window, cx| {
                                            cx.stop_propagation();
                                            this.dropped(d, path.clone(), window, cx)
                                        })
                                    })
                                    .on_drop({
                                        let path = path.clone();
                                        cx.listener(
                                            move |this, paths: &gpui::ExternalPaths, _, cx| {
                                                cx.stop_propagation();
                                                this.dropped_outside_into(paths, path.clone(), cx)
                                            },
                                        )
                                    })
                            })
                            .on_click({
                                let path = path.clone();
                                cx.listener(move |this, _, _, cx| {
                                    this.open_place(&src, path.clone(), cx)
                                })
                            })
                            // The folder's menu, as on the empty space of its column (going to
                            // it first, when it's a folder above this one).
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.column_folder_menu(path.clone(), ev.position, cx)
                                }),
                            ),
                    )
            }))
    }

    /// The arrow before the path button `i`: a click lists the subfolders of `dir`, the
    /// folder before it, to go to one (`next`, the one after it, ticked).
    fn crumb_arrow(
        &self,
        i: usize,
        dir: &str,
        next: Option<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let open = self.sub_list.as_ref().filter(|l| l.dir == dir);
        let list = open.map(|l| self.sub_list_view(l, next, cx));
        let dir = dir.to_string();
        div()
            .id(("crumb-arrow", i))
            .fold_named(
                format!("Folders in {}", ferry_core::device::basename(&dir)),
                open.is_some(),
            )
            .debug_selector(move || format!("crumb-arrow-{i}"))
            .relative()
            .h(px(crate::theme::size::CTL_XS))
            .flex()
            .items_center()
            .rounded(crate::theme::size::r4())
            .cursor(gpui::CursorStyle::PointingHand)
            .when(open.is_some(), |d| d.bg(t.hover_strong))
            .hover(|s| s.bg(t.hover_strong))
            .child(icon(
                if open.is_some() {
                    Icon::Down
                } else {
                    Icon::Right
                },
                if open.is_some() { t.text } else { t.disabled },
            ))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_sub_list(dir.clone(), cx)))
            .children(list)
    }

    /// Lists the subfolders of `dir` under its arrow, or closes the list when it's open.
    pub(in crate::pane) fn toggle_sub_list(&mut self, dir: String, cx: &mut Context<Self>) {
        if self.sub_list.as_ref().is_some_and(|l| l.dir == dir) {
            self.sub_list = None;
            cx.notify();
            return;
        }
        self.sub_list = Some(SubList {
            dir: dir.clone(),
            names: None,
        });
        let dev = self.dev.clone();
        cx.spawn(async move |this, cx| {
            let read = {
                let dir = dir.clone();
                cx.background_executor()
                    .spawn(async move { folder::read_with(&dev, &dir, true) })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                let Some(l) = this.sub_list.as_mut().filter(|l| l.dir == dir) else {
                    return;
                };
                // A folder that can't be read has none to offer.
                let mut names: Vec<String> = read
                    .map(|es| es.into_iter().filter(|e| e.dir).map(|e| e.name).collect())
                    .unwrap_or_default();
                names.sort_by(|a, b| ferry_core::device::name_order(a, b));
                l.names = Some(names);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The list of a folder's subfolders under its arrow: scrolls when long, each name at most
    /// `SUB_LIST_WIDTH` wide.
    fn sub_list_view(
        &self,
        l: &SubList,
        next: Option<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let row = |id: ElementId, ic: Icon, color: Rgba, name: String| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(crate::theme::size::CTL_MD))
                .rounded(crate::theme::size::r8())
                .text_color(color)
                .child(icon(ic, t.muted))
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(SUB_LIST_WIDTH))
                        .truncate()
                        .child(name),
                )
        };
        let rows: Vec<gpui::AnyElement> = match &l.names {
            None => vec![
                row(
                    "sub-list-wait".into(),
                    Icon::Blank,
                    t.muted,
                    "Reading…".into(),
                )
                .into_any_element(),
            ],
            Some(names) if names.is_empty() => vec![
                row(
                    "sub-list-none".into(),
                    Icon::Blank,
                    t.muted,
                    "No folders in it".into(),
                )
                .into_any_element(),
            ],
            Some(names) => names
                .iter()
                .enumerate()
                .map(|(k, name)| {
                    let on = next.as_deref() == Some(name.as_str());
                    let to = join(&l.dir, name);
                    let src = self.src.clone();
                    row(("sub-list", k).into(), Icon::Folder, t.text, name.clone())
                        .named(gpui::Role::MenuItem, name.clone())
                        .reached()
                        .debug_selector(move || format!("sub-list-{k}"))
                        .when(on, |d| d.bg(t.selected))
                        .hover(|s| s.bg(t.hover_strong))
                        .tooltip({
                            let tip = name.clone();
                            move |_, cx| crate::widgets::Tip::view(tip.clone().into(), cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.sub_list = None;
                            this.open_place(&src, to.clone(), cx);
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .collect(),
        };
        div().absolute().top(gpui::relative(1.)).left_0().child(
            deferred(
                gpui::anchored().snap_to_window().child(
                    div()
                        .id("sub-list")
                        .role(gpui::Role::Menu)
                        .debug_selector(|| "sub-list".into())
                        .mt_1()
                        .p_1()
                        .flex()
                        .flex_col()
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .wheel_on_axis()
                        .bg(t.overlay)
                        .rounded(crate::theme::size::r8())
                        .shadow(t.floating())
                        .occlude()
                        .cursor(gpui::CursorStyle::Arrow)
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.sub_list = None;
                            cx.notify();
                        }))
                        .children(rows)
                        .scrollbars(),
                ),
            )
            .with_priority(1),
        )
    }

    /// A Search tab's place in the path bar: what it searched for and where, not the folder
    /// under its results. A press types a path, to go to a folder from there.
    pub(in crate::pane) fn search_crumb(
        &self,
        q: String,
        place: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        div()
            .id("search-crumb")
            .button_named("Change the search")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .gap_1p5()
            .px_1p5()
            .text_sm()
            .cursor(gpui::CursorStyle::IBeam)
            .child(icon(Icon::Search, t.muted))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(t.text)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(format!("“{q}”")),
            )
            .child(div().flex_none().text_color(t.muted).child(place))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.prevent_default();
                    this.type_path(&TypePath, window, cx)
                }),
            )
    }

    /// The path field with the list of folders under it.
    pub(in crate::pane) fn path_field(
        &self,
        field: &Entity<TextField>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        // No folder to go on to and words or a command typed: Enter (or ↑/↓ then Enter) searches
        // for them or runs it.
        let offer = self.offer(cx);
        let offer_on = offer.is_some() && self.path_ui.picked == Some(0);
        let list = (!self.path_ui.shown.is_empty() || offer.is_some()).then(|| {
            deferred(
                div()
                    .id("path-list")
                    .named(gpui::Role::ListBox, "Folders that match")
                    .absolute()
                    .top(px(38.))
                    .left_0()
                    .min_w(px(260.))
                    .p_1()
                    .flex()
                    .flex_col()
                    .bg(t.overlay)
                    .rounded(crate::theme::size::r8())
                    .shadow(t.floating())
                    .occlude()
                    .children(self.path_ui.shown.iter().enumerate().map(|(i, name)| {
                        let on = self.path_ui.picked == Some(i);
                        div()
                            .id(("path-match", i))
                            .named(gpui::Role::ListBoxOption, name.clone())
                            .aria_selected(on)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .h(px(crate::theme::size::CTL_MD))
                            .rounded(crate::theme::size::r8())
                            .text_color(t.text)
                            .when(on, |d| d.bg(t.selected))
                            .hover(|s| s.bg(t.hover))
                            .child(icon(Icon::Folder, t.muted))
                            .child(name.clone())
                            // Pressed, not clicked: the field keeps the focus until it goes.
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.path_pick(i, window, cx);
                                }),
                            )
                    }))
                    .children(offer.map(|offer| {
                        let mark = match offer {
                            Offer::Search(_) => Icon::Search,
                            Offer::Run(_) => Icon::Terminal,
                        };
                        div()
                            .id("path-offer")
                            .named(gpui::Role::ListBoxOption, offer.words())
                            .aria_selected(offer_on)
                            .when(offer_on, |d| d.bg(t.selected))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .h(px(crate::theme::size::CTL_MD))
                            .rounded(crate::theme::size::r8())
                            .text_color(t.text)
                            .hover(|s| s.bg(t.hover))
                            .child(icon(mark, t.muted))
                            .child(offer.words())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.take_offer(offer.clone(), window, cx);
                                }),
                            )
                    })),
            )
            .with_priority(1)
        });
        div()
            .id("path-field")
            .key_context("PathField")
            .relative()
            .flex_1()
            .min_w_0()
            .on_action(cx.listener(|this, _: &PathUp, _, cx| this.path_step(false, cx)))
            .on_action(cx.listener(|this, _: &PathDown, _, cx| this.path_step(true, cx)))
            .on_action(cx.listener(|this, _: &PathComplete, _, cx| this.path_complete(cx)))
            .child(field.clone())
            .children(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn words_without_a_separator_are_searched_for() {
        assert!(searchable("report*.pdf", true));
        assert!(searchable(" holiday photos ", false));
        assert!(!searchable("docs/report", true));
        assert!(!searchable("C:\\Users", true));
        assert!(searchable("a\\b", false));
        assert!(!searchable("~", true));
        assert!(!searchable("$HOME", true));
        assert!(!searchable("..", true));
        assert!(!searchable("  ", true));
        assert!(!searchable(">code .", true));
    }

    #[test]
    fn a_command_is_what_follows_the_mark() {
        assert_eq!(command(" > code . "), Some("code ."));
        assert_eq!(command(">"), Some(""));
        assert_eq!(command("code ."), None);
        assert_eq!(command("./>x"), None);
    }

    #[test]
    fn paths_are_cleaned_and_resolved() {
        assert_eq!(clean("/a//b/./c/"), "/a/b/c");
        assert_eq!(clean("/a/b/.."), "/a");
        assert_eq!(clean("/.."), "/");
        assert_eq!(clean("/"), "/");
        assert_eq!(resolve("/a", "b/c"), "/a/b/c");
        assert_eq!(resolve("/a", "/x/"), "/x");
        assert_eq!(resolve("/a/b", ".."), "/a");
    }

    #[test]
    fn typed_text_splits_at_its_last_slash() {
        assert_eq!(split_typed("/Users/du"), (Some("/Users/"), "du"));
        assert_eq!(split_typed("/Users/"), (Some("/Users/"), ""));
        assert_eq!(split_typed("/Us"), (Some("/"), "Us"));
        assert_eq!(split_typed("Do"), (None, "Do"));
        assert_eq!(split_typed(""), (None, ""));
    }

    #[test]
    fn names_match_by_start_ignoring_case() {
        let names = v(&["Documents", "downloads", "Desktop", ".config", "Music"]);
        assert_eq!(matching(&names, "do", 12), v(&["Documents", "downloads"]));
        assert_eq!(
            matching(&names, "", 12),
            v(&["Desktop", "Documents", "downloads", "Music"])
        );
        assert_eq!(matching(&names, ".", 12), v(&[".config"]));
        assert_eq!(matching(&names, "", 2).len(), 2);
        assert!(matching(&names, "x", 12).is_empty());
    }

    #[test]
    fn names_match_in_order_with_numbers_by_value() {
        let names = v(&["dir10", "dir2", "dir1"]);
        assert_eq!(matching(&names, "dir", 12), v(&["dir1", "dir2", "dir10"]));
    }

    #[test]
    fn common_start_ignores_case() {
        assert_eq!(common_prefix(&v(&["Documents", "docs", "Dock"])), "Doc");
        assert_eq!(common_prefix(&v(&["abc"])), "abc");
        assert_eq!(common_prefix(&v(&["a", "b"])), "");
        assert_eq!(common_prefix(&[]), "");
        assert_eq!(common_prefix(&v(&["éa", "éb"])), "é");
    }

    #[test]
    fn deep_paths_keep_their_top_and_their_last_folder() {
        let names = v(&["Computer", "Users", "me", "projects", "rust", "app", "src"]);
        assert_eq!(collapse(&names, 200).len(), 7);
        let c = collapse(&names, 30);
        assert_eq!(c[0], Some(0));
        assert_eq!(c[1], None);
        assert_eq!(*c.last().unwrap(), Some(6));
        assert!(c.len() < 7);
        // Hardly any room: still the top, "…" and the folder itself.
        assert_eq!(collapse(&names, 1), vec![Some(0), None, Some(6)]);
        assert_eq!(collapse(&[], 10), vec![]);
        assert_eq!(collapse(&v(&["Computer"]), 1), vec![Some(0)]);
    }

    #[test]
    fn one_folder_left_out_is_shown_not_dotted() {
        let names = v(&["Computer", "a", "bbbbbbbbbbbb", "c"]);
        assert_eq!(collapse(&names, 24), vec![Some(0), None, Some(3)]);
        assert_eq!(collapse(&names, 30).len(), 4);
    }
}
