//! The picture's actions: its buttons and the More menu.

use super::*;

impl Preview {
    /// The More menu: the tools, the slideshow's and full screen's settings, and the changes.
    /// The picture bar's actions, for the menu a right-click on the picture opens: what the
    /// bar leaves out when the preview is narrow is there too.
    pub(in crate::preview) fn picture_actions(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        use crate::widgets::{menu_item, separator};
        let (back, on) = self.can_step();
        let can_zoom = self.nat.is_some();
        let close = |this: &mut Preview| this.tools.menu = None;
        vec![
            menu_item(
                "pic-ctx-back",
                Icon::Left,
                "Previous picture",
                "←",
                back,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    cx.emit(PreviewEvent::Step(-1));
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-next",
                Icon::Right,
                "Next picture",
                "→",
                on,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    cx.emit(PreviewEvent::Step(1));
                }),
            )
            .into_any_element(),
            separator(t).into_any_element(),
            menu_item(
                "pic-ctx-zoom-in",
                Icon::ZoomIn,
                "Zoom in",
                "+",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.zoom_button(ZOOM_STEP, cx);
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-zoom-out",
                Icon::ZoomOut,
                "Zoom out",
                "−",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.zoom_button(1. / ZOOM_STEP, cx);
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-fit",
                Icon::ActualSize,
                "100% or fit",
                "",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.toggle_fit((0., 0.), cx);
                }),
            )
            .into_any_element(),
            separator(t).into_any_element(),
            menu_item(
                "pic-ctx-turn-left",
                Icon::TurnLeft,
                "Turn left",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.turns = ferry_core::preview::photo::turn_by(this.turns, -1);
                    cx.notify();
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-turn-right",
                Icon::TurnRight,
                "Turn right",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.turns = ferry_core::preview::photo::turn_by(this.turns, 1);
                    cx.notify();
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-mirror",
                Icon::Mirror,
                "Mirror",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.turns = ferry_core::preview::photo::mirror(this.turns);
                    cx.notify();
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-flip",
                Icon::FlipV,
                "Flip upside down",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.turns = ferry_core::preview::photo::flip(this.turns);
                    cx.notify();
                }),
            )
            .into_any_element(),
            separator(t).into_any_element(),
            menu_item(
                "pic-ctx-full",
                Icon::FullScreen,
                if self.full {
                    "Leave full screen"
                } else {
                    "Full screen"
                },
                "F",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this);
                    let on = !this.full;
                    this.set_full(on, window, cx);
                }),
            )
            .into_any_element(),
        ]
    }

    pub(in crate::preview) fn more_menu(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        use crate::widgets::{menu_box, menu_item, separator};
        let at = self.tools.menu?;
        let tick = |on: bool| if on { Icon::Check } else { Icon::Blank };
        let p = crate::settings::prefs_ref(cx);
        let (secs, shuffle, keep) = (slide_secs(p), p.slide_shuffle, p.pic_keep_view);
        let backdrop = Backdrop::from_pref(&p.pic_bg);
        let heading = |s: &'static str| {
            div()
                .px_2()
                .pt_1p5()
                .pb_0p5()
                .text_xs()
                .text_color(t.subtle)
                .child(s)
        };
        let close = |this: &mut Preview| this.tools.menu = None;
        let mut m = menu_box(t);
        if self.tools.menu_on_picture {
            m = m.children(self.picture_actions(t, cx)).child(separator(t));
        }
        let mut m = m
            .child(menu_item(
                "pic-more-details",
                tick(self.tools.details),
                "Details",
                "I",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.toggle_details(cx);
                }),
            ))
            .child(menu_item(
                "pic-more-loupe",
                tick(self.tools.loupe),
                "Magnifier",
                "M",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.tools.loupe = !this.tools.loupe;
                    cx.notify();
                }),
            ))
            .child(menu_item(
                "pic-more-keep",
                tick(keep),
                "Keep zoom between pictures",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    let mut p = crate::settings::prefs(cx);
                    p.pic_keep_view = !p.pic_keep_view;
                    this.set_prefs(p, cx);
                }),
            ))
            .child(separator(t))
            .child(heading("Slideshow"))
            .child(menu_item(
                "pic-more-slides",
                tick(self.tools.slide.is_some()),
                "Slideshow",
                "S",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this);
                    this.toggle_slideshow(window, cx);
                }),
            ));
        for (k, s) in SLIDE_SECS.iter().enumerate() {
            let s = *s;
            m = m.child(menu_item(
                ("pic-more-secs", k),
                tick(secs == s),
                format!("Every {s} seconds"),
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    let mut p = crate::settings::prefs(cx);
                    p.slide_secs = s;
                    this.set_prefs(p, cx);
                }),
            ));
        }
        m = m
            .child(menu_item(
                "pic-more-shuffle",
                tick(shuffle),
                "In any order",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    let mut p = crate::settings::prefs(cx);
                    p.slide_shuffle = !p.slide_shuffle;
                    this.set_prefs(p, cx);
                }),
            ))
            .child(separator(t))
            .child(heading("Full screen background"));
        for (k, b) in BACKDROPS.iter().enumerate() {
            let b = *b;
            m = m.child(menu_item(
                ("pic-more-bg", k),
                tick(backdrop == b),
                b.label(),
                if k == 0 { "B" } else { "" },
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    let mut p = crate::settings::prefs(cx);
                    p.pic_bg = b.pref().into();
                    this.set_prefs(p, cx);
                }),
            ));
        }
        m = m
            .child(separator(t))
            .child(menu_item(
                "pic-more-save-turn",
                Icon::Save,
                "Save turned picture",
                "",
                self.can_save_turn(),
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.save_turned(cx);
                }),
            ))
            .child(menu_item(
                "pic-more-crop",
                Icon::Crop,
                "Crop or resize a copy…",
                "C",
                self.can_edit_copy(),
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this);
                    this.start_crop(window, cx);
                }),
            ))
            .child(menu_item(
                "pic-more-wallpaper",
                Icon::Desktop,
                "Set as desktop picture",
                "",
                self.can_set_wallpaper(),
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.set_wallpaper(cx);
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("pic-more-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.tools.menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(3),
        )
    }
}
