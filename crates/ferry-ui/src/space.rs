//! The Space panel: what fills a folder of the computer, biggest first, each item's share of it as
//! a bar. A folder is opened to see what fills it in turn. ferry-core's `space::map` does the
//! summing, from fsd's index where it can.

use crate::folder::human_size;
use crate::icons::Icon;
use crate::scrollbar::WheelOnAxis;
use crate::theme::theme;
use crate::widgets::{icon, icon_button};
use ferry_core::space::{Space, share};
use gpui::{Context, EventEmitter, SharedString, Window, div, prelude::*, px};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub enum SpaceEvent {
    Close,
    /// Show this item of the computer in the files pane.
    Show(String),
}

pub struct SpaceView {
    /// The folder mapped, an app path; the one it was opened on is the top Up goes to.
    dir: String,
    top: String,
    space: Space,
    error: Option<String>,
    working: bool,
    /// Set to stop the map being made: another folder was opened, or the panel closed.
    stop: Arc<AtomicBool>,
}

impl EventEmitter<SpaceEvent> for SpaceView {}

impl Drop for SpaceView {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl SpaceView {
    pub fn new(dir: String, cx: &mut Context<Self>) -> Self {
        let mut v = SpaceView {
            top: dir.clone(),
            dir: String::new(),
            space: Space::default(),
            error: None,
            working: false,
            stop: Arc::new(AtomicBool::new(false)),
        };
        v.open(dir, cx);
        v
    }

    /// Maps folder `dir`, the map shown as it fills in.
    fn open(&mut self, dir: String, cx: &mut Context<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        self.dir = dir.clone();
        self.space = Space::default();
        self.error = None;
        self.working = true;
        cx.notify();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Space>();
        let done = cx.background_executor().spawn(async move {
            ferry_core::space::map(&dir, &stop, |s| {
                let _ = tx.unbounded_send(s.clone());
            })
        });
        let mine = self.stop.clone();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(s) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    if Arc::ptr_eq(&this.stop, &mine) {
                        this.space = s;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            let r = done.await;
            let _ = this.update(cx, |this, cx| {
                if !Arc::ptr_eq(&this.stop, &mine) {
                    return;
                }
                this.working = false;
                match r {
                    Ok(s) => this.space = s,
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        let up = ferry_core::device::dirname(&self.dir);
        if self.dir != self.top && up != self.dir {
            self.open(up, cx);
        }
    }
}

impl Render for SpaceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let total = self.space.bytes;
        let biggest = self.space.parts.first().map_or(0, |p| p.bytes);
        let summary = if let Some(e) = &self.error {
            e.clone()
        } else if self.working {
            let left = self.space.parts.iter().filter(|p| !p.done).count();
            format!("{} so far, {left} folders left to sum…", human_size(total))
        } else {
            format!("{} in {} items", human_size(total), self.space.parts.len())
        };
        let rows = self.space.parts.iter().enumerate().map(|(i, p)| {
            let path = p.path.clone();
            let (open, show) = (p.dir, p.path.clone());
            // Bars against the biggest, so the rest can be told apart; the share is in words.
            let w = share(p.bytes, biggest);
            let pct = (share(p.bytes, total) * 100.).round();
            div()
                .id(("space-row", i))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .h(px(30.))
                .rounded(crate::theme::size::r6())
                .hover(|s| s.bg(t.hover))
                .child(icon(
                    if p.dir { Icon::Folder } else { Icon::File },
                    if p.dir { t.accent } else { t.muted },
                ))
                .child(
                    div()
                        .w(px(220.))
                        .flex_none()
                        .truncate()
                        .child(p.name.clone()),
                )
                .child(
                    div().flex_1().h(px(8.)).rounded_full().bg(t.line).child(
                        div()
                            .h_full()
                            .w(gpui::relative(w.clamp(0., 1.)))
                            .rounded_full()
                            .bg(if p.done { t.accent } else { t.line_strong }),
                    ),
                )
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .text_color(t.muted)
                        .child(if p.done {
                            format!("{} · {pct}%", human_size(p.bytes))
                        } else {
                            "summing…".into()
                        }),
                )
                .child(icon_button(
                    SharedString::from(format!("space-show-{i}")),
                    Icon::Eye,
                    "Show it in the pane",
                    true,
                    t,
                    cx.listener(move |_, _, _, cx| cx.emit(SpaceEvent::Show(show.clone()))),
                ))
                .when(open, |d| {
                    d.cursor_pointer()
                        .tooltip(|_, cx| crate::widgets::Tip::view("See what fills it".into(), cx))
                        .on_click(cx.listener(move |this, _, _, cx| this.open(path.clone(), cx)))
                })
        });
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
                    .flex_none()
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon_button(
                        "space-up",
                        Icon::ArrowUp,
                        "Up to the folder holding this one",
                        self.dir != self.top,
                        t,
                        cx.listener(|this, _, _, cx| this.up(cx)),
                    ))
                    .child(icon(Icon::Drive, t.muted))
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "Space in {}",
                        ferry_core::platform::shown(&self.dir)
                    )))
                    .when(self.working, |d| {
                        d.child(icon_button(
                            "space-stop",
                            Icon::Stop,
                            "Stop summing",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.stop.store(true, Ordering::Relaxed);
                                cx.notify();
                            }),
                        ))
                    })
                    .child(icon_button(
                        "space-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(SpaceEvent::Close)),
                    )),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex_none()
                    .text_color(if self.error.is_some() {
                        t.danger
                    } else {
                        t.muted
                    })
                    .child(summary),
            )
            .child(
                crate::scrollbar::div(
                    div()
                        .id("space-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .wheel_on_axis()
                        .px_1()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .into_any_element(),
            )
    }
}
