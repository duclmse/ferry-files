//! Run script (the Tauri app's `src/app/scripts.rs`): the Lua scripts in the scripts folder and
//! the places added, each with Run and Try (which changes nothing and says what it would do), and
//! a script running: what it prints, how much it has changed, its questions, and Stop. Scripts
//! are ferry-core's (`scripts`); they get only the `ferry` table, so every change they make goes
//! through `Device`.

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, MONO};
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::device::Device;
use ferry_core::scripts::{self, Question, ScriptInfo, ScriptProgress, ScriptReport};
use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui::{
    div, prelude::*, px, uniform_list, Context, Entity, EventEmitter, SharedString, Subscription,
    UniformListScrollHandle, Window,
};
use std::sync::Arc;

/// The scripts found last (the scripts folder and the places added), for the menus and the
/// Developer view; found again in the background each time one of them is shown.
#[derive(Default)]
pub struct Found(pub Vec<ScriptInfo>);

impl gpui::Global for Found {}

/// The scripts found last.
pub fn found(cx: &gpui::App) -> &[ScriptInfo] {
    cx.try_global::<Found>().map_or(&[], |f| &f.0)
}

/// Finds the scripts again, away from the UI thread; what's shown of them is drawn again if
/// they changed.
pub fn find_again(cx: &mut gpui::App) {
    let p = crate::settings::prefs_ref(cx);
    let (places, folder) = (p.script_places.clone(), p.script_folder.clone());
    cx.spawn(async move |cx| {
        let list = cx
            .background_executor()
            .spawn(async move { scripts::list(&places, Some(&folder)).unwrap_or_default() })
            .await;
        let _ = cx.update(|cx| {
            let same = found(cx).len() == list.len()
                && found(cx)
                    .iter()
                    .zip(&list)
                    .all(|(a, b)| a.path == b.path && a.name == b.name);
            if !same {
                cx.set_global(Found(list));
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

pub enum ScriptsEvent {
    Close,
    /// Open this file of the computer's in the editor (a script, the guide).
    Edit(String),
    /// Files in this folder on this device may have changed: panes showing it list it again.
    Changed {
        src: String,
        dir: String,
    },
    /// The places scripts are taken from, besides the scripts folder, changed.
    Places(Vec<String>),
}

/// What the script was asked to run on.
struct Target {
    src: String,
    dev: Arc<Device>,
    dir: String,
    items: Vec<String>,
    /// The device's name, for the heading.
    label: String,
}

/// A script running, or done.
struct Running {
    name: String,
    trial: bool,
    lines: Vec<String>,
    changed: u32,
    /// Its question waiting for an answer, and the field for it.
    asking: Option<(Question, Option<Entity<TextField>>)>,
    done: Option<Result<ScriptReport, String>>,
}

enum Msg {
    Tick(ScriptProgress),
    Ask(Question),
    Done(Result<ScriptReport, String>),
}

pub struct ScriptsView {
    target: Target,
    places: Vec<String>,
    /// The scripts folder (an app path; empty: the app's own).
    folder: String,
    /// The script to run once the list is read (a script's shortcut, or one picked in a menu),
    /// and whether only to try it.
    pending: Option<(String, bool)>,
    found: Option<Result<Vec<ScriptInfo>, String>>,
    name: Entity<TextField>,
    note: Option<(String, bool)>,
    running: Option<Running>,
    scroll: UniformListScrollHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ScriptsEvent> for ScriptsView {}

impl Drop for ScriptsView {
    /// Closing the panel on a running script stops it and answers a question it's waiting on
    /// (with Cancel), as nobody is left to see or answer it.
    fn drop(&mut self) {
        if let Some(r) = self.running.as_ref().filter(|r| r.done.is_none()) {
            if let Some((q, _)) = &r.asking {
                scripts::answer(q.id, None);
            }
            scripts::stop();
        }
    }
}

impl ScriptsView {
    pub fn new(
        src: String,
        dev: Arc<Device>,
        dir: String,
        items: Vec<String>,
        pending: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let p = crate::settings::prefs(cx);
        let (places, folder) = (p.script_places, p.script_folder);
        let name = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("New script's name");
            f
        });
        let sub = cx.subscribe(&name, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Submit(_) = ev {
                this.new_script(cx)
            }
        });
        let label = dev.label();
        let mut this = ScriptsView {
            target: Target {
                src,
                dev,
                dir,
                items,
                label,
            },
            places,
            folder,
            pending,
            found: None,
            name,
            note: None,
            running: None,
            scroll: UniformListScrollHandle::new(),
            _subs: vec![sub],
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (places, folder) = (self.places.clone(), self.folder.clone());
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { scripts::list(&places, Some(&folder)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let (Some((want, trial)), Ok(list)) = (this.pending.take(), &found) {
                    match list.iter().find(|s| s.path == want) {
                        Some(s) => this.run(s.clone(), trial, cx),
                        None => {
                            this.note =
                                Some((format!("The script {want} isn't there any more."), true))
                        }
                    }
                }
                if let Ok(list) = &found {
                    cx.set_global(Found(list.clone()));
                }
                this.found = Some(found);
                cx.notify();
            });
        })
        .detach();
    }

    fn new_script(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().to_string();
        match scripts::new_script(&name, Some(&self.folder)) {
            Ok(path) => {
                self.name.update(cx, |f, cx| f.set_text("", cx));
                self.load(cx);
                cx.emit(ScriptsEvent::Edit(path));
            }
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
            }
        }
    }

    fn guide(&mut self, cx: &mut Context<Self>) {
        match scripts::guide() {
            Ok(path) => cx.emit(ScriptsEvent::Edit(path)),
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
            }
        }
    }

    /// Takes scripts from the folder shown in the pane too.
    fn add_place(&mut self, cx: &mut Context<Self>) {
        if self.target.src != "mac" {
            self.note = Some((
                "Scripts are taken from folders on this computer: open one in the pane first."
                    .into(),
                true,
            ));
            cx.notify();
            return;
        }
        if !self.places.contains(&self.target.dir) {
            self.places.push(self.target.dir.clone());
            cx.emit(ScriptsEvent::Places(self.places.clone()));
            self.load(cx);
        }
    }

    fn remove_place(&mut self, p: &str, cx: &mut Context<Self>) {
        self.places.retain(|x| x != p);
        cx.emit(ScriptsEvent::Places(self.places.clone()));
        self.load(cx);
    }

    fn run(&mut self, s: ScriptInfo, trial: bool, cx: &mut Context<Self>) {
        if self.running.as_ref().is_some_and(|r| r.done.is_none()) {
            return;
        }
        self.running = Some(Running {
            name: s.name.clone(),
            trial,
            lines: vec![],
            changed: 0,
            asking: None,
            done: None,
        });
        let (tx, mut rx) = unbounded::<Msg>();
        let (dev, dir, items) = (
            self.target.dev.clone(),
            self.target.dir.clone(),
            self.target.items.clone(),
        );
        let (t1, t2) = (tx.clone(), tx.clone());
        cx.background_executor()
            .spawn(async move {
                let ask = scripts::asker(move |q| {
                    let _ = t1.unbounded_send(Msg::Ask(q));
                });
                let tick = move |p: ScriptProgress| {
                    let _ = t2.unbounded_send(Msg::Tick(p));
                };
                let r = scripts::run_file(dev, &dir, &items, &s.path, trial, &tick, ask);
                let _ = tx.unbounded_send(Msg::Done(r));
            })
            .detach();
        cx.spawn(async move |this, cx| {
            while let Some(m) = rx.next().await {
                let ended = matches!(m, Msg::Done(_));
                let _ = this.update(cx, |this, cx| this.got(m, cx));
                if ended {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn got(&mut self, m: Msg, cx: &mut Context<Self>) {
        let Some(r) = self.running.as_mut() else {
            return;
        };
        match m {
            Msg::Tick(p) => {
                r.lines.extend(p.lines);
                r.changed = p.changed;
            }
            Msg::Ask(q) => {
                let field = (!q.confirm).then(|| {
                    let start = q.default.clone().unwrap_or_default();
                    let f = cx.new(|cx| TextField::new(&start, 0..start.len(), cx));
                    let id = q.id;
                    self._subs.push(cx.subscribe(
                        &f,
                        move |this, f, ev: &FieldEvent, cx| match ev {
                            FieldEvent::Submit(_) => {
                                let a = f.read(cx).text().to_string();
                                this.answer(id, Some(a), cx)
                            }
                            FieldEvent::Cancel => this.answer(id, None, cx),
                            FieldEvent::Changed(_) => {}
                        },
                    ));
                    f
                });
                r.asking = Some((q, field));
            }
            Msg::Done(d) => {
                if let Ok(rep) = &d {
                    // The whole output, as it ended.
                    r.lines = rep.output.clone();
                    r.changed = rep.changed;
                    if rep.changed > 0 {
                        cx.emit(ScriptsEvent::Changed {
                            src: self.target.src.clone(),
                            dir: self.target.dir.clone(),
                        });
                    }
                }
                r.asking = None;
                r.done = Some(d);
            }
        }
        let n = r.lines.len();
        if n > 0 {
            self.scroll.scroll_to_item(n - 1, gpui::ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn answer(&mut self, id: u32, a: Option<String>, cx: &mut Context<Self>) {
        scripts::answer(id, a);
        if let Some(r) = self.running.as_mut() {
            r.asking = None;
        }
        cx.notify();
    }

    fn list(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let found = match &self.found {
            None => {
                return div()
                    .text_color(t.muted)
                    .child("Looking for scripts…")
                    .into_any_element()
            }
            Some(Err(e)) => {
                return div()
                    .text_color(t.danger)
                    .child(e.clone())
                    .into_any_element()
            }
            Some(Ok(v)) => v.clone(),
        };
        let n = self.target.items.len();
        let on = if n == 0 {
            format!(
                "Runs on {} ({}); no items picked.",
                self.target.dir, self.target.label
            )
        } else {
            format!(
                "Runs on the {n} item{} picked in {} ({}).",
                if n == 1 { "" } else { "s" },
                self.target.dir,
                self.target.label
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_color(t.muted).child(on))
            .when(found.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(t.muted)
                        .child("No scripts yet: make one below."),
                )
            })
            .children(found.into_iter().enumerate().map(|(i, s)| {
                let (s1, s2, s3) = (s.clone(), s.clone(), s.path.clone());
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(s.name.clone())
                            .child(div().text_xs().text_color(t.muted).truncate().child(
                                if s.about.is_empty() {
                                    s.path.clone()
                                } else {
                                    s.about.clone()
                                },
                            )),
                    )
                    .child(icon_button(
                        ("script-edit", i),
                        Icon::Edit,
                        "Edit the script",
                        true,
                        t,
                        cx.listener(move |_, _, _, cx| cx.emit(ScriptsEvent::Edit(s3.clone()))),
                    ))
                    .child(icon_button(
                        ("script-try", i),
                        Icon::Eye,
                        "Try it: show what it would do, changing nothing",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.run(s1.clone(), true, cx)),
                    ))
                    .child(icon_button(
                        ("script-run", i),
                        Icon::Play,
                        "Run",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.run(s2.clone(), false, cx)),
                    ))
            }))
            .into_any_element()
    }

    fn run_view(&self, r: &Running, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let state = match &r.done {
            None => format!(
                "{} {}… {} changed so far.",
                if r.trial { "Trying" } else { "Running" },
                r.name,
                r.changed
            ),
            Some(Ok(rep)) => match &rep.error {
                None if r.trial => format!("Tried {}: nothing was changed.", r.name),
                None if rep.changed == 0 => format!("{} finished: nothing was changed.", r.name),
                None => format!(
                    "{} finished: {} changed. What it replaced or deleted is in Backups.",
                    r.name, rep.changed
                ),
                Some(e) => format!("{} stopped: {e} ({} changed)", r.name, rep.changed),
            },
            Some(Err(e)) => e.clone(),
        };
        let bad = matches!(
            &r.done,
            Some(Err(_)) | Some(Ok(ScriptReport { error: Some(_), .. }))
        );
        let lines = r.lines.clone();
        let n = lines.len();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_color(if bad { t.danger } else { t.text })
                            .child(state),
                    )
                    .when(r.done.is_none(), |d| {
                        d.child(icon_button(
                            "script-stop",
                            Icon::Stop,
                            "Stop",
                            true,
                            t,
                            cx.listener(|_, _, _, _| scripts::stop()),
                        ))
                    })
                    .when(r.done.is_some(), |d| {
                        d.child(icon_button(
                            "script-back",
                            Icon::Back,
                            "Back to the scripts",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.running = None;
                                cx.notify();
                            }),
                        ))
                    }),
            )
            .when_some(r.asking.as_ref(), |d, (q, field)| {
                let id = q.id;
                let mut row = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .border_1()
                    .border_color(t.accent)
                    .rounded(crate::theme::size::r6())
                    .child(q.text.clone());
                let buttons = div().flex().flex_row().gap_2();
                row = match field {
                    Some(f) => {
                        let f2 = f.clone();
                        row.child(f.clone()).child(
                            buttons
                                .child(word_button(
                                    "ask-ok",
                                    None,
                                    "OK",
                                    true,
                                    t,
                                    cx.listener(move |this, _, _, cx| {
                                        let a = f2.read(cx).text().to_string();
                                        this.answer(id, Some(a), cx)
                                    }),
                                ))
                                .child(word_button(
                                    "ask-cancel",
                                    None,
                                    "Cancel",
                                    false,
                                    t,
                                    cx.listener(move |this, _, _, cx| this.answer(id, None, cx)),
                                )),
                        )
                    }
                    None => row.child(
                        buttons
                            .child(word_button(
                                "ask-yes",
                                None,
                                "Yes",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| {
                                    this.answer(id, Some("yes".into()), cx)
                                }),
                            ))
                            .child(word_button(
                                "ask-no",
                                None,
                                "No",
                                false,
                                t,
                                cx.listener(move |this, _, _, cx| this.answer(id, None, cx)),
                            )),
                    ),
                };
                d.child(row)
            })
            .child(crate::scrollbar::uniform(
                uniform_list("script-out", n, move |range, _, _| {
                    range
                        .map(|i| {
                            // The font is on each row: `uniform_list` lays its rows out
                            // without its own text style.
                            div()
                                .h(px(20.))
                                .whitespace_nowrap()
                                .font_family(MONO)
                                .text_sm()
                                .child(SharedString::from(lines[i].clone()))
                        })
                        .collect::<Vec<_>>()
                })
                .track_scroll(self.scroll.clone())
                .flex_1()
                .p_2()
                .bg(t.hover)
                .rounded(crate::theme::size::r8()),
                Some(&self.scroll),
            ))
            .into_any_element()
    }
}

