//! A patch file and the folder it applies to (`ferry_core::diff::apply`): its own folder, or the
//! nearest above where its files are, or one picked. Each file is checked against it (it can be
//! put in, it's in already, or it doesn't match), shown whole rather than by its hunks, opened,
//! and the patch is put in or taken out after asking, every file replaced or deleted keeping a
//! backup.

use super::*;
use ferry_core::device::Device;
use ferry_core::diff::apply::{self, State};
use std::sync::Arc;

pub(super) struct Source {
    dev: Arc<Device>,
    pub dir: String,
    patch: Arc<Patch>,
    /// Changes can be made there (not inside an archive).
    writable: bool,
    /// The folder is on the computer: another can be picked.
    local: bool,
    /// Each file's state, once checked.
    pub states: Option<Vec<State>>,
    /// The files whole, once checked; shown with `whole_on`.
    whole: Option<Rc<DiffDoc>>,
    pub whole_on: bool,
    /// Checking or changing the files now.
    busy: bool,
    /// What was done last, or what went wrong (true).
    said: Option<(String, bool)>,
    /// Counts checks, so an older answer is dropped.
    asked: u64,
}

impl Source {
    /// The path the file `f` can be opened at, when it's there.
    pub(super) fn path_of(&self, f: usize) -> Option<String> {
        let file = self.patch.files.get(f)?;
        let state = self.states.as_ref()?.get(f)?;
        match (state, &file.status) {
            (State::Applies, Status::Added) | (State::Applied, Status::Deleted) => None,
            (State::Applies, _) => Some(apply::old_path(&self.dir, file)),
            (State::Applied, _) => Some(ferry_core::device::join(&self.dir, &file.name)),
            (State::Conflicts(_), _) => None,
        }
    }
}

/// A file's state as a mark, its colour and words.
pub(super) fn state_mark(s: &State, t: Theme) -> (&'static str, gpui::Rgba, String) {
    match s {
        State::Applies => ("○", t.muted, "Can be applied".into()),
        State::Applied => ("✓", t.ok, "Applied already".into()),
        State::Conflicts(why) => ("✕", t.danger, why.clone()),
    }
}

impl DiffView {
    /// The patch was read from a file in folder `dir` on `dev`: its files are checked there.
    pub fn attach(
        &mut self,
        dev: Arc<Device>,
        dir: String,
        patch: Patch,
        local: bool,
        cx: &mut Context<Self>,
    ) {
        let writable = !ferry_core::inside::is_inside(&dir);
        self.source = Some(Source {
            dev,
            dir,
            patch: Arc::new(patch),
            writable,
            local,
            states: None,
            whole: None,
            whole_on: false,
            busy: false,
            said: None,
            asked: 0,
        });
        self.check(true, cx);
    }

