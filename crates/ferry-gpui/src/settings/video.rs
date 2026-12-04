//! Settings > Video (the Tauri app's video settings in `src/app/sidebar.rs`): the speed held to
//! play at, whether the controls turn with a video turned on its side, and the languages of the
//! subtitles the player shows first.

use super::*;
use crate::text_field::{FieldEvent, TextField};

impl SettingsView {
    /// Makes the languages field, once.
    pub(super) fn load_video(&mut self, cx: &mut Context<Self>) {
        if self.langs.is_some() {
            return;
        }
        let now = prefs(cx).sub_langs;
        let f = cx.new(|cx| {
            let mut f = TextField::new(&now, now.len()..now.len(), cx);
            f.set_hint("en, vi");
            f
        });
        let sub = cx.subscribe(&f, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Changed(t) | FieldEvent::Submit(t) = ev {
                let t = t.trim().to_string();
                if prefs(cx).sub_langs != t {
                    this.set(move |p| p.sub_langs = t, cx);
                }
            }
        });
        self.langs = Some((f, sub));
    }

    pub(super) fn video_tab(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let langs = ferry_core::preview::subs::pref_langs(&prefs(cx).sub_langs);
        let speed = prefs(cx).hold_speed;
        let turn = prefs(cx).turn_controls;
        div()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(div().mr_2().child("Hold to play at"))
                    .children(crate::player::HOLD_SPEEDS.iter().map(|&s| {
                        crate::widgets::word_button(
                            ("hold-speed", (s * 10.0) as usize),
                            None,
                            crate::player::speed_label(s),
                            s == speed,
                            t,
                            cx.listener(move |this, _, _, cx| {
                                this.set(move |p| p.hold_speed = s, cx)
                            }),
                        )
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .mb_2()
                    .child("While the picture, → or L is held."),
            )
            .child(
                div()
                    .id("turn-controls")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(crate::widgets::check_box(turn, t))
                    .child("Turn the controls with the video")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set(move |p| p.turn_controls = !turn, cx)
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .mb_2()
                    .child("A video turned on its side gets its controls along its bottom edge."),
            )
            .child("Subtitle languages")
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .child("The subtitles in the first of these that a video has show first."),
            )
            .children(
                self.langs
                    .as_ref()
                    .map(|(f, _)| div().max_w(px(320.)).child(f.clone())),
            )
            .when(!langs.is_empty(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .child(format!("Read as: {}", langs.join(", "))),
                )
            })
            .into_any_element()
    }
}
