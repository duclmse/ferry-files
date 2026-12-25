//! Settings > General's fonts: one for the app's words, one (monospaced) for the code editor.
//! Each is picked from a menu of the computer's fonts, each name shown in its own font, and has
//! a size beside it: typed, or stepped with the arrows beside the number.

use super::{Prefs, SettingsView, prefs};
use crate::scrollbar::WheelOnAxis;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{size, theme};
use crate::widgets::Named as _;
use gpui::{Context, Entity, Pixels, Point, SharedString, Subscription, div, prelude::*, px};

/// Which font a menu picks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Which {
    Ui,
    Code,
}

#[derive(Default)]
pub(super) struct Fonts {
    /// The menu open, and where.
    menu: Option<(Which, Point<Pixels>)>,
    /// The computer's fonts, and the monospaced among them: listed when a menu first opens.
    lists: Option<(Vec<SharedString>, Vec<SharedString>)>,
    /// The size boxes: the app's, then the code editor's.
    sizes: Vec<(Entity<TextField>, Subscription)>,
}

impl Which {
    /// Least, usual and most.
    fn range(self) -> (f32, f32, f32) {
        match self {
            Which::Ui => size::UI_TEXT,
            Which::Code => size::CODE_TEXT,
        }
    }

    fn size(self, p: &Prefs) -> f32 {
        match self {
            Which::Ui => p.ui_size,
            Which::Code => p.code_size,
        }
    }

    fn set_size(self, p: &mut Prefs, pt: f32) {
        match self {
            Which::Ui => p.ui_size = pt,
            Which::Code => p.code_size = pt,
        }
    }
}

/// A size as typed: a number within `range`, to the half point; None for anything else.
fn typed_size(text: &str, range: (f32, f32, f32)) -> Option<f32> {
    let pt: f32 = text.trim().trim_end_matches("pt").trim().parse().ok()?;
    let pt = (pt * 2.).round() / 2.;
    (pt >= range.0 && pt <= range.2).then_some(pt)
}

/// A size as shown: "12", or "12.5".
fn shown_size(pt: f32) -> String {
    if pt.fract() == 0. {
        format!("{pt:.0}")
    } else {
        format!("{pt:.1}")
    }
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
    /// Makes the two size boxes, which set the size as it's typed (when it's one offered).
    pub(super) fn size_fields(&mut self, cx: &mut Context<Self>) {
        for which in [Which::Ui, Which::Code] {
            let now = shown_size(which.size(&prefs(cx)));
            let f = cx.new(|cx| {
                let mut f = TextField::new(&now, 0..0, cx);
                f.set_bare();
                f
            });
            let sub = cx.subscribe(&f, move |this, f, ev: &FieldEvent, cx| match ev {
                FieldEvent::Changed(text) => {
                    if let Some(pt) = typed_size(text, which.range())
                        && pt != which.size(&prefs(cx))
                    {
                        this.set(move |p| which.set_size(p, pt), cx);
                    }
                }
                // Done typing: what's set is shown, as it may differ from what was typed.
                FieldEvent::Submit(_) | FieldEvent::Cancel => {
                    let now = shown_size(which.size(&prefs(cx)));
                    f.update(cx, |f, cx| f.set_text(&now, cx));
                }
            });
            self.fonts.sizes.push((f, sub));
        }
    }

    /// Up or down a point, within the sizes offered.
    pub(super) fn step_size(&mut self, which: Which, by: f32, cx: &mut Context<Self>) {
        let (least, _, most) = which.range();
        let pt = ((which.size(&prefs(cx)) + by).round()).clamp(least, most);
        self.set(move |p| which.set_size(p, pt), cx);
        let i = (which == Which::Code) as usize;
        if let Some((f, _)) = self.fonts.sizes.get(i) {
            let shown = shown_size(pt);
            f.update(cx, |f, cx| f.set_text(&shown, cx));
        }
    }

    /// The box with a font's size: the number, and an arrow up and one down stacked beside it.
    fn size_box(&self, which: Which, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let i = (which == Which::Code) as usize;
        let Some((field, _)) = self.fonts.sizes.get(i) else {
            return div().into_any_element();
        };
        let (least, usual, most) = which.range();
        let pt = which.size(&prefs(cx));
        let arrow = |up: bool, cx: &mut Context<Self>| {
            let can = if up { pt < most } else { pt > least };
            div()
                .id(("font-size-step", i * 2 + up as usize))
                .button_named(if up { "Larger" } else { "Smaller" })
                .when(!can, |d| d.tab_stop(false))
                .flex_1()
                .w(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .when(can, |d| d.hover(|s| s.bg(t.hover)))
                .when(!can, |d| d.opacity(0.4))
                .child(crate::widgets::sized_icon(
                    if up {
                        crate::icons::Icon::Up
                    } else {
                        crate::icons::Icon::Down
                    },
                    10.,
                    t.muted,
                ))
                .tooltip(move |_, cx| {
                    crate::widgets::Tip::view(if up { "Larger" } else { "Smaller" }.into(), cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if can {
                        this.step_size(which, if up { 1. } else { -1. }, cx)
                    }
                }))
        };
        div()
            .id(("font-size", i))
            .h(px(26.))
            .w(px(64.))
            .flex()
            .flex_row()
            .items_center()
            .rounded(size::r6())
            .border_1()
            .border_color(t.line_strong)
            .bg(t.bg)
            .overflow_hidden()
            .tooltip(move |_, cx| {
                crate::widgets::Tip::view(
                    format!(
                        "Size in points, {} to {} (usually {})",
                        shown_size(least),
                        shown_size(most),
                        shown_size(usual)
                    )
                    .into(),
                    cx,
                )
            })
            .child(div().flex_1().min_w_0().child(field.clone()))
            .child(
                div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_l_1()
                    .border_color(t.line_strong)
                    .child(arrow(true, cx))
                    .child(div().h(px(1.)).w_full().bg(t.line_strong))
                    .child(arrow(false, cx)),
            )
            .into_any_element()
    }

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

    /// The two rows of Settings > General's Fonts: what each is, a button showing it, and its
    /// size.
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
                        .named(gpui::Role::ComboBox, words)
                        .reached()
                        .aria_value(shown.clone())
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
        let sized = |which: Which, words, now: &str, cx: &mut Context<Self>| {
            row(which, words, now, cx).child(self.size_box(which, cx))
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(sized(Which::Ui, "The app", &p.ui_font, cx))
            .child(sized(Which::Code, "The code editor", &p.code_font, cx))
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
                .named(
                    gpui::Role::MenuItemRadio,
                    name.clone().unwrap_or(usual.clone()),
                )
                .reached()
                .aria_toggled(on.into())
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
                        .role(gpui::Role::Menu)
                        .occlude()
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .wheel_on_axis()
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

#[cfg(test)]
mod tests {
    use super::{shown_size, typed_size};

    #[test]
    fn a_size_is_typed_within_its_range() {
        let r = (9., 13., 24.);
        assert_eq!(typed_size("14", r), Some(14.));
        assert_eq!(typed_size(" 12.5 pt", r), Some(12.5));
        assert_eq!(typed_size("12.3", r), Some(12.5));
        assert_eq!(typed_size("8", r), None);
        assert_eq!(typed_size("30", r), None);
        assert_eq!(typed_size("", r), None);
        assert_eq!(typed_size("big", r), None);
        assert_eq!(shown_size(13.), "13");
        assert_eq!(shown_size(12.5), "12.5");
    }
}
