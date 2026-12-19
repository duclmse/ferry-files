//! The Find duplicates panel: files with the same content under one or two folders (on any
//! devices), or pictures that look the same (resized, recompressed, converted, lightly edited),
//! in groups, to pick the extra copies and delete them (backed up first). The searches are
//! ferry-core's (`dupes`, `similar`).

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::theme::theme;
use crate::widgets::{check_box, icon, icon_button, word_button};
use ferry_core::device::{basename, dirname};
use ferry_core::dupes::{self, Dupe, Dupes};
use ferry_core::similar::{self, Picture};
use ferry_core::state::AppState;
use ferry_core::undo::Undo;
use gpui::{div, prelude::*, px, uniform_list, Context, EventEmitter, SharedString, Window};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Smallest file looked at: label and bytes.
const MIN_SIZES: [(&str, u64); 5] = [
    ("Any size", 1),
    ("100 KB and up", 100_000),
    ("1 MB and up", 1_000_000),
    ("10 MB and up", 10_000_000),
    ("100 MB and up", 100_000_000),
];

/// How close two pictures' hashes must be, by the bits they may differ in: label and bits.
const CLOSENESS: [(&str, u32); 4] = [
    ("Strict", 4),
    ("Close", similar::DEFAULT_CLOSENESS),
    ("Loose", 12),
    ("Looser", similar::MAX_CLOSENESS),
];

/// What the panel looks for.
#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    /// Files with the same bytes.
    Same,
    /// Pictures that look the same.
    Pictures,
}

/// A similar pictures search's result, kept for regrouping at another closeness.
struct Pictures {
    all: Vec<Picture>,
    /// Which folders searched are on the computer, by `Picture::at` (before mapping to all).
    pc: Vec<bool>,
    /// The folders searched, as indexes into all the panel's.
    index: Vec<usize>,
    /// Pictures listed, read or not.
    files: u32,
    unread: u32,
    read: u32,
}

pub enum DupesEvent {
    Close,
    /// Show this file, on `src`, in the active pane.
    Show {
        src: String,
        path: String,
    },
    /// Files in `dir` on `src` went: panes showing it list it again.
    Changed {
        src: String,
        dir: String,
    },
    /// Deleting can be undone: what it was, and how.
    Did(String, Undo),
}

/// A folder to look in: (device id, folder, the device's name).
pub type Place = (String, String, String);

/// A row of the results: a group's heading, or one of its files.
#[derive(Clone, Copy)]
enum Row {
    Head(usize),
    File(usize, usize),
}

pub struct DupesView {
    st: Arc<AppState>,
    folders: Vec<Place>,
    use_folder: Vec<bool>,
    hidden: bool,
    min: usize,
    /// Set while searching; stops it.
    stop: Option<Arc<AtomicBool>>,
    progress: Arc<Mutex<String>>,
    asked: u32,
    found: Option<Dupes>,
    rows: Vec<Row>,
    /// Picked to delete: (folder index, path).
    chosen: HashSet<(usize, String)>,
    note: Option<(String, bool)>,
    /// Hands the note to the window's notifications as it's drawn (`told.rs`).
    teller: crate::told::Teller,
    deleting: bool,
    look: Look,
    /// Index into CLOSENESS.
    closeness: usize,
    pictures: Option<Pictures>,
    /// Each picture's size in pixels, by (folder index, path).
    pixels: HashMap<(usize, String), (u32, u32)>,
    /// When the last search started, for how long it took.
    started: Option<std::time::Instant>,
    took: Option<Duration>,
}

impl EventEmitter<DupesEvent> for DupesView {}

/// The copy to keep in a group: one on the computer, else the oldest. Similar pictures come
/// with theirs first (the most pixels: `similar::regroup`).
fn keeper(g: &[Dupe], folders: &[Place], look: Look) -> usize {
    if look == Look::Pictures {
        return 0;
    }
    (0..g.len())
        .min_by_key(|&i| (folders[g[i].at].0 != "pc", g[i].mtime, i))
        .unwrap_or(0)
}

