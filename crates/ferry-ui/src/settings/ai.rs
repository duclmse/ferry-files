//! Settings > Media's AI models for Find similar pictures (ferry-core's `similar::ai`): which one
//! is used, whether each is downloaded, downloading one (with its progress, and a stop) and
//! removing it.

use super::*;
use ferry_core::similar::{self, Model as Ai, ai};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The bytes downloaded so far and in all.
type Got = Arc<Mutex<(u64, u64)>>;

#[derive(Default)]
pub(super) struct Model {
    /// A download under way, one at a time: of which model, its stop, and how far it got.
    getting: Option<(Ai, Arc<AtomicBool>, Got)>,
}

impl SettingsView {
    pub(super) fn download_model(&mut self, m: Ai, cx: &mut Context<Self>) {
        if self.model.getting.is_some() {
            return;
        }
        self.note = None;
        let stop = Arc::new(AtomicBool::new(false));
        let got = Arc::new(Mutex::new((0, m.bytes())));
        self.model.getting = Some((m, stop.clone(), got.clone()));
        cx.spawn(async move |this, cx| {
            loop {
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
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    ai::download(m, &stop, |n, all| {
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
                    .is_some_and(|(_, s, _)| s.load(Ordering::Relaxed));
                this.note = match done {
                    Ok(_) => Some((format!("{} is downloaded.", m.name()), false)),
                    Err(_) if stopped => None,
                    Err(e) => Some((e, true)),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn ask_remove_model(&mut self, m: Ai, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let used = Ai::from_key(&prefs_ref(cx).ai_model) == m;
        crate::ask::Ask::new(
            format!("Remove {}?", m.name()),
            if used {
                "Find similar pictures compares by the pictures' hashes alone until it's \
                 downloaded again, or another model is chosen."
            } else {
                "It's downloaded again when it's chosen."
            },
            "Remove",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.note = match ai::remove_model(m) {
                        Ok(()) => Some((format!("{} was removed.", m.name()), false)),
                        Err(e) => Some((format!("Couldn't remove {}: {e}.", m.name()), true)),
                    };
                    cx.notify();
                });
            },
        )
        .show(cx);
    }

    /// The models' rows, for the Media tab: the one chosen is the one Find similar pictures
    /// uses.
    pub(super) fn model_rows(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let chosen = Ai::from_key(&prefs_ref(cx).ai_model);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().mt_4().child("AI model for Find similar pictures"))
            .child(div().text_xs().text_color(t.muted).child(
                "Meta's DINOv2, from Hugging Face. It finds pictures cropped, recoloured or \
                 retouched, which the hashes miss. It runs on this computer; no picture leaves \
                 it. Base is four times the size of small and takes two to four times as long.",
            ))
            .when(!similar::AI_BUILT, |d| {
                d.child("This copy of Ferry was built without it.")
            })
            .when(similar::AI_BUILT, |d| {
                d.children(Ai::ALL.map(|m| self.model_row(m, m == chosen, cx)))
            })
    }

    /// A model's row: its name, to choose it, whether it's downloaded, and a button to download,
    /// stop or remove it.
    fn model_row(&self, m: Ai, used: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let mb = |n: u64| n.div_ceil(1_000_000);
        let id = |what: &str| SharedString::from(format!("ai-model-{what}-{}", m.key()));
        let (status, button) = match &self.model.getting {
            Some((of, stop, got)) if *of == m => {
                let (n, all) = got.lock().map(|g| *g).unwrap_or_default();
                let stop = stop.clone();
                (
                    format!("Downloading… {} of {} MB", mb(n), mb(all.max(1))),
                    Some(
                        word_button(
                            id("stop"),
                            Some(Icon::Stop),
                            "Stop",
                            false,
                            t,
                            move |_, _, _| stop.store(true, Ordering::Relaxed),
                        )
                        .into_any_element(),
                    ),
                )
            }
            _ if similar::have_model(m) => (
                format!("Downloaded, {} MB.", mb(m.bytes())),
                Some(
                    crate::widgets::danger_word_button(
                        id("remove"),
                        Some(Icon::Trash),
                        "Remove",
                        t,
                        cx.listener(move |this, _, _, cx| this.ask_remove_model(m, cx)),
                    )
                    .into_any_element(),
                ),
            ),
            getting => (
                format!("Not downloaded ({} MB).", mb(m.bytes())),
                getting.is_none().then(|| {
                    word_button(
                        id("get"),
                        None,
                        "Download",
                        used,
                        t,
                        cx.listener(move |this, _, _, cx| this.download_model(m, cx)),
                    )
                    .into_any_element()
                }),
            ),
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(div().w(px(130.)).flex().child(word_button(
                id("use"),
                None,
                m.name(),
                used,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.set(move |p| p.ai_model = m.key().into(), cx)
                }),
            )))
            .child(status)
            .children(button)
    }
}
