//! A script running, or done, in a sheet at the bottom of a pane as the terminal is: what it has
//! printed (to select and copy), how much it has changed, its questions, and Stop. Scripts are
//! ferry-core's (`scripts`); they get only the `ferry` table, so every change they make goes
//! through `Device`.

use crate::editor::Editor;
use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::scripts::{self, Question, ScriptProgress, ScriptReport};
use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui::{
    div, prelude::*, px, Context, Entity, EventEmitter, SharedString, Subscription, Window,
};

/// What a script runs on, and the device's id for the panes.
#[derive(Clone)]
pub struct RunOn {
    pub src: String,
    pub on: scripts::On,
}

pub enum ScriptRunEvent {
    /// Closed: the sheet goes.
    Close,
    /// Files in this folder on this device may have changed: panes showing it list it again.
    Changed { src: String, dir: String },
    /// It listed these, to show in a tab of their own.
    Show {
        src: String,
        dir: String,
        list: scripts::Shown,
    },
}

enum Msg {
    Tick(ScriptProgress),
    Ask(Question),
    Done(Result<ScriptReport, String>),
}

pub struct ScriptRun {
    on: RunOn,
    path: String,
    /// The scripts folder it was found in, where `require` looks for modules up to.
    root: Option<String>,
    name: String,
    trial: bool,
    changed: u32,
    /// Its question waiting for an answer, and the field for it.
    asking: Option<(Question, Option<Entity<TextField>>)>,
    done: Option<Result<ScriptReport, String>>,
    /// What it printed, to read, select and copy.
    log: Entity<Editor>,
    /// The lines in the log so far.
    shown: usize,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ScriptRunEvent> for ScriptRun {}

impl Drop for ScriptRun {
    /// Closing it while it runs stops it and answers a question it's waiting on (with
    /// Cancel), as nobody is left to see or answer it.
    fn drop(&mut self) {
        if self.done.is_none() {
            if let Some((q, _)) = &self.asking {
                scripts::answer(q.id, None);
            }
            scripts::stop();
        }
    }
}

/// A script's name, from its file's: without the folder and the `.lua`.
fn script_name(path: &str) -> String {
    let file = ferry_core::device::basename(path);
    file.strip_suffix(".lua").unwrap_or(file).to_string()
}

impl ScriptRun {
    /// Runs the script `path` on `on` (with `trial`, only saying what it would do).
    pub fn start(on: RunOn, path: String, trial: bool, cx: &mut Context<Self>) -> Self {
        let log = cx.new(Editor::log_box);
        let root = crate::scripts::found(cx)
            .iter()
            .find(|s| s.path == path)
            .map(|s| s.root.clone());
        let mut this = ScriptRun {
            on,
            root,
            name: script_name(&path),
            path,
            trial,
            changed: 0,
            asking: None,
            done: None,
            log,
            shown: 0,
            _subs: vec![],
        };
        this.run(cx);
        this
    }

