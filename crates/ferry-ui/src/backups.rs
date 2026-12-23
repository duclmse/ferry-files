//! Settings > Backups: every file backed up before it was replaced or
//! deleted, newest first, where it came from, and Restore, which puts it back where it was
//! (replacing what's there now, which is backed up in turn), through ferry-core's `safety`.

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon_button, word_button};
use ferry_core::device::BackupNote;
use ferry_core::safety::{self, Backup};
use ferry_core::state::AppState;
use gpui::{
    Context, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*, px,
    uniform_list,
};
use std::sync::Arc;

/// The id of the one device a backup came from; "pc" is always there. `devs` is (id, place,
/// ident). A note with the device's `ident` (its serial number, a server's address) finds that
/// device alone; an older one, with only the place, the one device of that place.
fn match_place(
    devs: &[(String, String, Option<String>)],
    place: &str,
    ident: Option<&str>,
) -> Result<Option<String>, String> {
    if place == "pc" {
        return Ok(Some("pc".into()));
    }
    let kind = |p: &str| p.split(':').next().unwrap_or("").to_string();
    if let Some(ident) = ident {
        return Ok(devs
            .iter()
            .find(|(_, p, i)| {
                // By its serial number, whatever it's called now.
                let same = match kind(place) {
                    k if ferry_core::device::lasting(&k, ident) => kind(p) == k,
                    _ => p == place,
                };
                same && i.as_deref() == Some(ident)
            })
            .map(|(id, ..)| id.clone()));
    }
    let mut found = devs.iter().filter(|(_, p, _)| p == place);
    match (found.next(), found.next()) {
        (None, _) => Ok(None),
        (Some((id, ..)), None) => Ok(Some(id.clone())),
        _ => Err(format!(
            "More than one connected device is called {place}, so it can't tell which this came from. Disconnect the others, then restore it."
        )),
    }
}

pub enum BackupsEvent {
    /// Show this folder of the computer's (Ferry's own, which holds the backups) in a pane.
    Show(String),
    /// A backup went back to this folder on `src`: panes showing it list it again.
    Restored { src: String, dir: String },
}

pub struct BackupsView {
    st: Arc<AppState>,
    all: Vec<Backup>,
    shown: Vec<Backup>,
    filter: Entity<TextField>,
    note: Option<(String, bool)>,
    /// Hands the note to the window's notifications as it's drawn (`told.rs`).
    teller: crate::told::Teller,
    loading: bool,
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
            teller: Default::default(),
            loading: true,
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

    /// The connected device a backup came from, by its place ("pc", "adb:Pixel 7") and, noted
    /// since, which device that was. Err when an older note's place fits two connected devices
    /// (two phones of one model can't be told apart by it): it isn't guessed.
    fn source_of(&self, note: &BackupNote) -> Result<Option<String>, String> {
        let devs: Vec<(String, String, Option<String>)> = self
            .st
            .devs()
            .iter()
            .map(|(id, c)| {
                (
                    id.clone(),
                    format!("{}:{}", c.dev.kind(), c.dev.label()),
                    c.dev.ident().map(String::from),
                )
            })
            .collect();
        match_place(&devs, &note.place, note.ident.as_deref())
    }

