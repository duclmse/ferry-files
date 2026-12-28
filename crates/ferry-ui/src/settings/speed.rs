//! Settings > Files' speed test (ferry-core's `files::speed_test`): starting it, what it's doing,
//! a stop, and its results, which can be copied.

use super::*;
use ferry_core::files::speed_test::{self, Timed};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A test under way: its stop, and what it's doing now.
struct Running {
    stop: Arc<AtomicBool>,
    doing: Arc<Mutex<String>>,
}

/// Settings closed in the middle of a test: nobody would see its results.
impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Speed {
    running: Option<Running>,
    results: Vec<Timed>,
}

impl SettingsView {
    fn test_speed(&mut self, cx: &mut Context<Self>) {
        if self.speed.running.is_some() {
            return;
        }
        self.note = None;
        let stop = Arc::new(AtomicBool::new(false));
        let doing = Arc::new(Mutex::new("Starting…".to_string()));
        self.speed = Speed {
            running: Some(Running {
                stop: stop.clone(),
                doing: doing.clone(),
            }),
            results: vec![],
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let more = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.speed.running.is_some()
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let done = speed_test::run(&stop, |s| {
                        if let Ok(mut d) = doing.lock() {
                            *d = s.to_string();
                        }
                    });
                    (done, stop.load(Ordering::Relaxed))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.speed.running = None;
                match done {
                    (Ok(all), _) => this.speed.results = all,
                    (Err(_), true) => {}
                    (Err(e), false) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The test's part of the Files page: its button, then what it's doing or what it found.
    pub(super) fn speed_part(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let row = || div().flex().flex_row().items_center().gap_2();
        let button = match &self.speed.running {
            Some(r) => {
                let stop = r.stop.clone();
                let doing = r.doing.lock().map(|d| d.clone()).unwrap_or_default();
                row()
                    .child(word_button(
                        "speed-stop",
                        Some(Icon::Stop),
                        "Stop",
                        false,
                        t,
                        move |_, _, _| stop.store(true, Ordering::Relaxed),
                    ))
                    .child(div().text_color(t.muted).child(doing))
            }
            None => row()
                .child(word_button(
                    "speed-test",
                    None,
                    "Test the speed",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| this.test_speed(cx)),
                ))
                .when(!self.speed.results.is_empty(), |d| {
                    d.child(word_button(
                        "speed-copy",
                        Some(Icon::Copy),
                        "Copy the results",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| {
                            let text = speed_test::as_text(&this.speed.results);
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        }),
                    ))
                }),
        };
        div()
            .px_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().mt_4().child("Speed test"))
            .child(div().text_xs().text_color(t.muted).child(
                "Copies small files and a big one, and makes and unpacks a ZIP, beside the \
                 system's own copy. It uses files of its own in the temporary folder and deletes \
                 them after.",
            ))
            .child(button)
            .children(self.speed.results.iter().map(|r| {
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .text_xs()
                    .child(div().flex_1().min_w_0().truncate().child(r.what.clone()))
                    .child(
                        div()
                            .w(px(56.))
                            .flex_none()
                            .text_right()
                            .child(format!("{:.2} s", r.secs)),
                    )
                    .child(
                        div()
                            .w(px(260.))
                            .flex_none()
                            .text_color(t.muted)
                            .child(r.rate()),
                    )
            }))
    }
}
