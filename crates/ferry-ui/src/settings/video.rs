//! Settings > Video (the Tauri app's video settings in `src/app/sidebar.rs`): whether the preview
//! plays a video when it's selected, the speed held to play at, whether the controls turn with a
//! video turned on its side, the languages of the subtitles the player shows first, and how
//! subtitles look.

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
        let plays = prefs(cx).preview_plays;
        div()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("preview-plays")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(crate::widgets::check_box(plays, t))
                    .child("Play in the preview when selected")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set(move |p| p.preview_plays = !plays, cx)
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .mb_2()
                    .child("Off: a video waits on its first picture until you press Play."),
            )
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
            .child(div().mt_4().child("How subtitles look"))
            .child(self.sub_style_rows(cx))
            .into_any_element()
    }

    /// Subtitles' size, colour and box, each a row of choices, then a line as they'd show.
    fn sub_style_rows(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::player::{SubStyle, SUB_BOXES, SUB_COLORS, SUB_SIZES};
        let t = theme(cx);
        let p = prefs(cx);
        let row = |label: &'static str| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(div().w(px(60.)).text_color(t.muted).child(label))
        };
        let sizes = SUB_SIZES.iter().map(|&(v, label)| {
            crate::widgets::word_button(
                ("sub-size", v as usize),
                None,
                label,
                p.sub_size == v,
                t,
                cx.listener(move |this, _, _, cx| this.set(move |p| p.sub_size = v, cx)),
            )
        });
        let colors = SUB_COLORS.iter().enumerate().map(|(i, &(v, label))| {
            crate::widgets::word_button(
                ("sub-color", i),
                None,
                label,
                p.sub_color == v,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.set(move |p| p.sub_color = v.to_string(), cx)
                }),
            )
        });
        let boxes = SUB_BOXES.iter().map(|&(v, label)| {
            crate::widgets::word_button(
                ("sub-box", v as usize),
                None,
                label,
                p.sub_box == v,
                t,
                cx.listener(move |this, _, _, cx| this.set(move |p| p.sub_box = v, cx)),
            )
        });
        let style = SubStyle::of(&p);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(row("Size").children(sizes))
            .child(row("Colour").children(colors))
            .child(row("Behind").children(boxes))
            .child(
                // A sample, on a grey like a picture's, at the player's size in a window.
                div()
                    .mt_1()
                    .max_w(px(420.))
                    .h(px(96.))
                    .rounded(crate::theme::size::r8())
                    .bg(gpui::rgb(0x6b7780))
                    .flex()
                    .items_end()
                    .justify_center()
                    .pb_3()
                    .child(crate::player::sub_words(
                        "Subtitles look like this.".into(),
                        px(18.) * style.scale,
                        style,
                    )),
            )
    }
}