impl DupesView {
    pub fn new(st: Arc<AppState>, folders: Vec<Place>, hidden: bool, look: Look) -> Self {
        DupesView {
            st,
            use_folder: vec![true; folders.len()],
            folders,
            hidden,
            min: 0,
            stop: None,
            progress: Arc::new(Mutex::new(String::new())),
            asked: 0,
            found: None,
            rows: vec![],
            chosen: HashSet::new(),
            note: None,
            teller: Default::default(),
            deleting: false,
            look,
            closeness: 1,
            pictures: None,
            pixels: HashMap::new(),
            started: None,
            took: None,
        }
    }

    fn set_look(&mut self, look: Look, cx: &mut Context<Self>) {
        if self.look == look {
            return;
        }
        self.stop(cx);
        self.stop = None;
        self.asked += 1;
        self.look = look;
        self.found = None;
        self.pictures = None;
        self.pixels.clear();
        self.rows.clear();
        self.chosen.clear();
        self.note = None;
        cx.notify();
    }

    /// The groups again at closeness `i`, from the hashes found: nothing is read. What's chosen
    /// stays chosen where it's still in a group.
    fn set_closeness(&mut self, i: usize, cx: &mut Context<Self>) {
        self.closeness = i;
        if let Some(p) = &self.pictures {
            let groups = similar::regroup(&p.pc, &p.all, CLOSENESS[i].1);
            let complete = self.found.as_ref().is_none_or(|d| d.complete);
            self.found = Some(picture_groups(p, &groups, complete));
            let kept: HashSet<(usize, String)> = self
                .found
                .iter()
                .flat_map(|d| d.groups.iter().flatten())
                .map(|x| (x.at, x.path.clone()))
                .collect();
            self.chosen.retain(|k| kept.contains(k));
            self.rows_again();
        }
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let index: Vec<usize> = (0..self.folders.len())
            .filter(|&i| self.use_folder[i])
            .collect();
        if index.is_empty() {
            self.note = Some(("Pick a folder to look in.".into(), true));
            cx.notify();
            return;
        }
        let mut devs = vec![];
        for &i in &index {
            match self.st.source(Some(&self.folders[i].0)) {
                Ok(d) => devs.push((d, self.folders[i].1.clone())),
                Err(e) => {
                    self.note = Some((e, true));
                    cx.notify();
                    return;
                }
            }
        }
        self.asked += 1;
        let asked = self.asked;
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        self.found = None;
        self.rows.clear();
        self.chosen.clear();
        self.note = None;
        if let Ok(mut p) = self.progress.lock() {
            *p = "Looking…".into();
        }
        let (hidden, min) = (self.hidden, MIN_SIZES[self.min].1);
        let progress = self.progress.clone();
        self.started = Some(std::time::Instant::now());
        self.took = None;
        self.pictures = None;
        self.pixels.clear();
        cx.notify();
        if self.look == Look::Pictures {
            self.search_pictures(devs, index, asked, stop, cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    dupes::find_dupes(&devs, hidden, min, &stop, |text| {
                        if let Ok(mut p) = progress.lock() {
                            *p = text;
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.stop = None;
                this.took = this.started.map(|s| s.elapsed());
                let mut d = done;
                // Results index the folders searched; map them back to all of them.
                for g in &mut d.groups {
                    for f in g.iter_mut() {
                        f.at = index[f.at];
                    }
                }
                this.found = Some(d);
                this.rows_again();
                cx.notify();
            });
        })
        .detach();
        self.tick(cx);
    }

    fn search_pictures(
        &mut self,
        devs: Vec<(Arc<ferry_core::device::Device>, String)>,
        index: Vec<usize>,
        asked: u32,
        stop: Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let (hidden, closeness) = (self.hidden, CLOSENESS[self.closeness].1);
        let progress = self.progress.clone();
        cx.spawn(async move |this, cx| {
            let pc: Vec<bool> = devs.iter().map(|(d, _)| d.kind() == "pc").collect();
            let done = cx
                .background_executor()
                .spawn(async move {
                    similar::find_similar(&devs, hidden, closeness, &stop, |text| {
                        if let Ok(mut p) = progress.lock() {
                            *p = text;
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.stop = None;
                this.took = this.started.map(|s| s.elapsed());
                let p = Pictures {
                    all: done.pictures,
                    pc,
                    index,
                    files: done.files,
                    unread: done.unread,
                    read: done.read,
                };
                let found = picture_groups(&p, &done.groups, done.complete);
                this.pixels = p
                    .all
                    .iter()
                    .map(|x| ((p.index[x.at], x.path.clone()), (x.w, x.h)))
                    .collect();
                this.found = Some(found);
                this.pictures = Some(p);
                this.rows_again();
                cx.notify();
            });
        })
        .detach();
        self.tick(cx);
    }

    /// Shows how far along it is while it looks.
    fn tick(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let more = this
                .update(cx, |this, cx| {
                    cx.notify();
                    this.stop.is_some()
                })
                .unwrap_or(false);
            if !more {
                break;
            }
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = &self.stop {
            s.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn rows_again(&mut self) {
        self.rows.clear();
        if let Some(d) = &self.found {
            for (gi, g) in d.groups.iter().enumerate() {
                self.rows.push(Row::Head(gi));
                self.rows.extend((0..g.len()).map(|fi| Row::File(gi, fi)));
            }
        }
    }

    fn keep_one(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &self.found else { return };
        self.chosen.clear();
        for g in &d.groups {
            let k = keeper(g, &self.folders, self.look);
            self.chosen.extend(
                g.iter()
                    .enumerate()
                    .filter(|(i, _)| *i != k)
                    .map(|(_, x)| (x.at, x.path.clone())),
            );
        }
        cx.notify();
    }

    fn flip(&mut self, key: (usize, String), cx: &mut Context<Self>) {
        if !self.chosen.remove(&key) {
            self.chosen.insert(key);
        }
        cx.notify();
    }

    fn chosen_bytes(&self) -> u64 {
        self.found.as_ref().map_or(0, |d| {
            d.groups
                .iter()
                .flatten()
                .filter(|x| self.chosen.contains(&(x.at, x.path.clone())))
                .map(|x| x.size)
                .sum()
        })
    }

    /// A group with every copy picked would lose the file.
    fn all_of_one(&self) -> bool {
        self.found.as_ref().is_some_and(|d| {
            d.groups.iter().any(|g| {
                g.iter()
                    .all(|x| self.chosen.contains(&(x.at, x.path.clone())))
            })
        })
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.all_of_one() {
            self.note = Some(("Keep at least one copy in each group.".into(), true));
            cx.notify();
            return;
        }
        let n = self.chosen.len();
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            format!("Delete {n} file{}?", if n == 1 { "" } else { "s" }),
            format!(
                "{} in all. Each is backed up first.",
                crate::folder::human_size(self.chosen_bytes())
            ),
            "Delete",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.delete_now(cx));
            },
        )
        .icon(Icon::Trash)
        .show(cx);
    }

    fn delete_now(&mut self, cx: &mut Context<Self>) {
        if self.deleting {
            return;
        }
        self.deleting = true;
        let mut picked: Vec<(usize, String)> = self.chosen.iter().cloned().collect();
        picked.sort();
        let folders = self.folders.clone();
        let st = self.st.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (gone, undo, error) = cx
                .background_executor()
                .spawn(async move {
                    let mut gone: Vec<(usize, String)> = vec![];
                    let mut undo: HashMap<String, Vec<(String, bool, Option<String>)>> =
                        HashMap::new();
                    let mut error = None;
                    for (at, path) in picked {
                        let src = &folders[at].0;
                        let done = st
                            .source(Some(src))
                            .and_then(|d| d.remove(&path).map_err(|e| e.to_string()));
                        match done {
                            Ok(backup) => {
                                undo.entry(src.clone()).or_default().push((
                                    path.clone(),
                                    false,
                                    backup,
                                ));
                                gone.push((at, path));
                            }
                            Err(e) => {
                                error = Some(format!("{}: {e}", basename(&path)));
                                break;
                            }
                        }
                    }
                    (gone, undo, error)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.deleting = false;
                for (src, items) in undo {
                    let what = match (items.len(), this.look) {
                        (1, _) => basename(&items[0].0).to_string(),
                        (n, Look::Same) => format!("{n} duplicates"),
                        (n, Look::Pictures) => format!("{n} similar pictures"),
                    };
                    let place = this
                        .folders
                        .iter()
                        .find(|f| f.0 == src)
                        .map_or(String::new(), |f| f.2.clone());
                    let mut dirs: Vec<String> = items.iter().map(|x| dirname(&x.0)).collect();
                    dirs.sort();
                    dirs.dedup();
                    cx.emit(DupesEvent::Did(
                        format!("Deleted {what} from {place}"),
                        Undo::Delete {
                            src: src.clone(),
                            items,
                        },
                    ));
                    for dir in dirs {
                        cx.emit(DupesEvent::Changed {
                            src: src.clone(),
                            dir,
                        });
                    }
                }
                if let Some(d) = &mut this.found {
                    for g in &mut d.groups {
                        g.retain(|x| !gone.contains(&(x.at, x.path.clone())));
                    }
                    d.groups.retain(|g| g.len() > 1);
                }
                if let Some(p) = &mut this.pictures {
                    let index = p.index.clone();
                    p.all
                        .retain(|x| !gone.contains(&(index[x.at], x.path.clone())));
                }
                this.chosen.retain(|x| !gone.contains(x));
                this.rows_again();
                let words = format!(
                    "Deleted {} file{}. They're in Backups on {}.",
                    gone.len(),
                    if gone.len() == 1 { "" } else { "s" },
                    ferry_core::platform::COMPUTER
                );
                this.note = Some(match error {
                    None => (words, false),
                    Some(e) => (format!("{words} Then: {e}"), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
        cx.emit(DupesEvent::Close);
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let searching = self.stop.is_some();
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(t.line)
            .children(
                self.folders
                    .iter()
                    .enumerate()
                    .map(|(i, (src, dir, label))| {
                        let on = self.use_folder[i];
                        div()
                            .id(("dupe-folder", i))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(check_box(on, t))
                            .child(format!(
                                "{} on {label}",
                                ferry_core::platform::shown_on(src, dir)
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.use_folder[i] = !this.use_folder[i];
                                cx.notify();
                            }))
                    }),
            )
            .child(div().w_full())
            .when(self.look == Look::Same, |d| {
                d.children(MIN_SIZES.iter().enumerate().map(|(i, (label, _))| {
                    chip(("dupe-min", i), label, self.min == i, cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.min = i;
                            cx.notify();
                        },
                    ))
                }))
            })
            .when(self.look == Look::Pictures, |d| {
                d.child(div().text_color(t.muted).child("Closeness:"))
                    .children(CLOSENESS.iter().enumerate().map(|(i, (label, bits))| {
                        chip(("dupe-close", i), label, self.closeness == i, cx)
                            .tooltip(move |_, cx| {
                                crate::widgets::Tip::view(
                                    format!(
                                    "Pictures whose fingerprints differ in up to {bits} of 64 bits"
                                )
                                    .into(),
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.set_closeness(i, cx)))
                    }))
            })
            .child(if searching {
                icon_button(
                    "dupes-stop",
                    Icon::Stop,
                    "Stop",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.stop(cx)),
                )
                .into_any_element()
            } else {
                icon_button(
                    "dupes-find",
                    Icon::Search,
                    match self.look {
                        Look::Same => "Find duplicates",
                        Look::Pictures => "Find similar pictures",
                    },
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.search(cx)),
                )
                .into_any_element()
            })
    }

    fn summary(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = theme(cx);
        let d = self.found.as_ref()?;
        // All but the one each group would keep.
        let extra: u64 = d
            .groups
            .iter()
            .map(|g| {
                let k = keeper(g, &self.folders, self.look);
                g.iter()
                    .enumerate()
                    .filter(|(i, _)| *i != k)
                    .map(|(_, x)| x.size)
                    .sum::<u64>()
            })
            .sum();
        let n = |n: u32| n.to_string();
        let mut words = match (self.look, d.groups.is_empty()) {
            (Look::Same, true) => format!("No duplicates among {} files.", n(d.files)),
            (Look::Same, false) => format!(
                "{} groups of the same files among {} looked at; the extra copies take {}.",
                d.groups.len(),
                n(d.files),
                crate::folder::human_size(extra)
            ),
            (Look::Pictures, true) => {
                format!("No similar pictures among {}.", n(d.files))
            }
            (Look::Pictures, false) => format!(
                "{} pictures, {} groups; {} could be freed.",
                n(d.files),
                d.groups.len(),
                crate::folder::human_size(extra)
            ),
        };
        if let Some(p) = self.pictures.as_ref().filter(|p| p.unread > 0) {
            words += &format!(" {} couldn't be read.", n(p.unread));
        }
        if !d.complete {
            words += " The search stopped early, so there may be more.";
        }
        if d.from_index {
            words += " The files came from Ferry Service's index.";
        }
        if let Some(took) = self.took {
            let read = self
                .pictures
                .as_ref()
                .map(|p| format!(", {} read now", n(p.read)))
                .unwrap_or_default();
            words += &format!(" ({:.1} s{read})", took.as_secs_f64());
        }
        let n = self.chosen.len();
        Some(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(t.line)
                .child(div().flex_1().text_color(t.muted).child(words))
                .when(!d.groups.is_empty(), |b| {
                    b.child(word_button(
                        "dupes-keep",
                        None,
                        "Keep one per group",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.keep_one(cx)),
                    ))
                    .child(icon_button(
                        "dupes-clear",
                        Icon::Clear,
                        "Clear what's chosen",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.chosen.clear();
                            cx.notify();
                        }),
                    ))
                })
                .when(n > 0, |b| {
                    let label = if self.deleting {
                        "Deleting…".to_string()
                    } else {
                        format!("Delete {n}…")
                    };
                    b.child(crate::widgets::danger_word_button(
                        "dupes-delete",
                        Some(Icon::Trash),
                        label,
                        t,
                        cx.listener(|this, _, _, cx| {
                            if !this.deleting {
                                this.delete(cx)
                            }
                        }),
                    ))
                }),
        )
    }
}

impl Render for DupesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, place) = (cx.entity_id(), "Duplicates".to_string());
        self.teller.hand_on(id, &mut self.note, &place, cx);
        let t = theme(cx);
        let searching = self.stop.is_some();
        let progress = self.progress.lock().map(|p| p.clone()).unwrap_or_default();
        let n = self.rows.len();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::Copy, t.muted))
                    .child(div().text_base().child("Find duplicates"))
                    .child(chip("dupes-same", "Same content", self.look == Look::Same, cx).on_click(
                        cx.listener(|this, _, _, cx| this.set_look(Look::Same, cx)),
                    ))
                    .child(
                        chip("dupes-pictures", "Similar pictures", self.look == Look::Pictures, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.set_look(Look::Pictures, cx))),
                    )
                    .child(div().text_xs().text_color(t.muted).child(match self.look {
                        Look::Same => "Files with the same content, compared byte for byte.",
                        Look::Pictures => {
                            "Pictures that look the same: resized, recompressed, converted or lightly edited."
                        }
                    }))
                    .child(div().flex_1())
                    .child(icon_button(
                        "dupes-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.close(cx)),
                    )),
            )
            .child(self.bar(cx))
            .when(searching, |d| {
                d.child(div().px_3().py_1().text_color(t.muted).child(progress))
            })
            .children(self.summary(cx))
            .child(if n == 0 {
                div()
                    .p_4()
                    .text_color(t.muted)
                    .child(match (self.found.is_none() && !searching, self.look) {
                        (true, Look::Same) => "Pick the folders and the smallest size, then Find.",
                        (true, Look::Pictures) => {
                            "Pick the folders and how close pictures must be, then Find. Mirrored or cropped copies aren't found yet."
                        }
                        _ => "",
                    })
                    .into_any_element()
            } else {
                uniform_list(
                    "dupes",
                    n,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        let Some(d) = &this.found else {
                            return vec![];
                        };
                        range
                            .map(|i| match this.rows[i] {
                                Row::Head(gi) if this.look == Look::Pictures => div()
                                    .id(("dupe-row", i))
                                    .w_full()
                                    .h(px(28.))
                                    .px_3()
                                    .flex()
                                    .items_end()
                                    .text_xs()
                                    .text_color(t.muted)
                                    .child(format!("{} pictures alike", d.groups[gi].len()))
                                    .into_any_element(),
                                Row::Head(gi) => {
                                    let g = &d.groups[gi];
                                    div()
                                        .id(("dupe-row", i))
                                        .w_full()
                                        .h(px(28.))
                                        .px_3()
                                        .flex()
                                        .items_end()
                                        .text_xs()
                                        .text_color(t.muted)
                                        .child(format!(
                                            "{} copies, {} each",
                                            g.len(),
                                            crate::folder::human_size(g[0].size)
                                        ))
                                        .into_any_element()
                                }
                                Row::File(gi, fi) => {
                                    let f = &d.groups[gi][fi];
                                    let key = (f.at, f.path.clone());
                                    let on = this.chosen.contains(&key);
                                    let (src, top, label) = &this.folders[f.at];
                                    // Within the folder looked in, as the whole path is long.
                                    let shown = f
                                        .path
                                        .strip_prefix(top.trim_end_matches('/'))
                                        .and_then(|p| p.strip_prefix('/'))
                                        .unwrap_or(&f.path);
                                    let shown = ferry_core::platform::shown_on(src, shown);
                                    let (src, path) = (src.clone(), f.path.clone());
                                    // A similar picture's own size, its pixels, and the one kept.
                                    let detail = (this.look == Look::Pictures).then(|| {
                                        let px = match this.pixels.get(&key) {
                                            Some(&(w, h)) if w > 0 => format!("{w}×{h}, "),
                                            _ => String::new(),
                                        };
                                        let best = if fi == 0 { " · best" } else { "" };
                                        format!("{px}{}{best}", crate::folder::human_size(f.size))
                                    });
                                    div()
                                        .id(("dupe-row", i))
                                        .w_full()
                                        .h(px(28.))
                                        .px_3()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .border_b_1()
                                        .border_color(t.line)
                                        .when(on, |d| d.bg(t.selected))
                                        .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                                        .child(check_box(on, t))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(SharedString::from(shown)),
                                        )
                                        .children(detail.map(|w| {
                                            div().text_xs().text_color(t.muted).child(w)
                                        }))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(t.muted)
                                                .child(label.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(t.muted)
                                                .child(crate::folder::date(f.mtime)),
                                        )
                                        .child(icon_button(
                                            ("dupe-show", i),
                                            Icon::Folder,
                                            "Show in its folder",
                                            true,
                                            t,
                                            cx.listener(move |_, _, _, cx| {
                                                cx.emit(DupesEvent::Show {
                                                    src: src.clone(),
                                                    path: path.clone(),
                                                })
                                            }),
                                        ))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.flip(key.clone(), cx)
                                        }))
                                        .into_any_element()
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .scrollbars()
                .into_any_element()
            })
    }
}

/// A choice among a few, as a rounded word.
fn chip(
    id: impl Into<gpui::ElementId>,
    label: &str,
    on: bool,
    cx: &mut Context<DupesView>,
) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    div()
        .id(id)
        .px_2()
        .h(px(24.))
        .flex()
        .items_center()
        .rounded(crate::theme::size::r6())
        .border_1()
        .border_color(if on { t.accent } else { t.line_strong })
        .when(on, |d| d.bg(t.selected))
        .cursor_pointer()
        .child(label.to_string())
}

/// `groups` of `p`'s pictures as the panel lists them, their folders mapped to all the panel's.
fn picture_groups(p: &Pictures, groups: &[Vec<usize>], complete: bool) -> Dupes {
    Dupes {
        groups: groups
            .iter()
            .map(|g| {
                g.iter()
                    .map(|&i| {
                        let x = &p.all[i];
                        Dupe {
                            at: p.index[x.at],
                            path: x.path.clone(),
                            name: x.name.clone(),
                            size: x.size,
                            mtime: x.mtime,
                        }
                    })
                    .collect()
            })
            .collect(),
        files: p.files,
        complete,
        from_index: false,
    }
}
