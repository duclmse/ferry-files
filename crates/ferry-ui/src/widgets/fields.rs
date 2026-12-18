//! Text boxes drawn around a field: search boxes and the boxes beside them.

use super::*;

/// A search field in a box drawn around it: the magnifier, the field (made with
/// `TextField::set_bare`), then whatever the caller adds, its options (`toggle_button`s) first.
/// Edged in the accent while it has the keyboard, in red when what's typed can't be used.
pub fn search_box(
    field: &gpui::Entity<crate::text_field::TextField>,
    bad: bool,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    boxed_field(field, Some(Icon::Search), bad, window, cx)
}

/// The same box without the magnifier, for a field that goes with a search (Replace with).
pub fn field_box(
    field: &gpui::Entity<crate::text_field::TextField>,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    boxed_field(field, None, false, window, cx)
}

pub(super) fn boxed_field(
    field: &gpui::Entity<crate::text_field::TextField>,
    lead: Option<Icon>,
    bad: bool,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let t = theme(cx);
    let edge = if bad {
        t.danger
    } else if field.read(cx).focused(window) {
        t.accent
    } else {
        t.line_strong
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .h(px(size::CTL_MD))
        // The field keeps 8 px inside itself, so without an icon before it the words start as
        // far in as a plain field's, not twice that.
        .when(lead.is_some(), |d| d.pl_2())
        .pr_1()
        .gap_0p5()
        .bg(t.bg)
        .border_1()
        .border_color(edge)
        .rounded(size::r8())
        .children(lead.map(|i| icon(i, t.muted)))
        .child(div().flex_1().min_w_0().child(field.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_field::TextField;
    use gpui::{Context, Entity, Render};

    struct Row(Entity<TextField>);

    impl Render for Row {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_row()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .debug_selector(|| "box".into())
                        .child(self.0.clone()),
                )
                .child(field_button(
                    "browse",
                    Some(Icon::Folder),
                    "Browse…",
                    theme(cx),
                    |_, _, _| {},
                ))
        }
    }

    /// Browse… beside a text box is as tall as the box, not a button's usual height.
    #[gpui::test]
    fn a_field_button_is_as_tall_as_its_box(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        let (_row, cx) = cx.add_window_view(|_, cx| Row(cx.new(|cx| TextField::new("", 0..0, cx))));
        cx.run_until_parked();
        let mut h = |id: &'static str| f32::from(cx.debug_bounds(id).unwrap().size.height);
        let (b, f) = (h("word-Browse…"), h("box"));
        assert!((b - f).abs() < 0.5, "button {b}, box {f}");
    }
}
