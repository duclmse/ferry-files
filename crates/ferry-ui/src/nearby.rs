//! The Nearby computers panel: this computer's name, whether it takes files, the computers paired
//! and those found on the network, pairing with its six digits, and sending what was picked. The
//! network work is ferry-core's (`nearby`); `app/nearby.rs` keeps it running and asks about offers.

use crate::ask::Ask;
use crate::icons::Icon;
use crate::scrollbar::{Scrollbars, WheelOnAxis};
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{Named as _, icon, icon_button, word_button};
use ferry_core::nearby::{Found, Nearby, Paired};
use gpui::{Context, Entity, EventEmitter, Subscription, Window, div, prelude::*, px};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

pub enum NearbyEvent {
    Close,
    /// Send what was picked to this computer.
    Send(Paired),
}

/// What was picked to send: its device, and the paths there.
#[derive(Clone)]
pub struct Picked {
    pub src: String,
    pub paths: Vec<String>,
}

impl Picked {
    fn words(&self) -> String {
        match &self.paths[..] {
            [one] => format!("“{}”", ferry_core::device::basename(one)),
            all => format!("{} items", all.len()),
        }
    }
}

/// The digits both people compare. Dropping `answer` is a no.
struct Code {
    name: String,
    digits: String,
    answer: Sender<bool>,
}

pub struct NearbyView {
    near: Option<Arc<Nearby>>,
    picked: Option<Picked>,
    name: Entity<TextField>,
    receiving: bool,
    found: Vec<Found>,
    paired: Vec<Paired>,
    /// Being paired with from here: its name, and what stops it.
    pairing: Option<(String, Arc<AtomicBool>)>,
    code: Option<Code>,
    note: Option<String>,
    error: Option<String>,
    /// The panel has the keyboard from when it opens: what had it isn't on screen any more.
    focus: gpui::FocusHandle,
    fresh: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<NearbyEvent> for NearbyView {}

impl Drop for NearbyView {
    fn drop(&mut self) {
        // Pairing goes no further once the panel is closed.
        if let Some((_, stop)) = &self.pairing {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

impl NearbyView {
    /// The panel on `near`, or on why there is none.
    pub fn new(
        near: Result<Arc<Nearby>, String>,
        picked: Option<Picked>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (near, error) = match near {
            Ok(n) => (Some(n), None),
            Err(e) => (None, Some(e)),
        };
        let called = near.as_ref().map(|n| n.name()).unwrap_or_default();
        let name = cx.new(|cx| {
            let mut f = TextField::new(&called, 0..0, cx);
            f.set_hint("This computer's name");
            f
        });
        let subs = vec![cx.subscribe(&name, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Submit(_) = ev {
                this.rename(cx)
            }
        })];
        let mut this = NearbyView {
            near,
            picked,
            name,
            receiving: false,
            found: vec![],
            paired: vec![],
            pairing: None,
            code: None,
            note: None,
            error,
            focus: cx.focus_handle(),
            fresh: true,
            _subs: subs,
        };
        this.refresh(cx);
        this
    }

    /// The computers found or paired changed.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(n) = &self.near {
            self.receiving = n.receiving();
            self.found = n.found();
            self.paired = n.paired();
        }
        cx.notify();
    }

    pub fn failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.error = Some(why);
        cx.notify();
    }

    /// Shows the digits to compare with those on the other computer.
    pub fn ask_code(
        &mut self,
        name: String,
        digits: String,
        answer: Sender<bool>,
        cx: &mut Context<Self>,
    ) {
        self.note = None;
        self.error = None;
        self.code = Some(Code {
            name,
            digits,
            answer,
        });
        cx.notify();
    }

