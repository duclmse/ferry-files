//! The Connect over Wi-Fi panel: phones on the network with Wireless debugging open, pairing one
//! with its code, connecting by address, and the addresses connected before. The adb work is
//! ferry-core's (`devices::wifi`); once adb is connected the window connects the app to the phone,
//! as for a USB one.

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::devices::wifi::{self, Service};
use gpui::{Context, Entity, EventEmitter, Focusable, Subscription, Window, div, prelude::*, px};

pub enum WifiEvent {
    Close,
    /// adb reached the phone at this address: connect the app to it.
    Connected(String),
    /// Forget an address connected before.
    Forget(String),
}

pub struct WifiView {
    found: Option<Vec<Service>>,
    pair_address: Entity<TextField>,
    code: Entity<TextField>,
    address: Entity<TextField>,
    /// Phones connected before, as (name, address), newest first.
    saved: Vec<(String, String)>,
    note: Option<String>,
    error: Option<String>,
    working: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<WifiEvent> for WifiView {}

fn field(hint: &'static str, cx: &mut Context<WifiView>) -> Entity<TextField> {
    cx.new(|cx| {
        let mut f = TextField::new("", 0..0, cx);
        f.set_hint(hint);
        f
    })
}

impl WifiView {
    pub fn new(saved: Vec<(String, String)>, cx: &mut Context<Self>) -> Self {
        let pair_address = field("Pairing address, like 192.168.1.20:41235", cx);
        let code = field("Code", cx);
        let address = field("Address, like 192.168.1.20:37000", cx);
        let subs = vec![
            cx.subscribe(&code, |this, _, ev: &FieldEvent, cx| {
                if let FieldEvent::Submit(_) = ev {
                    this.pair(cx)
                }
            }),
            cx.subscribe(&address, |this, f, ev: &FieldEvent, cx| {
                if let FieldEvent::Submit(_) = ev {
                    let a = f.read(cx).text().to_string();
                    this.connect(a, cx)
                }
            }),
        ];
        let mut this = WifiView {
            found: None,
            pair_address,
            code,
            address,
            saved,
            note: None,
            error: None,
            working: false,
            _subs: subs,
        };
        this.look(cx);
        this
    }

    pub fn set_saved(&mut self, saved: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.saved = saved;
        cx.notify();
    }