    /// Checks the files against the folder (`look`: finds the folder first), and makes them
    /// whole.
    fn check(&mut self, look: bool, cx: &mut Context<Self>) {
        let Some(s) = self.source.as_mut() else {
            return;
        };
        s.asked += 1;
        s.busy = true;
        let (asked, dev, dir, patch) = (s.asked, s.dev.clone(), s.dir.clone(), s.patch.clone());
        let intro = self.hunks.intro.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (dir, states, whole) = cx
                .background_executor()
                .spawn(async move {
                    let dir = if look {
                        apply::folder_for(&dev, &dir, &patch)
                    } else {
                        dir
                    };
                    let checked = apply::check(&dev, &dir, &patch);
                    let files = patch
                        .files
                        .iter()
                        .zip(&checked)
                        .map(|(f, c)| match &c.whole {
                            Some((before, after)) => {
                                let d = ferry_core::diff::lines_with(before, after, usize::MAX);
                                DocFile::of(
                                    f.name.clone(),
                                    f.status.clone(),
                                    d.rows,
                                    d.added,
                                    d.gone,
                                )
                            }
                            None => DocFile::of(
                                f.name.clone(),
                                f.status.clone(),
                                f.rows.clone(),
                                f.added,
                                f.gone,
                            ),
                        })
                        .collect();
                    let states: Vec<State> = checked.into_iter().map(|c| c.state).collect();
                    (dir, states, DiffDoc::of_files(intro, files, true))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(s) = this.source.as_mut().filter(|s| s.asked == asked) else {
                    return;
                };
                s.dir = dir;
                s.states = Some(states);
                s.whole = Some(Rc::new(whole));
                s.busy = false;
                if s.whole_on {
                    this.show_doc(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows the files whole, or by their hunks.
    fn set_whole(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(s) = self.source.as_mut() {
            s.whole_on = on;
        }
        self.show_doc(cx);
    }

    /// Shows the whole files or the hunks, as picked, keeping the file at the top in view.
    fn show_doc(&mut self, cx: &mut Context<Self>) {
        let whole = self
            .source
            .as_ref()
            .filter(|s| s.whole_on)
            .and_then(|s| s.whole.clone());
        let doc = whole.unwrap_or_else(|| self.hunks.clone());
        if Rc::ptr_eq(&doc, &self.doc) {
            return;
        }
        let file = self.file_at(self.top());
        self.doc = doc;
        self.lay_out();
        if let Some(&h) = file.and_then(|f| self.heads.get(f)) {
            self.scroll.scroll_to_item(h, ScrollStrategy::Top);
        }
        if let Some(q) = self.find.query.clone() {
            self.search(q, cx);
        }
        cx.notify();
    }

    /// Picks another folder on the computer to check the patch against.
    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let picked = crate::browse::paths(
            cx,
            gpui::PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Check against this folder".into()),
            },
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dirs))) = picked.await else {
                return;
            };
            let Some(dir) = dirs.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(s) = this.source.as_mut() {
                    s.dir = ferry_core::platform::app_path(&dir);
                    s.said = None;
                }
                this.check(false, cx);
            });
        })
        .detach();
    }

    /// Asks, then puts the patch in (`reverse`: takes it out).
    fn ask_put(&mut self, reverse: bool, cx: &mut Context<Self>) {
        let Some(s) = self.source.as_ref() else {
            return;
        };
        let n = s.patch.files.len();
        let files = if n == 1 {
            format!("“{}”", s.patch.files[0].name)
        } else {
            format!("{n} files")
        };
        let (title, yes) = if reverse {
            ("Take this patch out?", "Take out")
        } else {
            ("Apply this patch?", "Apply")
        };
        let body = format!(
            "This changes {files} in {}. Each file replaced or deleted keeps a backup (Backups \
             in the sidebar).",
            s.dir
        );
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(title, body, yes, move |_, cx| {
            let _ = me.update(cx, |this, cx| this.put(reverse, cx));
        })
        .icon(Icon::Replace)
        .show(cx);
    }

    fn put(&mut self, reverse: bool, cx: &mut Context<Self>) {
        let Some(s) = self.source.as_mut() else {
            return;
        };
        s.busy = true;
        s.said = None;
        let (dev, dir, patch) = (s.dev.clone(), s.dir.clone(), s.patch.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { apply::put(&dev, &dir, &patch, reverse) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(s) = this.source.as_mut() {
                    s.said = Some(match done {
                        Ok(done) => {
                            let what = if reverse { "Taken out" } else { "Applied" };
                            let n = done.len();
                            (
                                format!("{what}: {n} file{}.", if n == 1 { "" } else { "s" }),
                                false,
                            )
                        }
                        Err(why) => (why, true),
                    });
                }
                cx.emit(DiffEvent::Changed);
                this.check(false, cx);
            });
        })
        .detach();
    }

    /// The bar about the folder the patch applies to.
    pub(super) fn source_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let s = self.source.as_ref()?;
        let t = theme(cx);
        let count = |want: fn(&State) -> bool| {
            s.states
                .as_ref()
                .map_or(0, |v| v.iter().filter(|x| want(x)).count())
        };
        let (applies, applied, bad) = (
            count(|x| *x == State::Applies),
            count(|x| *x == State::Applied),
            count(|x| matches!(x, State::Conflicts(_))),
        );
        let n = s.patch.files.len();
        let summary = match (&s.said, s.busy, &s.states) {
            (Some((w, _)), false, _) => w.clone(),
            (_, true, _) => "Checking the folder…".into(),
            (_, _, None) => String::new(),
            _ if applied == n => "Applied already.".into(),
            _ if applies == n => "Can be applied.".into(),
            _ => {
                let mut parts = vec![];
                if applies > 0 {
                    parts.push(format!("{applies} can be applied"));
                }
                if applied > 0 {
                    parts.push(format!("{applied} applied already"));
                }
                if bad > 0 {
                    parts.push(format!("{bad} don't match"));
                }
                parts.join(", ")
            }
        };
        let said_bad = s.said.as_ref().is_some_and(|x| x.1) && !s.busy;
        let ready = !s.busy && s.writable && s.states.is_some();
        let whole_on = s.whole_on;
        let folder = ferry_core::device::basename(&s.dir).to_string();
        let local = s.local;
        let tip: SharedString = if local {
            format!("{}\nClick to check against another folder", s.dir).into()
        } else {
            s.dir.clone().into()
        };
        // The file at the top of the changes, for the file chooser.
        let files = &self.doc.files;
        let now = self.file_at(self.top()).unwrap_or(0);
        let now_name = files
            .get(now)
            .map(|f| f.name.rsplit('/').next().unwrap_or(&f.name).to_string())
            .unwrap_or_default();
        let many = files.len() > 1;
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .h(px(32.))
                .border_b_1()
                .border_color(t.line)
                .text_xs()
                // The folder the patch applies to; on the computer, a click picks another.
                .child(
                    div()
                        .id("diff-folder")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .h(px(24.))
                        .rounded(crate::theme::size::r6())
                        .max_w(px(240.))
                        .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                        .when(local, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(t.hover_strong))
                                .on_click(cx.listener(|this, _, _, cx| this.pick_folder(cx)))
                        })
                        .child(icon(Icon::Folder, t.muted))
                        .child(div().min_w_0().truncate().child(folder)),
                )
                // The file chooser: the file at the top now, a click lists them all to go to.
                .when(many, |d| {
                    d.child(div().text_color(t.subtle).child("/")).child(
                        div()
                            .id("diff-file-chooser")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_1()
                            .h(px(24.))
                            .rounded(crate::theme::size::r6())
                            .max_w(px(240.))
                            .cursor_pointer()
                            .hover(|s| s.bg(t.hover_strong))
                            .tooltip(|_, cx| crate::widgets::Tip::view("Go to a file".into(), cx))
                            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                                this.file_menu = Some(ev.position());
                                cx.notify();
                            }))
                            .child(icon(Icon::ChevDown, t.muted))
                            .child(div().min_w_0().truncate().child(now_name)),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .pl_2()
                        .text_color(if said_bad { t.danger } else { t.muted })
                        .child(summary),
                )
                .child(crate::widgets::word_toggle(
                    "diff-whole",
                    "Whole files",
                    whole_on,
                    t,
                    cx.listener(move |this, _, _, cx| this.set_whole(!whole_on, cx)),
                ))
                .when(ready && applies == n, |d| {
                    d.child(crate::widgets::word_button(
                        "diff-apply",
                        Some(Icon::Check),
                        "Apply…",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.ask_put(false, cx)),
                    ))
                })
                .when(ready && applied == n, |d| {
                    d.child(crate::widgets::word_button(
                        "diff-take-out",
                        Some(Icon::Restore),
                        "Take out…",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.ask_put(true, cx)),
                    ))
                }),
        )
    }
}