    /// Pairing ended: with whom, or why not.
    pub fn paired_with(&mut self, r: Result<String, String>, cx: &mut Context<Self>) {
        self.code = None;
        self.pairing = None;
        self.note = None;
        self.error = None;
        match r {
            Ok(name) => self.note = Some(format!("Paired with {name}.")),
            Err(e) => self.error = Some(e),
        }
        self.refresh(cx);
    }

    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        let Some(code) = self.code.take() else {
            return;
        };
        self.error = None;
        // Gone when nobody answered in time: the end of the pairing says so.
        if code.answer.send(yes).is_ok() && yes {
            self.note = Some(format!("Waiting for the answer on {}…", code.name));
        }
        cx.notify();
    }

    fn pair(&mut self, with: Found, cx: &mut Context<Self>) {
        let Some(near) = self.near.clone() else {
            return;
        };
        if self.pairing.is_some() || self.code.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.pairing = Some((with.name.clone(), stop.clone()));
        self.note = Some(format!("Connecting to {}…", with.name));
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { near.pair(&with, stop) })
                .await;
            let _ = this.update(cx, |this, cx| this.paired_with(r, cx));
        })
        .detach();
    }

    /// Changes something kept, away from the UI thread, then shows what came of it.
    fn change(
        &mut self,
        what: impl FnOnce(&Nearby) -> Result<Option<String>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(near) = self.near.clone() else {
            return;
        };
        self.note = None;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { what(&near) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(note) => this.note = note,
                    Err(e) => this.error = Some(e),
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().to_string();
        self.change(
            move |n| {
                n.rename(&name)?;
                Ok(Some(format!("Others see it as “{}” now.", n.name())))
            },
            cx,
        )
    }

    fn forget(&mut self, who: Paired, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        Ask::new(
            format!("Forget {}?", who.name),
            "It can't send files here any more, nor this computer there. To send again, pair \
             them again.",
            "Forget",
            move |_, cx| {
                let print = who.print.clone();
                let _ = me.update(cx, |this, cx| {
                    this.change(move |n| n.forget(&print).map(|()| None), cx)
                });
            },
        )
        .show(cx);
    }

    /// The digits, and the two answers.
    fn code_box(&self, code: &Code, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        div()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(crate::theme::size::r8())
            .border_1()
            .border_color(t.line)
            .child(format!("Does {} show the same number?", code.name))
            .child(
                div()
                    .text_2xl()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(code.digits.clone()),
            )
            .child(div().text_color(t.muted).child(
                "Look at its screen, or ask the person there. If the numbers differ, someone \
                 else may be answering for it.",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(word_button(
                        "nearby-same",
                        Some(Icon::Check),
                        "Same number",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.answer(true, cx)),
                    ))
                    .child(word_button(
                        "nearby-differs",
                        None,
                        "It differs",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.answer(false, cx)),
                    )),
            )
    }

    fn paired_rows(&self, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        let t = theme(cx);
        let sending = self.picked.is_some();
        self.paired
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let here = self.found.iter().any(|f| f.id == p.id());
                let (to, gone) = (p.clone(), p.clone());
                line(t)
                    .child(p.name.clone())
                    .child(div().flex_1().text_xs().text_color(t.muted).child(if here {
                        "on this network"
                    } else {
                        "not found: turn on receiving there"
                    }))
                    .when(here && sending, |d| {
                        d.child(word_button(
                            ("nearby-send", i),
                            Some(Icon::Upload),
                            "Send",
                            true,
                            t,
                            cx.listener(move |_, _, _, cx| cx.emit(NearbyEvent::Send(to.clone()))),
                        ))
                    })
                    .child(icon_button(
                        ("nearby-forget", i),
                        Icon::Close,
                        "Forget this computer",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.forget(gone.clone(), cx)),
                    ))
            })
            .collect()
    }

    fn found_rows(&self, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        let t = theme(cx);
        let idle = self.pairing.is_none() && self.code.is_none();
        self.found
            .iter()
            .filter(|f| !self.paired.iter().any(|p| p.id() == f.id))
            .enumerate()
            .map(|(i, f)| {
                let with = f.clone();
                line(t)
                    .child(f.name.clone())
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(t.muted)
                            .child(f.at.first().map_or(String::new(), |a| a.ip().to_string())),
                    )
                    .when(idle, |d| {
                        d.child(word_button(
                            ("nearby-pair", i),
                            None,
                            "Pair…",
                            false,
                            t,
                            cx.listener(move |this, _, _, cx| this.pair(with.clone(), cx)),
                        ))
                    })
            })
            .collect()
    }
}

fn line(t: crate::theme::Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_1()
        .rounded(crate::theme::size::r8())
        .hover(|s| s.bg(t.hover))
}

impl Render for NearbyView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.fresh) {
            window.focus(&self.focus, cx);
        }
        let t = theme(cx);
        let heading = |words: &'static str| div().pt_2().child(words);
        let title = match &self.picked {
            Some(p) => format!("Send {} to a nearby computer", p.words()),
            None => "Nearby computers".into(),
        };
        let paired = self.paired_rows(cx);
        let found = self.found_rows(cx);
        let code = self.code.as_ref().map(|c| self.code_box(c, cx));
        let on = self.receiving;
        let words = "Receive files from paired computers";
        let usable = self.near.is_some();
        div()
            .track_focus(&self.focus)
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
                    .child(icon(Icon::Desktop, t.muted))
                    .child(div().min_w_0().truncate().text_base().child(title))
                    .child(div().flex_1())
                    .child(icon_button(
                        "nearby-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(NearbyEvent::Close)),
                    )),
            )
            .child(
                div()
                    .id("nearby-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .wheel_on_axis()
                    .p_4()
                    .max_w(px(640.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(code)
                    .when_some(self.note.clone(), |d, n| {
                        d.child(div().text_color(t.muted).child(n))
                    })
                    .when_some(self.error.clone(), |d, e| {
                        d.child(div().text_color(t.danger).child(e))
                    })
                    .when(usable, |d| {
                        d.when(!paired.is_empty(), |d| {
                            d.child(heading("Paired")).children(paired)
                        })
                        .child(heading("Others on this network"))
                        .when(found.is_empty(), |d| {
                            d.child(div().text_color(t.muted).child(
                                "None found yet. Open Nearby computers in Ferry there too, on \
                                 the same network. A firewall on either computer can hide it.",
                            ))
                        })
                        .children(found)
                        .child(heading("This computer"))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().flex().flex_col().child(self.name.clone()))
                                .child(word_button(
                                    "nearby-rename",
                                    None,
                                    "Rename",
                                    false,
                                    t,
                                    cx.listener(|this, _, _, cx| this.rename(cx)),
                                )),
                        )
                        .child(
                            div()
                                .id("nearby-receive")
                                .check_named(words, on)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .py_1()
                                .cursor_pointer()
                                .child(crate::widgets::check_box(on, t))
                                .child(words)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.change(move |n| n.set_receiving(!on).map(|()| None), cx)
                                })),
                        )
                        .child(div().text_color(t.muted).child(
                            "Ferry asks about every offer before it saves anything. While this is \
                             on, or this panel is open, others on the network can see this \
                             computer's name.",
                        ))
                    })
                    .scrollbars(),
            )
    }
}
