//! Dialogs, tick boxes, tooltips, empty states and panel labels.

use super::*;

/// A tick box, ticked or not; the row it's in takes the click.
pub fn check_box(on: bool, t: Theme) -> impl IntoElement {
    div()
        .size(px(16.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(size::r4())
        .border_1()
        .border_color(if on { t.accent } else { t.line_strong })
        .when(on, |d| {
            d.bg(t.accent).text_color(t.on_accent).text_xs().child("✓")
        })
}

/// A folder's [`check_box`] when only some of what's in it is checked.
pub fn check_box_partly(t: Theme) -> impl IntoElement {
    div()
        .size(px(16.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(size::r4())
        .border_1()
        .border_color(t.accent)
        .child(div().w(px(8.)).h(px(2.)).bg(t.accent))
}

pub struct Tip {
    text: SharedString,
}

impl Tip {
    pub fn view(text: SharedString, cx: &mut App) -> AnyView {
        cx.new(|_| Tip { text }).into()
    }
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px_2()
            .py_1()
            .rounded(size::r8())
            .text_xs()
            .bg(t.overlay)
            .text_color(t.text)
            .shadow(t.floating())
            // A long tip (a path, a whole sentence) wraps rather than crossing the window.
            .max_w(px(480.))
            .child(self.text.clone())
    }
}

/// A dialog's panel, `w` wide (420 for a question, 520 for a form): the title is 15 semibold,
/// then the content, then the buttons, Cancel first and the action last.
pub fn dialog_box(t: Theme, w: f32) -> gpui::Div {
    div()
        .w(px(w))
        .max_w_full()
        .p_5()
        .flex()
        .flex_col()
        .gap_3()
        .bg(t.overlay)
        .text_color(t.text)
        .rounded(size::r12())
        .shadow(t.dialog())
}

pub fn dialog_title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// What a view shows when it has nothing to list: a quiet icon, what's missing, what to do.
pub fn empty_state(
    i: Icon,
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    t: Theme,
) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .p_6()
        .child(sized_icon(i, 32., t.subtle))
        .child(
            div()
                .text_size(px(15.))
                .text_color(t.muted)
                .child(title.into()),
        )
        .children(hint.map(|h| {
            div()
                .max_w(px(320.))
                .text_xs()
                .text_center()
                .text_color(t.subtle)
                .child(h)
        }))
}

/// A label over a panel's part (Info, Tags): 12 semibold, quiet.
pub fn panel_label(text: impl Into<SharedString>, t: Theme) -> impl IntoElement {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.muted)
        .child(text.into())
}
