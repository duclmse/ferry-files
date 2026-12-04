//! The Backups panel (the Tauri app's `src/app/safety.rs`): every file backed up before it was
//! replaced or deleted, newest first, where it came from, and Restore, which puts it back where
//! it was (replacing what's there now, which is backed up in turn), through ferry-core's
//! `safety`.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::safety::{self, Backup};
use ferry_core::state::AppState;
use gpui::{
    div, prelude::*, px, uniform_list, Context, Entity, EventEmitter, SharedString, Subscription,
    Window,
};
use std::sync::Arc;

/// The id of the one device whose place is `place`; "mac" is always there. `devs` is (id, place).
fn match_place(devs: &[(String, String)], place: &str) -> Result<Option<String>, String> {
    if place == "mac" {
        return Ok(Some("mac".into()));
    }
    let mut found = devs.iter().filter(|(_, p)| p == place);
    match (found.next(), found.next()) {
        (None, _) => Ok(None),
        (Some((id, _)), None) => Ok(Some(id.clone())),
        _ => Err(format!(
            "More than one connected device is called {place}, so it can't tell which this came from. Disconnect the others, then restore it."
        )),
    }
}

pub enum BackupsEvent {
    /// Show this folder of the computer's (the backups folder) in a pane.
    Show(String),
    /// A backup went back to this folder on `src`: panes showing it list it again.
    Restored {
        src: String,
        dir: String,
    },
    Close,
}

pub struct BackupsView {
    st: Arc<AppState>,
    all: Vec<Backup>,
    shown: Vec<Backup>,
    filter: Entity<TextField>,
    note: Option<(String, bool)>,
    loading: bool,
    /// Clearing them all was asked for: asked again before it's done.
    clearing: bool,
    _sub: Subscription,
}

impl EventEmitter<BackupsEvent> for BackupsView {}

impl BackupsView {
    pub fn new(st: Arc<AppState>, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Find by name or where it was");
            f
        });
        let sub = cx.subscribe(&filter, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Changed(t) = ev {
                this.apply(t, cx);
            }
        });
        let mut this = BackupsView {
            st,
            all: vec![],
            shown: vec![],
            filter,
            note: None,
            loading: true,
            clearing: false,
            _sub: sub,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.spawn(async move |this, cx| {
            let list = cx
                .background_executor()
                .spawn(async { safety::backups() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.all = list;
                let t = this.filter.read(cx).text().to_string();
                this.apply(&t, cx);
            });
        })
        .detach();
    }

    fn apply(&mut self, text: &str, cx: &mut Context<Self>) {
        let q = text.trim().to_lowercase();
        self.shown = self
            .all
            .iter()
            .filter(|b| {
                q.is_empty()
                    || b.name.to_lowercase().contains(&q)
                    || b.note
                        .as_ref()
                        .is_some_and(|n| n.path.to_lowercase().contains(&q))
            })
            .cloned()
            .collect();
        cx.notify();
    }

    /// The connected device a backup came from, by its place ("mac", "adb:Pixel 7"). Err when
    /// that place fits two connected devices (the note holds only the kind and name, so two
    /// phones of one model can't be told apart): it isn't guessed.
    fn source_of(&self, place: &str) -> Result<Option<String>, String> {
        let devs: Vec<(String, String)> = self
            .st
            .devs()
            .iter()
            .map(|(id, c)| (id.clone(), format!("{}:{}", c.dev.kind(), c.dev.label())))
            .collect();
        match_place(&devs, place)
    }

    fn restore(&mut self, b: Backup, cx: &mut Context<Self>) {
        let Some(note) = b.note.clone() else {
            return;
        };
        let src = match self.source_of(&note.place) {
            Ok(Some(src)) => src,
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
                return;
            }
            Ok(None) => {
                self.note = Some((
                    format!(
                        "It came from {}, which isn't connected. Connect it, then restore it.",
                        note.place
                    ),
                    true,
                ));
                cx.notify();
                return;
            }
        };
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
                return;
            }
        };
        self.note = Some((format!("Restoring {}…", b.name), false));
        cx.notify();
        let (file, path, mac) = (b.file.clone(), note.path.clone(), src == "mac");
        cx.spawn(async move |this, cx| {
            let (f, p) = (file.clone(), path.clone());
            let done = cx
                .background_executor()
                .spawn(async move { safety::restore(&dev, mac, &f, &p) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(w) => {
                        this.note = Some((
                            match w.backup {
                                Some(_) => {
                                    format!("Restored {}. What was there is backed up too.", b.name)
                                }
                                None => format!("Restored {}.", b.name),
                            },
                            false,
                        ));
                        cx.emit(BackupsEvent::Restored {
                            src,
                            dir: ferry_core::device::dirname(&path),
                        });
                        this.load(cx);
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.clearing {
            self.clearing = true;
            cx.notify();
            return;
        }
        self.clearing = false;
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async { safety::clear_backups() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match done {
                    Ok(()) => (
                        format!(
                            "The backups are in the {}: they can be got back from there.",
                            TRASH
                        ),
                        false,
                    ),
                    Err(e) => (e, true),
                });
                this.load(cx);
            });
        })
        .detach();
    }
}

