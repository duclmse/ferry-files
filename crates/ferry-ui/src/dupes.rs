//! The Find duplicates panel (the Tauri app's `src/app/dupes.rs`): files with the same content
//! under one or two folders (on any devices), in groups, to pick the extra copies and delete them
//! (backed up first). The search is ferry-core's (`dupes`).

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::theme::theme;
use crate::widgets::{check_box, icon, icon_button, word_button};
use ferry_core::device::{basename, dirname};
use ferry_core::dupes::{self, Dupe, Dupes};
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
    deleting: bool,
}

impl EventEmitter<DupesEvent> for DupesView {}

/// The copy to keep in a group: one on the computer, else the oldest.
fn keeper(g: &[Dupe], folders: &[Place]) -> usize {
    (0..g.len())
        .min_by_key(|&i| (folders[g[i].at].0 != "mac", g[i].mtime, i))
        .unwrap_or(0)
}

impl DupesView {
    pub fn new(st: Arc<AppState>, folders: Vec<Place>, hidden: bool) -> Self {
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
            deleting: false,
        }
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
        cx.notify();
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
        // Shows how far along it is while it looks.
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
            let k = keeper(g, &self.folders);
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
                    let what = if items.len() == 1 {
                        basename(&items[0].0).to_string()
                    } else {
                        format!("{} duplicates", items.len())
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
            .children(MIN_SIZES.iter().enumerate().map(|(i, (label, _))| {
                let on = self.min == i;
                div()
                    .id(("dupe-min", i))
                    .px_2()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .rounded(crate::theme::size::r6())
                    .border_1()
                    .border_color(if on { t.accent } else { t.line_strong })
                    .when(on, |d| d.bg(t.selected))
                    .child(*label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.min = i;
                        cx.notify();
                    }))
            }))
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
                    "Find duplicates",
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
        let extra: u64 = d
            .groups
            .iter()
            .map(|g| g[0].size * (g.len() as u64 - 1))
            .sum();
        let mut words = if d.groups.is_empty() {
            format!("No duplicates among {} files.", d.files)
        } else {
            format!(
                "{} groups of the same files among {} looked at; the extra copies take {}.",
                d.groups.len(),
                d.files,
                crate::folder::human_size(extra)
            )
        };
        if !d.complete {
            words += " The search stopped early, so there may be more.";
        }
        if d.from_index {
            words += " The files came from Ferry Service's index.";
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
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child("Files with the same content, compared byte for byte."),
                    )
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
                    .child(if self.found.is_none() && !searching {
                        "Pick the folders and the smallest size, then Find."
                    } else {
                        ""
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
                                        .child(check_box(on, t))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(SharedString::from(shown)),
                                        )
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
            // Notices are at the bottom.
            .when_some(self.note.clone(), |d, (w, bad)| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_color(if bad { t.danger } else { t.ok })
                        .child(w),
                )
            })
    }
}