    /// The connect failed after adb reached the phone.
    pub fn failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.error = Some(why);
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        self.found = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async { wifi::discover() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.found = Some(found);
                cx.notify();
            });
        })
        .detach();
    }

    fn pair(&mut self, cx: &mut Context<Self>) {
        let a = self.pair_address.read(cx).text().to_string();
        let c = self.code.read(cx).text().to_string();
        if self.working || a.trim().is_empty() || c.trim().is_empty() {
            return;
        }
        self.working = true;
        self.error = None;
        self.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a2 = a.clone();
            let done = cx
                .background_executor()
                .spawn(async move { wifi::pair(&a2, &c) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.working = false;
                match done {
                    Ok(()) => {
                        this.code.update(cx, |f, cx| f.set_text("", cx));
                        // The connect port isn't the pairing port: it's on the phone's main
                        // Wireless debugging screen. Same host, so start the address with it.
                        if let Some((host, _)) = a.trim().rsplit_once(':') {
                            let start = format!("{host}:");
                            this.address.update(cx, |f, cx| f.set_text(&start, cx));
                        }
                        this.note = Some(
                            "Paired. Now connect: type the address and port shown under “IP \
                             address & Port” on the phone."
                                .into(),
                        );
                        this.look(cx);
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect(&mut self, address: String, cx: &mut Context<Self>) {
        if self.working || address.trim().is_empty() {
            return;
        }
        self.working = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { wifi::connect(&address) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.working = false;
                match done {
                    Ok(serial) => cx.emit(WifiEvent::Connected(serial)),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for WifiView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let steps = [
            "On the phone, turn on Settings → Developer options → Wireless debugging. Both must \
             be on the same network.",
            "First time: tap “Pair device with pairing code” and type its address and code below.",
            "Then connect with the address under “IP address & Port”.",
        ];
        let heading = |words: &'static str| div().pt_2().child(words);
        let found: gpui::AnyElement = match &self.found {
            None => div()
                .text_color(t.muted)
                .child("Looking…")
                .into_any_element(),
            Some(v) if v.is_empty() => div()
                .text_color(t.muted)
                .child(
                    "No phone with Wireless debugging open was found. Type its address below \
                     instead.",
                )
                .into_any_element(),
            Some(v) => div()
                .flex()
                .flex_col()
                .gap_1()
                .children(v.iter().enumerate().map(|(i, s)| {
                    let pairing = s.kind == "pair";
                    let a = s.address.clone();
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_1()
                        .rounded(crate::theme::size::r6())
                        .hover(|s| s.bg(t.hover))
                        .child(s.address.clone())
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(t.muted)
                                .child(if pairing {
                                    "waiting for a pairing code"
                                } else {
                                    "paired"
                                }),
                        )
                        .child(if pairing {
                            word_button(
                                ("wifi-pair-found", i),
                                None,
                                "Pair…",
                                false,
                                t,
                                cx.listener(move |this, _, window, cx| {
                                    this.pair_address.update(cx, |f, cx| f.set_text(&a, cx));
                                    this.note = None;
                                    let focus = this.code.read(cx).focus_handle(cx);
                                    window.focus(&focus, cx);
                                    cx.notify();
                                }),
                            )
                            .into_any_element()
                        } else {
                            icon_button(
                                ("wifi-connect-found", i),
                                Icon::Plug,
                                "Connect",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| this.connect(a.clone(), cx)),
                            )
                            .into_any_element()
                        })
                }))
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
                    .child(icon(Icon::Phone, t.muted))
                    .child(div().text_base().child("Connect over Wi-Fi"))
                    .child(div().flex_1())
                    .child(icon_button(
                        "wifi-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(WifiEvent::Close)),
                    )),
            )
            .child(
                crate::text_field::tab_between(
                    div(),
                    vec![
                        self.pair_address.clone(),
                        self.code.clone(),
                        self.address.clone(),
                    ],
                )
                .id("wifi-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .wheel_on_axis()
                .p_4()
                .max_w(px(640.))
                .flex()
                .flex_col()
                .gap_2()
                .children(
                    steps
                        .iter()
                        .enumerate()
                        .map(|(i, s)| div().text_color(t.muted).child(format!("{}. {s}", i + 1))),
                )
                .child(
                    div()
                        .pt_2()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child("On this network")
                        .child(icon_button(
                            "wifi-look",
                            Icon::Refresh,
                            "Look again",
                            self.found.is_some(),
                            t,
                            cx.listener(|this, _, _, cx| this.look(cx)),
                        )),
                )
                .child(found)
                .child(heading("Pair"))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(self.pair_address.clone()),
                        )
                        .child(div().w(px(100.)).child(self.code.clone()))
                        .child(word_button(
                            "wifi-pair",
                            None,
                            "Pair",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| this.pair(cx)),
                        )),
                )
                .child(heading("Connect"))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().flex().flex_col().child(self.address.clone()))
                        .child(icon_button(
                            "wifi-connect",
                            Icon::Plug,
                            "Connect",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                let a = this.address.read(cx).text().to_string();
                                this.connect(a, cx)
                            }),
                        )),
                )
                .when(!self.saved.is_empty(), |d| {
                    d.child(heading("Before"))
                        .children(self.saved.iter().enumerate().map(|(i, (name, a))| {
                            let (a1, a2) = (a.clone(), a.clone());
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .px_1()
                                .rounded(crate::theme::size::r6())
                                .hover(|s| s.bg(t.hover))
                                .child(name.clone())
                                .child(
                                    div()
                                        .flex_1()
                                        .text_xs()
                                        .text_color(t.muted)
                                        .child(a.clone()),
                                )
                                .child(icon_button(
                                    ("wifi-again", i),
                                    Icon::Plug,
                                    "Connect",
                                    true,
                                    t,
                                    cx.listener(move |this, _, _, cx| this.connect(a1.clone(), cx)),
                                ))
                                .child(icon_button(
                                    ("wifi-forget", i),
                                    Icon::Close,
                                    "Forget this address",
                                    true,
                                    t,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.emit(WifiEvent::Forget(a2.clone()))
                                    }),
                                ))
                        }))
                })
                .when(self.working, |d| {
                    d.child(div().text_color(t.muted).child("Working…"))
                })
                .when_some(self.note.clone(), |d, n| {
                    d.child(div().text_color(t.muted).child(n))
                })
                .when_some(self.error.clone(), |d, e| {
                    d.child(div().text_color(t.danger).child(e))
                })
                .scrollbars(),
            )
    }
}
