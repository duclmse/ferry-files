//! Settings > General's fonts: one for the app's words, one (monospaced) for the code editor.
//! Each is picked from a menu of the computer's fonts, each name shown in its own font.

use super::{prefs, Prefs, SettingsView};
use crate::theme::theme;
use gpui::{div, prelude::*, px, Context, Pixels, Point, SharedString};

/// Which font a menu picks.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Which {
    Ui,
    Code,
}

#[derive(Default)]
pub(super) struct Fonts {
    /// The menu open, and where.
    menu: Option<(Which, Point<Pixels>)>,
    /// The computer's fonts, and the monospaced among them: listed when a menu first opens.
    lists: Option<(Vec<SharedString>, Vec<SharedString>)>,
}

/// Whether a font's letters are all as wide: "i" as "M" (and "W").
fn monospaced(cx: &gpui::App, family: &str) -> bool {
    let ts = cx.text_system();
    let id = ts.resolve_font(&gpui::font(SharedString::from(family.to_string())));
    let w = |c| ts.advance(id, px(16.), c).map(|s| f32::from(s.width)).ok();
    match (w('i'), w('M'), w('W')) {
        (Some(i), Some(m), Some(ww)) => (i - m).abs() < 0.01 && (ww - m).abs() < 0.01,
        _ => false,
    }
}

impl SettingsView {
    fn font_lists(&mut self, cx: &mut Context<Self>) {
        if self.fonts.lists.is_some() {
            return;
        }
        let mut all: Vec<String> = cx
            .text_system()
            .all_font_names()
            .into_iter()
            // A dot first: the system's own, not to be picked.
            .filter(|n| !n.starts_with('.') && !n.is_empty())
            .collect();
        all.sort_by_key(|n| n.to_lowercase());
        all.dedup();
        let mono = all
            .iter()
            .filter(|n| monospaced(cx, n))
            .map(|n| SharedString::from(n.clone()))
            .collect();
        let all = all.into_iter().map(SharedString::from).collect();
        self.fonts.lists = Some((all, mono));
    }

    /// The two rows of Settings > General's Fonts: what each is, and a button showing it.
    pub(super) fn font_rows(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let p = prefs(cx);
        let row = |which: Which, words: &'static str, now: &str, cx: &mut Context<Self>| {
            let shown: SharedString = if now.is_empty() {
                match which {
                    Which::Ui => "The system's".into(),
                    Which::Code => SharedString::from(crate::theme::MONO),
                }
            } else {
                now.to_string().into()
            };
            let family: SharedString = match which {
                Which::Code => crate::theme::code_font(cx),
                Which::Ui => now.to_string().into(),
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(div().w(px(120.)).child(words))
                .child(
                    div()
                        .id(match which {
                            Which::Ui => "p-font-ui",
                            Which::Code => "p-font-code",
                        })
                        .w(px(240.))
                        .h(px(26.))
                        .px_2()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .rounded(crate::theme::size::r6())
                        .border_1()
                        .border_color(t.line_strong)
                        .hover(|s| s.bg(t.hover))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(!family.is_empty(), |d| d.font_family(family))
                                .child(shown),
                        )
                        .child(crate::widgets::sized_icon(
                            crate::icons::Icon::Down,
                            12.,
                            t.muted,
                        ))
                        .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                            this.font_lists(cx);
                            this.fonts.menu = Some((which, ev.position()));
                            cx.notify();
                        })),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(row(Which::Ui, "The app", &p.ui_font, cx))
            .child(row(Which::Code, "The code editor", &p.code_font, cx))
    }

    /// A font menu: the usual one first, then the computer's fonts (only the monospaced for
    /// code), each in its own font.
    pub(super) fn font_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (which, at) = self.fonts.menu?;
        let (all, mono) = self.fonts.lists.as_ref()?;
        let t = theme(cx);
        let p = prefs(cx);
        let now = match which {
            Which::Ui => p.ui_font.clone(),
            Which::Code => p.code_font.clone(),
        };
        let set = move |p: &mut Prefs, name: String| match which {
            Which::Ui => p.ui_font = name,
            Which::Code => p.code_font = name,
        };
        let usual: SharedString = match which {
            Which::Ui => "The system's".into(),
            Which::Code => format!("{} (the usual)", crate::theme::MONO).into(),
        };
        let names = match which {
            Which::Ui => all,
            Which::Code => mono,
        };
        let item = |i: usize, name: Option<SharedString>, cx: &mut Context<Self>| {
            let value = name.as_ref().map_or(String::new(), |n| n.to_string());
            let on = value == now;
            div()
                .id(("font-item", i))
                .h(px(28.))
                .px_2()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .rounded(crate::theme::size::r6())
                .hover(|s| s.bg(t.hover_strong))
                .child(
                    div()
                        .w(px(14.))
                        .text_color(t.accent)
                        .child(if on { "✓" } else { "" }),
                )
                .child(match &name {
                    Some(n) => div().truncate().font_family(n.clone()).child(n.clone()),
                    None => div().truncate().child(usual.clone()),
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let value = value.clone();
                    this.fonts.menu = None;
                    this.set(move |p| set(p, value), cx);
                }))
        };
        let mut rows = vec![item(0, None, cx).into_any_element()];
        for (i, n) in names.iter().enumerate() {
            rows.push(item(i + 1, Some(n.clone()), cx).into_any_element());
        }
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    crate::widgets::menu_box(t)
                        .w(px(280.))
                        .id("font-menu")
                        .occlude()
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .children(rows)
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.fonts.menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }
}
