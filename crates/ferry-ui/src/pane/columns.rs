//! The list's columns: the header, their order, widths and cells.

use super::*;

/// The list's columns besides Name, as the header's menu lists them.
pub(super) const LIST_COLS: [(&str, &str); 3] =
    [("kind", "Kind"), ("date", "Modified"), ("size", "Size")];

/// A group's heading in the list (row `ix`), with how many are in it: a click opens or closes
/// the group, ⌥ (Alt elsewhere) every group.
pub(super) fn head_row(
    ix: usize,
    name: String,
    count: usize,
    open: bool,
    cx: &mut Context<Pane>,
) -> gpui::AnyElement {
    let t = theme(cx);
    let group = name.clone();
    div()
        .w_full()
        .h(px(row_h()))
        .px_1p5()
        .child(
            div()
                .id(("group", ix))
                .size_full()
                .px_1p5()
                .flex()
                .flex_row()
                .items_end()
                .pb_1()
                .gap_1()
                .text_xs()
                .rounded(crate::theme::size::r8())
                .cursor_pointer()
                .hover(|s| s.bg(t.hover))
                .child(
                    div()
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::widgets::sized_icon(
                            if open { Icon::ChevDown } else { Icon::Forward },
                            12.,
                            t.muted,
                        )),
                )
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(name),
                )
                .child(div().text_color(t.subtle).child(grouped(count as u64)))
                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                    // The end of a rectangle drawn from here, not a click.
                    if this.banding() {
                        return;
                    }
                    this.toggle_group(group.clone(), ev.modifiers().alt, cx)
                })),
        )
        .into_any_element()
}

/// The list's columns after the name, by key, with their widths before any is dragged; their names are in
/// `LIST_COLS`.
pub(super) const COL_WIDTHS: [(&str, f32); 3] =
    [("kind", KIND_W), ("date", DATE_W), ("size", SIZE_W)];
/// The narrowest and widest a column is dragged to.
pub(super) const COL_MIN: f32 = 50.0;

/// The narrowest column `key` is dragged to: a size ("341.8 KB") is no use cut, so the Size
/// column keeps the room it starts with.
pub(super) fn col_min(key: &str) -> f32 {
    if key == "size" {
        SIZE_W
    } else {
        COL_MIN
    }
}
pub(super) const COL_MAX: f32 = 400.0;

/// The columns in the order dragged to (`stored`), then any it doesn't name.
pub(super) fn list_order(stored: &[String]) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = vec![];
    for k in stored {
        if let Some(c) = LIST_COLS.iter().find(|c| c.0 == k) {
            if !v.contains(&c.0) {
                v.push(c.0);
            }
        }
    }
    v.extend(
        LIST_COLS
            .iter()
            .map(|c| c.0)
            .filter(|k| !v.contains(k))
            .collect::<Vec<_>>(),
    );
    v
}

/// Column `key`'s width: as dragged, or its default.
pub(super) fn col_w(p: &crate::settings::Prefs, key: &str) -> f32 {
    p.list_w
        .get(key)
        .copied()
        .or_else(|| COL_WIDTHS.iter().find(|c| c.0 == key).map(|c| c.1))
        .unwrap_or(KIND_W)
        .clamp(col_min(key), COL_MAX)
}

/// A column header being dragged to another place: its key and label.
#[derive(Clone)]
pub(super) struct DraggedCol(pub(super) &'static str, pub(super) &'static str);

impl Render for DraggedCol {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px_2()
            .py_0p5()
            .rounded(crate::theme::size::r4())
            .bg(t.overlay)
            .shadow(t.floating())
            .text_xs()
            .text_color(t.text)
            .child(self.1)
    }
}

/// A column's left edge being dragged (`Pane::resizing` says which).
pub(super) struct ColResize;

/// Shows a hidden column or hides a shown one.
pub(super) fn toggle_col(hidden: &mut BTreeSet<String>, key: &str) {
    if !hidden.remove(key) {
        hidden.insert(key.to_string());
    }
}

pub(super) fn cell(text: String, w: f32, t: Theme) -> impl IntoElement {
    div()
        .w(px(w))
        .flex_none()
        .px_2()
        .flex()
        .text_color(t.muted)
        // Cut with an ellipsis at the width it's drawn at (`truncate` clips a letter instead).
        .child(crate::fitted::fitted(text, 0))
}
