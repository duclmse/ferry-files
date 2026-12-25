//! The side panels: the chapters, the book's details, and the chapter menu.

use super::*;
use crate::scrollbar::WheelOnAxis;

impl EpubPeek {
    /// The chapters, indented as the contents are, the one shown marked.
    pub(super) fn chapters_panel(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        crate::scrollbar::div_with(
            div()
                .id("epub-chapters")
                .size_full()
                .overflow_y_scroll()
                .wheel_on_axis()
                .track_scroll(&self.chapters_scroll)
                .border_r_1()
                .border_color(t.line)
                .px_1()
                .py_1()
                .children(self.chapters.iter().enumerate().map(|(i, ch)| {
                    let on = self.at == Some(i);
                    div()
                        .id(("epub-chapter", i))
                        .pl(px(10. * ch.depth.saturating_sub(1) as f32 + 8.))
                        .pr_2()
                        .py_0p5()
                        .rounded(crate::theme::size::r6())
                        .text_sm()
                        .truncate()
                        .cursor_pointer()
                        .when(on, |d| {
                            d.bg(t.selected).font_weight(gpui::FontWeight::MEDIUM)
                        })
                        .hover(|s| s.bg(t.hover))
                        .child(if ch.label.is_empty() {
                            ch.path.clone()
                        } else {
                            ch.label.clone()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.show(Some(i), cx)))
                })),
            &self.chapters_scroll,
        )
    }

    /// The Info panel: the book's details, as its package document gives them, and the file's.
    pub(super) fn info_panel(&self, t: Theme) -> impl IntoElement {
        let m = &self.meta;
        let rows: Vec<(&str, String)> = [
            ("Title", m.title.clone()),
            (
                if m.creators.len() > 1 {
                    "Authors"
                } else {
                    "Author"
                },
                m.creators.join(", "),
            ),
            ("Language", m.language.clone()),
            ("Publisher", m.publisher.clone()),
            ("Date", m.date.clone()),
            ("Identifier", m.identifier.clone()),
            ("Subjects", m.subjects.join(", ")),
            ("Description", m.description.clone()),
            ("Chapters", self.chapters.len().to_string()),
            ("Size", crate::folder::human_size(self.size)),
        ]
        .into_iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .collect();
        div()
            .id("epub-info")
            .size_full()
            .overflow_y_scroll()
            .wheel_on_axis()
            .border_r_1()
            .border_color(t.line)
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .children(rows.into_iter().map(|(k, v)| {
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_color(t.muted).child(k))
                    .child(div().text_color(t.text).child(v))
            }))
            .scrollbars()
    }

    /// The chapters' menu, from a click on the chapter's name: the cover and contents, then
    /// the chapters indented as the contents are, the one shown marked.
    pub(super) fn chapter_menu_view(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let at = self.chapter_menu?;
        let row = |id: (&'static str, usize), depth: usize, on: bool, label: String| {
            div()
                .id(id)
                // Kept its height: in the menu's scrolled column, a row that hides its overflow
                // would be squeezed to fit.
                .flex_none()
                .pl(px(10. * depth as f32 + 8.))
                .pr_2()
                .py_0p5()
                .rounded(crate::theme::size::r6())
                .text_sm()
                .truncate()
                .cursor_pointer()
                .when(on, |d| {
                    d.bg(t.selected).font_weight(gpui::FontWeight::MEDIUM)
                })
                .hover(|s| s.bg(t.hover))
                .child(label)
        };
        let menu = crate::widgets::menu_box(t)
            .id("epub-chapter-menu")
            .role(gpui::Role::Menu)
            .max_w(px(420.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .wheel_on_axis()
            .track_scroll(&self.chapter_menu_scroll)
            .occlude()
            .child(
                row(
                    ("epub-menu-cover", 0),
                    0,
                    self.at.is_none(),
                    "Cover and contents".into(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.chapter_menu = None;
                    this.show(None, cx)
                })),
            )
            .children(self.chapters.iter().enumerate().map(|(i, ch)| {
                let label = if ch.label.is_empty() {
                    ch.path.clone()
                } else {
                    ch.label.clone()
                };
                row(
                    ("epub-menu-ch", i),
                    ch.depth.saturating_sub(1),
                    self.at == Some(i),
                    label,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.chapter_menu = None;
                    this.land_end = false;
                    this.show(Some(i), cx)
                }))
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.chapter_menu = None;
                cx.notify();
            }));
        Some(gpui::deferred(
            gpui::anchored()
                .position(at)
                .snap_to_window()
                .child(crate::scrollbar::div_with(menu, &self.chapter_menu_scroll)),
        ))
    }
}