    /// Whether it's still running.
    pub fn running(&self) -> bool {
        self.done.is_none()
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        self.changed = 0;
        self.asking = None;
        self.done = None;
        self.shown = 0;
        self.log.update(cx, |l, cx| l.set_lines(&[], cx));
        let (tx, mut rx) = unbounded::<Msg>();
        let (on, path, root, trial) = (
            self.on.on.clone(),
            self.path.clone(),
            self.root.clone(),
            self.trial,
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
                let r = scripts::run_file(&on, &path, root.as_deref(), trial, &tick, ask);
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
        match m {
            Msg::Tick(p) => {
                self.shown += p.lines.len();
                self.log.update(cx, |l, cx| l.append_lines(&p.lines, cx));
                self.changed = p.changed;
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
                self.asking = Some((q, field));
            }
            Msg::Done(d) => {
                if let Ok(rep) = &d {
                    // What it printed that the ticks didn't bring, as it ended.
                    let rest = rep.output.get(self.shown..).unwrap_or_default().to_vec();
                    self.shown = rep.output.len();
                    self.log.update(cx, |l, cx| l.append_lines(&rest, cx));
                    self.changed = rep.changed;
                    if rep.changed > 0 {
                        cx.emit(ScriptRunEvent::Changed {
                            src: self.on.src.clone(),
                            dir: self.on.on.dir.clone(),
                        });
                    }
                    for list in &rep.shows {
                        cx.emit(ScriptRunEvent::Show {
                            src: self.on.src.clone(),
                            dir: self.on.on.dir.clone(),
                            list: list.clone(),
                        });
                    }
                }
                self.asking = None;
                self.done = Some(d);
            }
        }
        cx.notify();
    }

    fn answer(&mut self, id: u32, a: Option<String>, cx: &mut Context<Self>) {
        scripts::answer(id, a);
        self.asking = None;
        cx.notify();
    }

    /// Where it stands, in words, and whether that's an error.
    fn state(&self) -> (String, bool) {
        let words = match &self.done {
            None => format!(
                "{} {}… {} changed so far.",
                if self.trial { "Trying" } else { "Running" },
                self.name,
                self.changed
            ),
            Some(Ok(rep)) => match &rep.error {
                None if self.trial => format!("Tried {}: nothing was changed.", self.name),
                None if rep.changed == 0 => {
                    format!("{} finished: nothing was changed.", self.name)
                }
                None => format!(
                    "{} finished: {} changed. What it replaced or deleted is in Backups.",
                    self.name, rep.changed
                ),
                Some(e) => format!("{} stopped: {e} ({} changed)", self.name, rep.changed),
            },
            Some(Err(e)) => e.clone(),
        };
        let bad = matches!(
            &self.done,
            Some(Err(_)) | Some(Ok(ScriptReport { error: Some(_), .. }))
        );
        (words, bad)
    }

    fn question(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let (q, field) = self.asking.as_ref()?;
        let id = q.id;
        let buttons = div().flex().flex_row().gap_2();
        let row = div()
            .flex()
            .flex_col()
            .gap_1()
            .mx_2()
            .mb_1()
            .p_2()
            .border_1()
            .border_color(t.accent)
            .rounded(crate::theme::size::r6())
            .child(q.text.clone());
        Some(
            match field {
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
            }
            .into_any_element(),
        )
    }
}

impl Render for ScriptRun {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (state, bad) = self.state();
        let tip: SharedString = self.path.clone().into();
        let running = self.running();
        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(crate::theme::size::r12())
            .border_1()
            .border_color(t.line)
            .overflow_hidden()
            .bg(t.bg)
            .child(
                div()
                    .id("script-run-head")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(28.))
                    .child(icon(Icon::FileText, t.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(if bad { t.danger } else { t.muted })
                            .child(state),
                    )
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                    .child(icon_button(
                        "script-copy",
                        Icon::Copy,
                        "Copy all of the log",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            let text = this.log.read(cx).all_text();
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        }),
                    ))
                    .map(|d| {
                        if running {
                            d.child(icon_button(
                                "script-stop",
                                Icon::Stop,
                                "Stop",
                                true,
                                t,
                                cx.listener(|_, _, _, _| scripts::stop()),
                            ))
                        } else {
                            d.child(icon_button(
                                "script-again",
                                Icon::Refresh,
                                if self.trial {
                                    "Try it again"
                                } else {
                                    "Run it again"
                                },
                                true,
                                t,
                                cx.listener(|this, _, _, cx| this.run(cx)),
                            ))
                        }
                    })
                    .child(icon_button(
                        "script-close",
                        Icon::Close,
                        if running {
                            "Stop it and close"
                        } else {
                            "Close"
                        },
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(ScriptRunEvent::Close)),
                    )),
            )
            .children(self.question(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(t.line)
                    .child(self.log.clone()),
            )
    }
}
