//! The side panel (Pages, Contents, Search, Info), and the menus.

use super::*;
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;

impl PdfView {
    /// A click on a side panel's button: on the one showing, closes the panel; on another, shows
    /// that in it.
    pub(super) fn show_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if self.outline_on && self.side == side {
            self.outline_on = false;
        } else if side == Side::Search {
            self.open_find(window, cx);
        } else {
            self.outline_on = true;
            self.side = side;
            if side == Side::Info {
                self.want_info(cx);
            }
        }
        cx.notify();
    }

    /// The Info panel's rows, read when it's first shown.
    pub(super) fn want_info(&mut self, cx: &mut Context<Self>) {
        if self.info.is_some() {
            return;
        }
        self.info = Some(Err(String::new()));
        let src = self.src.clone();
        let key = src.key.clone();
        cx.spawn(async move |this, cx| {
            let info = cx
                .background_executor()
                .spawn(async move { src.doc().map(|d| pdf::info(&d)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.src.key != key {
                    return;
                }
                this.info = Some(info);
                cx.notify();
            });
        })
        .detach();
    }

    /// The Info panel: what the PDF says about itself.
    pub(super) fn info_list(&self, t: crate::theme::Theme) -> gpui::AnyElement {
        let note = |s: String| {
            div()
                .px_2()
                .text_xs()
                .text_color(t.subtle)
                .child(s)
                .into_any_element()
        };
        match &self.info {
            None => note(String::new()),
            Some(Err(e)) if e.is_empty() => note("Reading…".into()),
            Some(Err(e)) => note(format!("Couldn't read its info: {e}")),
            Some(Ok(i)) => {
                let mut col = div().px_2().flex().flex_col().gap_1().text_xs();
                for (k, v) in i.rows() {
                    col = col.child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_color(t.muted).child(k))
                            .child(div().text_color(t.text).child(v)),
                    );
                }
                if !i.attachments.is_empty() {
                    col = col.child(div().pt_2().text_color(t.muted).child("Attached files"));
                    for (name, size) in &i.attachments {
                        col = col.child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .child(div().flex_1().child(name.clone()))
                                .child(
                                    div()
                                        .text_color(t.subtle)
                                        .child(crate::folder::human_size(*size)),
                                ),
                        );
                    }
                }
                col.into_any_element()
            }
        }
    }

    /// The side panel: what its button in the bar (Pages, Contents, Search or Info) lists.
    pub(super) fn side_panel(
        &self,
        t: crate::theme::Theme,
        find: Option<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let col = div()
            .id("pdf-contents")
            .w_full()
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(t.line)
            .py_1();
        match self.side {
            Side::Pages => self.pages_panel(col, t, cx),
            Side::Info => col.child(
                div()
                    .id("pdf-info")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .wheel_on_axis()
                    .child(self.info_list(t))
                    .scrollbars(),
            ),
            Side::Search => col.children(find).child(
                div()
                    .id("pdf-search")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .wheel_on_axis()
                    .child(self.search_list(t, cx))
                    .scrollbars(),
            ),
            Side::Contents => self.contents_list(col, t, cx),
        }
    }

    /// The Contents panel: the headings, each with its page. Only those in view are made.
    fn contents_list(
        &self,
        mut col: gpui::Stateful<gpui::Div>,
        t: crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        col = col.children(self.edit_bar(t, cx));
        if let outline::Edit::On(d) = &self.edit {
            if d.items.is_empty() {
                col = col.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(t.subtle)
                        .child("No headings yet. Go to a page and add one."),
                );
            }
            return col.child(self.edit_list(d, cx));
        }
        if self.outline.is_empty() {
            col = col.child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(t.subtle)
                    .child("This PDF has no contents."),
            );
        }
        col.child(
            uniform_list(
                "pdf-headings",
                self.outline.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    let t = theme(cx);
                    range
                        .filter_map(|k| {
                            let h = this.outline.get(k)?;
                            let page = h.page;
                            let indent = 8.0 + (h.level.saturating_sub(1)) as f32 * 12.0;
                            let title = SharedString::from(h.title.clone());
                            let tip = title.clone();
                            Some(
                                div()
                                    .id(("heading", k))
                                    .w_full()
                                    .h(px(HEADING_H))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .pl(px(indent))
                                    .pr_2()
                                    .text_xs()
                                    .hover(|s| s.bg(t.hover))
                                    .child(div().flex_1().min_w_0().truncate().child(title))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(t.subtle)
                                            .child(page.to_string()),
                                    )
                                    .tooltip(move |_, cx| {
                                        crate::widgets::Tip::view(tip.clone(), cx)
                                    })
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.go_page(page, cx)),
                                    ),
                            )
                        })
                        .collect()
                }),
            )
            .flex_1()
            .min_h_0()
            .scrollbars(),
        )
    }

    /// The Search panel: the matches page by page, each with the text round it, `listed` at a time.
    fn search_list(&self, t: crate::theme::Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let note = |s: &str| {
            div()
                .px_2()
                .text_xs()
                .text_color(t.subtle)
                .child(s.to_string())
                .into_any_element()
        };
        if self.query.is_none() {
            return note("Find text to list the matches here.");
        }
        if self.total == 0 {
            return note("No matches.");
        }
        let mut col = div().flex().flex_col().text_xs();
        let mut base = 0;
        let mut shown = 0;
        'pages: for h in &self.hits {
            let mut head = false;
            for (j, sn) in h.snippets.iter().take(h.count).enumerate() {
                if shown >= self.listed {
                    break 'pages;
                }
                if !head {
                    head = true;
                    col = col.child(
                        div()
                            .px_2()
                            .pt_1()
                            .text_color(t.muted)
                            .child(format!("Page {} ({})", h.page, h.count)),
                    );
                }
                let k = base + j;
                let on = self.cur == Some(k);
                col = col.child(
                    div()
                        .id(("pdf-hit", k))
                        .px_2()
                        .py_0p5()
                        .flex()
                        .flex_row()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .when(on, |d| d.bg(t.selected))
                        .hover(|s| s.bg(t.hover))
                        .child(div().text_color(t.muted).child(sn.before.clone()))
                        .child(div().text_color(t.accent).child(sn.text.clone()))
                        .child(div().text_color(t.muted).child(sn.after.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| this.goto_match(k, cx))),
                );
                shown += 1;
            }
            base += h.count;
        }
        let listable: usize = self
            .hits
            .iter()
            .map(|h| h.snippets.len().min(h.count))
            .sum();
        if listable > shown {
            col = col.child(
                div()
                    .id("pdf-hits-more")
                    .mx_2()
                    .my_1()
                    .px_2()
                    .py_0p5()
                    .rounded(crate::theme::size::r6())
                    .text_color(t.accent)
                    .hover(|s| s.bg(t.hover))
                    .child(format!("Show more ({} more)", listable - shown))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.listed += MATCHES_AT_ONCE;
                        cx.notify();
                    })),
            );
        }
        col.into_any_element()
    }

    /// The menu open at the pointer, if any.
    pub(super) fn menu_view(
        &self,
        t: crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        use crate::widgets::{menu_box, menu_item, separator};
        let (at, kind) = self.menu?;
        let mac = crate::pane::keys;
        let body = match kind {
            Menu::Text => {
                let selected = self.sel_range().is_some_and(|(a, b)| a != b);
                menu_box(t)
                    .child(menu_item(
                        "pdf-menu-copy",
                        Icon::Copy,
                        "Copy",
                        mac("⌘C", "Ctrl+C"),
                        selected,
                        t,
                        cx.listener(|this, _, window, cx| {
                            this.menu = None;
                            this.copy_text(&CopyText, window, cx);
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "pdf-menu-all",
                        Icon::Contents,
                        "Select all",
                        mac("⌘A", "Ctrl+A"),
                        true,
                        t,
                        cx.listener(|this, _, window, cx| {
                            this.menu = None;
                            this.thumbs.keys = false;
                            this.select_all(&SelectAllText, window, cx);
                        }),
                    ))
                    // The bar's own, which a narrow reader leaves out of it.
                    .child(separator(t))
                    .child(menu_item(
                        "pdf-menu-turn-left",
                        Icon::TurnLeft,
                        "Turn left",
                        "",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            this.turn(3, cx);
                        }),
                    ))
                    .child(menu_item(
                        "pdf-menu-turn-right",
                        Icon::TurnRight,
                        "Turn right",
                        "",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            this.turn(1, cx);
                        }),
                    ))
                    .child(separator(t))
                    .child(menu_item(
                        "pdf-menu-night",
                        if crate::settings::prefs_ref(cx).pdf_night {
                            Icon::Check
                        } else {
                            Icon::Night
                        },
                        "Night: light pages on dark",
                        "",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            this.flip_night(cx);
                        }),
                    ))
            }
            Menu::Zoom => {
                let item = |id: &'static str,
                            ic: Icon,
                            label: &'static str,
                            keys: &'static str,
                            on: bool,
                            z: Zoom,
                            cx: &mut Context<Self>| {
                    menu_item(
                        id,
                        if on { Icon::Check } else { ic },
                        label,
                        keys,
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            this.set_zoom(z, cx);
                        }),
                    )
                };
                menu_box(t)
                    .child(item(
                        "pdf-menu-width",
                        Icon::FitWidth,
                        "Fit width",
                        mac("⇧⌘+", "Ctrl+Shift+Plus"),
                        self.zoom == Zoom::Width,
                        Zoom::Width,
                        cx,
                    ))
                    .child(item(
                        "pdf-menu-page",
                        Icon::FitPage,
                        "Fit page",
                        mac("⇧⌘−", "Ctrl+Shift+Minus"),
                        self.zoom == Zoom::Page,
                        Zoom::Page,
                        cx,
                    ))
                    .child(item(
                        "pdf-menu-actual",
                        Icon::ActualSize,
                        "Actual size",
                        mac("⌘0", "Ctrl+0"),
                        self.zoom == Zoom::Scale(ACTUAL),
                        Zoom::Scale(ACTUAL),
                        cx,
                    ))
            }
        };
        Some(
            deferred(
                anchored()
                    .position(at)
                    .snap_to_window()
                    .child(
                        body.occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.menu = None;
                                cx.notify();
                            })),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

