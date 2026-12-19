//! Settings > Media's AI model for Find similar pictures (ferry-core's `similar::ai`): whether
//! it's downloaded, downloading it (with its progress, and a stop) and removing it.

use super::*;
use ferry_core::similar::{self, ai};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The bytes downloaded so far and in all.
type Got = Arc<Mutex<(u64, u64)>>;

#[derive(Default)]
pub(super) struct Model {
    /// A download under way: its stop, and how far it got.
    getting: Option<(Arc<AtomicBool>, Got)>,
}

impl SettingsView {
    fn download_model(&mut self, cx: &mut Context<Self>) {
        if self.model.getting.is_some() {
            return;
        }
        self.note = None;
        let stop = Arc::new(AtomicBool::new(false));
        let got = Arc::new(Mutex::new((0, ai::MODEL_BYTES)));
        self.model.getting = Some((stop.clone(), got.clone()));
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let more = this
                .update(cx, |this, cx| {
                    cx.notify();
                    this.model.getting.is_some()
                })
                .unwrap_or(false);
            if !more {
                break;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    ai::download(&stop, |n, all| {
                        if let Ok(mut g) = got.lock() {
                            *g = (n, all);
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let stopped = this
                    .model
                    .getting
                    .take()
                    .is_some_and(|(s, _)| s.load(Ordering::Relaxed));
                this.note = match done {
                    Ok(_) => Some(("The AI model is downloaded.".into(), false)),
                    Err(_) if stopped => None,
                    Err(e) => Some((e, true)),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_remove_model(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            "Remove the AI model?",
            "Find similar pictures compares by the pictures' hashes alone until it's \
             downloaded again.",
            "Remove",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.note = match ai::remove_model() {
                        Ok(()) => Some(("The AI model was removed.".into(), false)),
                        Err(e) => Some((format!("Couldn't remove the AI model: {e}."), true)),
                    };
                    cx.notify();
                });
            },
        )
        .show(cx);
    }

    /// The model's row, for the Media tab.
    pub(super) fn model_rows(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mb = |n: u64| n.div_ceil(1_000_000);
        let (status, button) = if !similar::AI_BUILT {
            ("This copy of Ferry was built without it.".to_string(), None)
        } else if let Some((stop, got)) = &self.model.getting {
            let (n, all) = got.lock().map(|g| *g).unwrap_or_default();
            let stop = stop.clone();
            (
                format!("Downloading… {} of {} MB", mb(n), mb(all.max(1))),
                Some(
                    word_button(
                        "ai-model-stop",
                        Some(Icon::Stop),
                        "Stop",
                        false,
                        t,
                        move |_, _, _| stop.store(true, Ordering::Relaxed),
                    )
                    .into_any_element(),
                ),
            )
        } else if similar::have_model() {
            (
                format!("Downloaded, {} MB.", mb(ai::MODEL_BYTES)),
                Some(
                    crate::widgets::danger_word_button(
                        "ai-model-remove",
                        Some(Icon::Trash),
                        "Remove",
                        t,
                        cx.listener(|this, _, _, cx| this.ask_remove_model(cx)),
                    )
                    .into_any_element(),
                ),
            )
        } else {
            (
                format!("Not downloaded ({} MB).", mb(ai::MODEL_BYTES)),
                Some(
                    word_button(
                        "ai-model-get",
                        None,
                        "Download",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.download_model(cx)),
                    )
                    .into_any_element(),
                ),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().mt_4().child("AI model for Find similar pictures"))
            .child(div().text_xs().text_color(t.muted).child(
                "Meta's DINOv2 (small), from Hugging Face. It finds pictures cropped, \
                     recoloured or retouched, which the hashes miss. It runs on this computer; \
                     no picture leaves it.",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(status)
                    .children(button),
            )
    }
}
