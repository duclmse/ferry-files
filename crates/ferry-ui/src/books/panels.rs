//! The panel for the mode picked (Read, Source, Info), the side panel beside it
//! (Contents, Find and replace), and the Save button's menu.

use super::*;
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;

impl BookView {
    pub(super) fn body(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let heading = |words: &'static str| {
            div()
                .pt_4()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(words)
        };
        match self.mode {
            Mode::Source => match &self.editor {
                Some((ed, _)) => div().size_full().child(ed.clone()).into_any_element(),
                None => div().p_4().child("No chapter.").into_any_element(),
            },
            Mode::Read => self.read_view(t.dark, cx),
            Mode::Info => crate::text_field::tab_between(
                div(),
                self.meta.iter().map(|(_, f)| f.clone()).collect(),
            )
            .id("book-info")
            .size_full()
            .overflow_y_scroll()
            .wheel_on_axis()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(heading("Check").pt_0())
                    .child(div().flex_1())
                    .child(word_button(
                        "book-check",
                        None,
                        "Check again",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.issues = this.book.as_ref().map(|b| b.borrow().check());
                            cx.notify();
                        }),
                    )),
            )
            .children(match &self.issues {
                Some(v) if v.is_empty() => vec![
                    div()
                        .text_color(t.ok)
                        .child("Nothing wrong found.")
                        .into_any_element(),
                ],
                Some(v) => v
                    .iter()
                    .map(|i| {
                        div()
                            .text_color(if i.serious { t.danger } else { t.text })
                            .child(i.text.clone())
                            .into_any_element()
                    })
                    .collect(),
                None => vec![],
            })
            .child(heading("Details"))
            .children(self.meta.iter().map(|(label, f)| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(t.muted).child(*label))
                    .child(f.clone())
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .child("A book needs a title, a language and an identifier (marked *)."),
            )
            .child(
                div()
                    .pt_2()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(word_button(
                        "meta-apply",
                        None,
                        "Change",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.apply_meta(cx)),
                    ))
                    .child(crate::widgets::danger_word_button(
                        "meta-discard",
                        None,
                        "Discard",
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.note = None;
                            this.open_meta(cx);
                            cx.notify();
                        }),
                    )),
            )
            .child(heading("Cover"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .items_start()
                    .child(match self.cover.clone() {
                        Some(c) => gpui::img(c.source())
                            .w(px(120.))
                            .max_h(px(180.))
                            .object_fit(gpui::ObjectFit::Contain)
                            .into_any_element(),
                        None => div()
                            .w(px(120.))
                            .h(px(160.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(crate::theme::size::r6())
                            .border_1()
                            .border_color(t.line_strong)
                            .text_xs()
                            .text_color(t.muted)
                            .child("No cover image")
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().text_xs().text_color(t.muted).child(format!(
                                "Pick an image on {} (JPEG, PNG, GIF, WebP or SVG).",
                                ferry_core::platform::COMPUTER
                            )))
                            .child(div().child(word_button(
                                "book-cover",
                                None,
                                if self.has_cover {
                                    "Replace cover…"
                                } else {
                                    "Add a cover…"
                                },
                                false,
                                t,
                                cx.listener(|this, _, _, cx| this.pick_cover(cx)),
                            )))
                            .when(self.has_cover, |d| {
                                d.child(div().child(word_button(
                                    "book-cover-remove",
                                    None,
                                    "Remove cover",
                                    false,
                                    t,
                                    cx.listener(|this, _, _, cx| this.remove_cover(cx)),
                                )))
                            }),
                    ),
            )
            .child(heading("Package"))
            .children(self.stats.clone().map(|s| {
                let row = |k: &'static str, v: String| {
                    div()
                        .flex()
                        .flex_row()
                        .gap_3()
                        .child(div().w(px(120.)).text_color(t.muted).child(k))
                        .child(div().flex_1().min_w_0().child(v))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_sm()
                    .child(row(
                        "EPUB version",
                        if s.version.is_empty() {
                            "unknown".into()
                        } else {
                            s.version
                        },
                    ))
                    .child(row("Chapters", s.chapters.to_string()))
                    .child(row(
                        "Files",
                        format!("{} ({})", s.files, crate::folder::human_size(s.bytes)),
                    ))
                    .child(row("Images", s.images.to_string()))
                    .child(row("Stylesheets", s.styles.to_string()))
                    .child(row("Fonts", s.fonts.to_string()))
                    .child(row(
                        "Where",
                        ferry_core::platform::shown_on(self.dev.kind(), &self.path),
                    ))
            }))
            .scrollbars()
            .into_any_element(),
        }
    }

    /// The side panel: the one picked by the bar's Contents and Find.
    pub(super) fn pane_view(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        div()
            .id("book-pane")
            .w_full()
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(t.line)
            .child(div().flex_1().min_h_0().child(match self.pane {
                Pane::Contents => self.contents_view(window, cx),
                Pane::Find => self.find_view(window, cx),
            }))
            .into_any_element()
    }

    /// The Save button's menu: save, or save a copy on the computer.
    pub(super) fn save_menu_view(
        &self,
        t: crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let at = self.save_menu?;
        let dirty = self.dirty(cx);
        let menu = crate::widgets::menu_box(t)
            .id("book-save-menu")
            .role(gpui::Role::Menu)
            .occlude()
            .child(crate::widgets::menu_item(
                "book-save-item",
                Icon::Save,
                "Save",
                "⌘S",
                dirty,
                t,
                cx.listener(|this, _, _, cx| {
                    this.save_menu = None;
                    this.save(cx)
                }),
            ))
            .child(crate::widgets::menu_item(
                "book-copy-item",
                Icon::Export,
                format!("Save a copy on {}…", ferry_core::platform::COMPUTER),
                "",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    this.save_menu = None;
                    this.save_copy(cx)
                }),
            ))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.save_menu = None;
                cx.notify();
            }));
        Some(gpui::deferred(
            gpui::anchored().position(at).snap_to_window().child(menu),
        ))
    }

    /// The chapter chooser's list: every chapter, indented as the contents nest it, this one
    /// marked.
    pub(super) fn chapter_menu_view(
        &self,
        t: crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let at = self.chapter_menu?;
        let rows = self.chapters.iter().enumerate().map(|(i, c)| {
            let here = i == self.at;
            let label = if c.label.is_empty() {
                ferry_core::device::basename(&c.path).to_string()
            } else {
                c.label.clone()
            };
            div()
                .id(("book-chapter", i))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .pl(px(8. + 14. * c.depth.saturating_sub(1).min(4) as f32))
                .h(px(crate::theme::size::CTL_MD))
                .rounded(crate::theme::size::r8())
                .text_color(if here { t.accent } else { t.text })
                .when(here, |d| d.bg(t.hover))
                .hover(|s| s.bg(t.hover_strong))
                .active(|s| s.bg(t.line_strong))
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                // The whole name, which the row may cut short.
                .tooltip({
                    let label: gpui::SharedString = label.into();
                    move |_, cx| crate::widgets::Tip::view(label.clone(), cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.chapter_menu = None;
                    this.show(i, cx);
                    cx.notify();
                }))
        });
        let menu = crate::widgets::menu_box(t)
            .id("book-chapter-menu")
            .role(gpui::Role::Menu)
            .occlude()
            .w(px(320.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .wheel_on_axis()
            .children(rows)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.chapter_menu = None;
                cx.notify();
            }));
        Some(gpui::deferred(
            gpui::anchored().position(at).snap_to_window().child(menu),
        ))
    }

    /// The matches listed, under a heading for each chapter (its name and how many it has).
    /// A match's Replace shows over its row's end under the mouse, so the words keep the
    /// row's width.
    fn hit_rows(&self, open: bool, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme(cx);
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for h in &self.hits {
            *counts.entry(h.path.as_str()).or_default() += 1;
        }
        let mut rows = vec![];
        let mut last: Option<&str> = None;
        for (i, h) in self.hits.iter().take(self.hits_shown).enumerate() {
            if last != Some(h.path.as_str()) {
                last = Some(h.path.as_str());
                let (path, n) = (h.path.clone(), counts.get(h.path.as_str()).copied());
                rows.push(
                    div()
                        .id(("book-hit-chapter", i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_1()
                        .pt_2()
                        .pb_1()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(div().flex_1().min_w_0().truncate().child(h.label.clone()))
                        .child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .rounded(crate::theme::size::r8())
                                .bg(t.hover)
                                .child(format!("{}", n.unwrap_or(0))),
                        )
                        .tooltip(|_, cx| {
                            crate::widgets::Tip::view("Go to its first match".into(), cx)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_hit(&path, 0, window, cx)
                        }))
                        .into_any_element(),
                );
            }
            let (path, k) = (h.path.clone(), h.k);
            let here = path.clone();
            let kept = path.clone();
            let group: SharedString = format!("book-hit-{i}").into();
            rows.push(
                div()
                    .id(("book-hit", i))
                    .group(group.clone())
                    .relative()
                    .pl_3()
                    .pr_1()
                    .py_1()
                    .rounded(crate::theme::size::r4())
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover))
                    .child(div().truncate().child(
                        gpui::StyledText::new(h.snippet.clone()).with_highlights([(
                            h.at.clone(),
                            gpui::HighlightStyle {
                                font_weight: Some(gpui::FontWeight::BOLD),
                                color: Some(t.accent.into()),
                                ..Default::default()
                            },
                        )]),
                    ))
                    // This match alone, with what's in Replace with, or taken out of the list.
                    // The row's hover colour is see-through, so it's laid on the panel's own:
                    // the words under the buttons don't show through it.
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .rounded_r(crate::theme::size::r4())
                            .bg(t.bg)
                            .invisible()
                            .group_hover(group, |s| s.visible())
                            .child(
                                div()
                                    .h_full()
                                    .pl_1()
                                    .pr_0p5()
                                    .flex()
                                    .items_center()
                                    .rounded_r(crate::theme::size::r4())
                                    .bg(t.hover)
                                    .when(open, |d| {
                                        d.child(icon_button(
                                            ("book-hit-replace", i),
                                            Icon::Replace,
                                            "Replace this one",
                                            true,
                                            t,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.replace_hit(&here, k, cx)
                                            }),
                                        ))
                                    })
                                    .child(icon_button(
                                        ("book-hit-keep", i),
                                        Icon::Close,
                                        "Take out of the list: Replace all leaves it",
                                        true,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.keep_hit(&kept, k, cx)
                                        }),
                                    )),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_hit(&path, k, window, cx)),
                    )
                    .into_any_element(),
            );
        }
        rows
    }

    /// Find and replace in the whole book, for the side panel's Find tab.
    pub(super) fn find_view(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let Some((f, r, _)) = &self.find else {
            return div().into_any_element();
        };
        let o = self.find_opts;
        let opt = |id: &'static str,
                   glyph: &'static str,
                   label: &'static str,
                   on: bool,
                   flip: fn(&mut FindOpts, &mut bool)| {
            toggle_button(
                id,
                glyph,
                label,
                on,
                t,
                cx.listener(move |this, _, _, cx| this.set_find_opt(flip, cx)),
            )
        };
        let open = self.replace_open;
        // Tab goes between the two boxes while both show.
        let fields = if open {
            vec![f.clone(), r.clone()]
        } else {
            vec![f.clone()]
        };
        // The chevron before Find shows or hides Replace with, as in the code editor; it's as
        // tall as the boxes beside it, one or both.
        let toggle = div()
            .id("book-toggle-replace")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(12.))
            .rounded(crate::theme::size::r4())
            .child(crate::widgets::sized_icon(
                if open { Icon::Down } else { Icon::Right },
                12.,
                t.muted,
            ))
            .hover(|s| s.bg(t.hover_strong))
            .tooltip(move |_, cx| {
                crate::widgets::Tip::view(if open { "Hide replace" } else { "Replace" }.into(), cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_replace(window, cx)));
        let find_box = crate::widgets::field_box(f, window, cx)
            .flex_1()
            .min_w_0()
            .child(opt("book-case", "Aa", "Match case", o.case, |o, _| {
                o.case = !o.case
            }))
            .child(opt(
                "book-word",
                "ab",
                "Match whole word",
                o.word,
                |o, _| o.word = !o.word,
            ))
            .child(opt(
                "book-regex",
                ".*",
                "Use regular expression",
                o.regex,
                |o, _| o.regex = !o.regex,
            ));
        // Previous and next match, as ⇧⌘G and ⌘G.
        let find_row =
            div()
                .flex()
                .flex_row()
                .gap_1()
                .child(find_box)
                .child(crate::widgets::step_stack(
                    "book-step",
                    ("Previous match (⇧⌘G)", "Next match (⌘G)"),
                    !self.hits.is_empty(),
                    t,
                    cx.listener(|this, _, _, cx| this.step_mark(-1, cx)),
                    cx.listener(|this, _, _, cx| this.step_mark(1, cx)),
                ));
        let replace_row = open.then(|| {
            div()
                .flex()
                .flex_row()
                .gap_1()
                .items_center()
                .child(
                    crate::widgets::field_box(r, window, cx)
                        .flex_1()
                        .min_w_0()
                        .child(opt(
                            "book-keep",
                            "AB",
                            "Preserve case: Foo becomes Bar, FOO becomes BAR",
                            self.keep_case,
                            |_, k| *k = !*k,
                        )),
                )
                .child(icon_button(
                    "book-replace",
                    Icon::ReplaceAll,
                    "Replace all",
                    !self.hits.is_empty(),
                    t,
                    cx.listener(|this, _, _, cx| this.ask_replace_all(cx)),
                ))
        });
        crate::text_field::tab_between(div(), fields)
            .size_full()
            .flex()
            .flex_col()
            .px_1()
            .pt_1()
            .pb_1()
            .gap_1p5()
            // Not centred: the chevron stretches down beside both rows.
            .child(
                div().flex().flex_row().gap_0p5().child(toggle).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(find_row)
                        .children(replace_row),
                ),
            )
            .when(self.confirm_all, |d| {
                let (what, with) = self
                    .query(cx)
                    .map_or((String::new(), String::new()), |(q, w)| (q.find, w));
                d.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(crate::theme::size::r8())
                        .bg(t.hover)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(
                            match self.kept.len() {
                                0 => format!(
                                    "Replace every “{what}” with “{with}” in all chapters?"
                                ),
                                n => format!(
                                    "Replace every “{what}” with “{with}” in all chapters, but \
                                     the {n} taken out of the list?"
                                ),
                            },
                        ))
                        .child(word_button(
                            "book-replace-no",
                            None,
                            "Cancel",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.confirm_all = false;
                                cx.notify();
                            }),
                        ))
                        .child(word_button(
                            "book-replace-yes",
                            None,
                            "Replace all",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.replace_all(cx)),
                        )),
                )
            })
            .when(!self.skipped.is_empty(), |d| {
                d.child(div().text_xs().text_color(t.danger).child(format!(
                    "Not searched, because their XHTML is broken: {}. Fix them in Edit the chapter.",
                    self.skipped.join(", ")
                )))
            })
            .child(
                div()
                    .id("book-hits")
                    .flex_1()
                    .overflow_y_scroll().wheel_on_axis()
                    .flex()
                    .flex_col()
                    .children(self.hit_rows(open, cx))
                    .when(self.hits.len() > self.hits_shown, |d| {
                        d.child(div().py_2().child(word_button(
                            "book-hits-more",
                            None,
                            format!(
                                "Show more ({} not listed)",
                                self.hits.len() - self.hits_shown
                            ),
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.hits_shown += HITS_SHOWN;
                                cx.notify();
                            }),
                        )))
                    }).scrollbars(),
            )
            .into_any_element()
    }
}