impl PdfView {
    /// Keeps the page box on the page in view while it isn't being typed in, and selects it
    /// all as it gets the keyboard, so a number typed replaces it.
    pub(super) fn show_page(&mut self, now: usize, window: &Window, cx: &mut Context<Self>) {
        let focused = self.page_field.read(cx).focused(window);
        if focused && !self.page_focused {
            self.page_field.update(cx, |f, cx| f.choose_all(cx));
        }
        self.page_focused = focused;
        let shown = now.to_string();
        if !focused && self.page_field.read(cx).text() != shown {
            self.page_field.update(cx, |f, cx| f.set_text(&shown, cx));
        }
    }

    /// The outline's heading the page `now` is under: the last that starts on it or before.
    fn heading_at(&self, now: usize) -> Option<usize> {
        let mut best: Option<usize> = None;
        for (k, h) in self.outline.iter().enumerate() {
            if h.page <= now && best.is_none_or(|b| h.page >= self.outline[b].page) {
                best = Some(k);
            }
        }
        best
    }

    /// In the bar: the heading of the page in view, which opens the outline's menu to go to
    /// another, as the EPUB preview's chapter name does. Nothing for a PDF with no outline.
    pub(super) fn chapter_place(
        &self,
        now: usize,
        t: crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        if self.outline.is_empty() {
            return None;
        }
        let at = self.heading_at(now);
        let place = at.map_or("Contents".to_string(), |k| self.outline[k].title.clone());
        Some(
            div()
                .id("pdf-place")
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_1p5()
                .py_0p5()
                .rounded(crate::theme::size::r6())
                .text_xs()
                .text_color(t.muted)
                .cursor_pointer()
                .hover(|s| s.bg(t.hover).text_color(t.text))
                .tooltip(|_, cx| crate::widgets::Tip::view("Go to a chapter".into(), cx))
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    this.chapter_menu = match this.chapter_menu {
                        Some(_) => None,
                        None => {
                            this.chapter_menu_scroll.scroll_to_item(at.unwrap_or(0));
                            Some(crate::widgets::under(&this.chapter_spot, ev.position()))
                        }
                    };
                    cx.notify();
                }))
                .child(crate::widgets::track(&self.chapter_spot))
                .child(crate::widgets::sized_icon(Icon::Down, 10., t.muted).flex_none())
                .child(div().min_w_0().truncate().child(place)),
        )
    }

    /// The outline's menu: the headings indented by level with their pages, the one the page
    /// in view is under marked.
    pub(super) fn chapter_menu_view(
        &self,
        now: usize,
        t: crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let at = self.chapter_menu?;
        let current = self.heading_at(now);
        let menu = crate::widgets::menu_box(t)
            .id("pdf-chapter-menu")
            .role(gpui::Role::Menu)
            .max_w(px(420.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .wheel_on_axis()
            .track_scroll(&self.chapter_menu_scroll)
            .occlude()
            .children(self.outline.iter().enumerate().map(|(k, h)| {
                let page = h.page;
                div()
                    .id(("pdf-menu-heading", k))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .pl(px(10. * h.level.saturating_sub(1) as f32 + 8.))
                    .pr_2()
                    .py_0p5()
                    .rounded(crate::theme::size::r6())
                    .text_sm()
                    .cursor_pointer()
                    .when(current == Some(k), |d| {
                        d.bg(t.selected).font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .hover(|s| s.bg(t.hover))
                    .child(div().flex_1().min_w_0().truncate().child(h.title.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(t.subtle)
                            .child(page.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.chapter_menu = None;
                        this.go_page(page, cx)
                    }))
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.chapter_menu = None;
                cx.notify();
            }));
        Some(deferred(anchored().position(at).snap_to_window().child(
            crate::scrollbar::div_with(menu, &self.chapter_menu_scroll),
        )))
    }
}