/// What the computer calls its Trash.
const TRASH: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

fn when(secs: i64) -> String {
    crate::folder::date(secs)
}

impl Render for BackupsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.shown.len();
        let total: u64 = self.all.iter().map(|b| b.size).sum();
        let dir = ferry_core::platform::app_path(&ferry_core::device::backup_dir());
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
                    .child(icon(Icon::Backups, t.muted))
                    .child(div().text_base().child("Backups"))
                    .child(div().text_xs().text_color(t.muted).child(format!(
                        "{} files, {}, made before a file was replaced or deleted",
                        self.all.len(),
                        crate::folder::human_size(total)
                    )))
                    .child(div().flex_1())
                    .child(icon_button(
                        "backups-show",
                        Icon::Folder,
                        "Show the folder",
                        true,
                        t,
                        cx.listener(move |_, _, _, cx| cx.emit(BackupsEvent::Show(dir.clone()))),
                    ))
                    .when(self.clearing, |d| {
                        d.child(word_button(
                            "backups-cancel",
                            None,
                            "Cancel",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.clearing = false;
                                cx.notify();
                            }),
                        ))
                    })
                    .when(!self.all.is_empty(), |d| {
                        let n = self.all.len();
                        d.child(word_button(
                            "backups-clear",
                            Some(Icon::Trash),
                            if self.clearing {
                                format!(
                                    "Move {n} backup{} to the {}?",
                                    if n == 1 { "" } else { "s" },
                                    TRASH
                                )
                            } else {
                                "Clear…".to_string()
                            },
                            self.clearing,
                            t,
                            cx.listener(|this, _, _, cx| this.clear(cx)),
                        ))
                    })
                    .child(icon_button(
                        "backups-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(BackupsEvent::Close)),
                    )),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(t.line)
                    .child(self.filter.clone()),
            )
            .when_some(self.note.clone(), |d, (w, bad)| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_color(if bad { t.danger } else { t.ok })
                        .child(w),
                )
            })
            .child(if n == 0 {
                div()
                    .p_4()
                    .text_color(t.muted)
                    .child(if self.loading {
                        "Reading the backups…"
                    } else {
                        "No backups."
                    })
                    .into_any_element()
            } else {
                uniform_list(
                    "backups",
                    n,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        range
                            .map(|i| {
                                let b = this.shown[i].clone();
                                let place = b
                                    .note
                                    .as_ref()
                                    .map(|n| {
                                        format!(
                                            "{} {}",
                                            if n.reason == "deleted" {
                                                "Deleted from"
                                            } else {
                                                "Replaced at"
                                            },
                                            n.path
                                        ) + &if n.place == "mac" {
                                            String::new()
                                        } else {
                                            format!(" ({})", n.place)
                                        }
                                    })
                                    .unwrap_or_else(|| "Where it came from isn't known.".into());
                                let can = b.note.is_some();
                                div()
                                    .id(("backup", i))
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_3()
                                    .px_3()
                                    .h(px(44.))
                                    .border_b_1()
                                    .border_color(t.line)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(div().truncate().child(b.name.clone()))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.muted)
                                                    .truncate()
                                                    .child(SharedString::from(place)),
                                            ),
                                    )
                                    .child(div().text_xs().text_color(t.muted).child(when(b.mtime)))
                                    .child(
                                        div()
                                            .w(px(70.))
                                            .text_xs()
                                            .text_color(t.muted)
                                            .child(crate::folder::human_size(b.size)),
                                    )
                                    .child(icon_button(
                                        ("restore", i),
                                        Icon::Restore,
                                        "Restore",
                                        true,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            if can {
                                                this.restore(b.clone(), cx)
                                            }
                                        }),
                                    ))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::match_place;

    #[test]
    fn a_place_fitting_two_devices_isnt_guessed() {
        let d = |id: &str, p: &str| (id.to_string(), p.to_string());
        let devs = [
            d("1", "adb:Pixel 7"),
            d("2", "adb:Pixel 7"),
            d("3", "adb:Moto"),
        ];
        assert_eq!(match_place(&devs, "mac"), Ok(Some("mac".into())));
        assert_eq!(match_place(&devs, "adb:Moto"), Ok(Some("3".into())));
        assert_eq!(match_place(&devs, "adb:Nope"), Ok(None));
        assert!(match_place(&devs, "adb:Pixel 7").is_err());
    }
}