    fn restore(&mut self, b: Backup, cx: &mut Context<Self>) {
        let Some(note) = b.note.clone() else {
            return;
        };
        let src = match self.source_of(&note) {
            Ok(Some(src)) => src,
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
                return;
            }
            Ok(None) => {
                self.note = Some((
                    format!(
                        "It came from {}, which isn't connected. Connect it, then restore it, or Restore to… a folder of the computer's.",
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
        let (file, path, mac) = (b.file.clone(), note.path.clone(), src == "pc");
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let (f, p) = (file.clone(), path.clone());
            let done = cx
                .background_executor()
                .spawn(async move { safety::restore(&dev, mac, &f, &p, &st.dbs) })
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

    /// Restore to…: the backup goes into a folder picked on the computer, as a new file under
    /// its name (or "name (restored).ext" when that's taken), for one whose folder is gone or
    /// whose device isn't connected.
    fn restore_to(&mut self, b: Backup, cx: &mut Context<Self>) {
        let picked = crate::browse::paths(
            cx,
            gpui::PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Restore here".into()),
            },
        );
        let mac = self.st.pc.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dirs))) = picked.await else {
                return;
            };
            let Some(dir) = dirs.into_iter().next() else {
                return;
            };
            let dir = ferry_core::platform::app_path(&dir);
            let _ = this.update(cx, |this, cx| {
                this.note = Some((format!("Restoring {}…", b.name), false));
                cx.notify();
            });
            let (file, name, to) = (b.file.clone(), b.name.clone(), dir.clone());
            let done = cx
                .background_executor()
                .spawn(async move { safety::restore_to(&mac, &file, &to, &name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(path) => {
                        this.note = Some((
                            format!(
                                "Restored {} to {}.",
                                b.name,
                                ferry_core::platform::shown_on("pc", &path)
                            ),
                            false,
                        ));
                        cx.emit(BackupsEvent::Restored {
                            src: "pc".into(),
                            dir,
                        });
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        let n = self.all.len();
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            format!(
                "Move {n} backup{} to the {TRASH}?",
                if n == 1 { "" } else { "s" }
            ),
            format!("They can be got back from the {TRASH}."),
            format!("Move to the {TRASH}"),
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.clear_now(cx));
            },
        )
        .icon(Icon::Trash)
        .show(cx);
    }

    fn clear_now(&mut self, cx: &mut Context<Self>) {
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
        let (id, place) = (cx.entity_id(), "Backups".to_string());
        self.teller.hand_on(id, &mut self.note, &place, cx);
        let t = theme(cx);
        let n = self.shown.len();
        let total: u64 = self.all.iter().map(|b| b.size).sum();
        // Ferry's own folder, where backups/ sits beside its history, scripts and settings.
        let backups = ferry_core::device::backup_dir();
        let dir = ferry_core::platform::app_path(backups.parent().unwrap_or(&backups));
        div()
            .size_full()
            .flex()
            .flex_col()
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
                    .child(div().text_xs().text_color(t.muted).child(format!(
                        "{} files, {}, made before a file was replaced or deleted",
                        self.all.len(),
                        crate::folder::human_size(total)
                    )))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("backups-show-tip")
                            .tooltip(|_, cx| {
                                crate::widgets::Tip::view(
                                    "Show Ferry's folder (backups are in it)".into(),
                                    cx,
                                )
                            })
                            .child(word_button(
                                "backups-show",
                                Some(Icon::Folder),
                                "Open",
                                false,
                                t,
                                cx.listener(move |_, _, _, cx| {
                                    cx.emit(BackupsEvent::Show(dir.clone()))
                                }),
                            )),
                    )
                    .when(!self.all.is_empty(), |d| {
                        d.child(word_button(
                            "backups-clear",
                            Some(Icon::Trash),
                            "Clear",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| this.clear(cx)),
                        ))
                    }),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(t.line)
                    .child(self.filter.clone()),
            )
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
                                            ferry_core::platform::shown_on(&n.place, &n.path)
                                        ) + &if n.place == "pc" {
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
                                    .hover(|s| s.bg(t.hover))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_3()
                                    .px_3()
                                    .h(px(60.))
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
                                                    .child(format!(
                                                        "{}, backed up {}",
                                                        crate::folder::human_size(b.size),
                                                        when(b.mtime)
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.muted)
                                                    .truncate()
                                                    .child(SharedString::from(place)),
                                            ),
                                    )
                                    .child(icon_button(
                                        ("restore-to", i),
                                        Icon::RestoreHere,
                                        "Restore to…",
                                        true,
                                        t,
                                        cx.listener({
                                            let b = b.clone();
                                            move |this, _, _, cx| this.restore_to(b.clone(), cx)
                                        }),
                                    ))
                                    .child(icon_button(
                                        ("restore", i),
                                        Icon::Restore,
                                        if can {
                                            "Restore where it was"
                                        } else {
                                            "Where it came from isn't known: Restore to… a folder"
                                        },
                                        can,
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
                .scrollbars()
                .into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::match_place;

    #[test]
    fn a_place_fitting_two_devices_isnt_guessed() {
        let d = |id: &str, p: &str, i: &str| (id.to_string(), p.to_string(), Some(i.to_string()));
        let devs = [
            d("1", "adb:Pixel 7", "AAA"),
            d("2", "adb:Pixel 7", "BBB"),
            d("3", "adb:Moto", "CCC"),
        ];
        assert_eq!(match_place(&devs, "pc", None), Ok(Some("pc".into())));
        assert_eq!(match_place(&devs, "adb:Moto", None), Ok(Some("3".into())));
        assert_eq!(match_place(&devs, "adb:Nope", None), Ok(None));
        assert!(match_place(&devs, "adb:Pixel 7", None).is_err());
        // Noted with which phone it was: that one, or none when it isn't connected.
        assert_eq!(
            match_place(&devs, "adb:Pixel 7", Some("BBB")),
            Ok(Some("2".into()))
        );
        assert_eq!(match_place(&devs, "adb:Pixel 7", Some("ZZZ")), Ok(None));
        // Renamed since: still that phone. Connected another way, its paths are others.
        assert_eq!(
            match_place(&devs, "adb:Old name", Some("BBB")),
            Ok(Some("2".into()))
        );
        assert_eq!(match_place(&devs, "mtp:Pixel 7", Some("BBB")), Ok(None));
    }
}