impl Render for ScriptsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let body: gpui::AnyElement = match &self.running {
            Some(r) => self.run_view(r, cx),
            None => div()
                .id("scripts-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.list(cx))
                .child(div().pt_2().child("New script"))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().flex().flex_col().child(self.name.clone()))
                        .child(icon_button(
                            "script-new",
                            Icon::Plus,
                            "New script",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.new_script(cx)),
                        )),
                )
                .child(div().pt_2().child("Also take scripts from"))
                .children(self.places.iter().enumerate().map(|(i, p)| {
                    let gone = p.clone();
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().truncate().child(p.clone()))
                        .child(icon_button(
                            ("place-remove", i),
                            Icon::Close,
                            "Don't take scripts from here",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.remove_place(&gone, cx)),
                        ))
                }))
                .child(div().flex().flex_row().gap_2().child(icon_button(
                    "place-add",
                    Icon::FolderPlus,
                    "Add the pane's folder",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.add_place(cx)),
                )))
                .when_some(self.note.clone(), |d, (w, bad)| {
                    d.child(
                        div()
                            .text_color(if bad { t.danger } else { t.muted })
                            .child(w),
                    )
                })
                .scrollbars()
                .into_any_element(),
        };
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
                    .child(icon(Icon::FileText, t.muted))
                    .child(div().text_base().child("Run script"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child("Lua scripts; each change is checked and backed up."),
                    )
                    .child(div().flex_1())
                    .child(icon_button(
                        "scripts-guide",
                        Icon::FileText,
                        "Scripting guide",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.guide(cx)),
                    ))
                    .child(icon_button(
                        "scripts-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            if this.running.as_ref().is_some_and(|r| r.done.is_none()) {
                                scripts::stop();
                            }
                            cx.emit(ScriptsEvent::Close)
                        }),
                    )),
            )
            .child(div().flex_1().min_h_0().p_4().flex().flex_col().child(body))
    }
}
