//! The panel for the mode picked (Source, Info, Check, Find…), drawn beside the chapter list.

use super::*;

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
            Mode::Contents => self.contents_view(cx),
            Mode::Read => self.read_view(t.dark, cx),
            Mode::Info => div()
                .id("book-info")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .max_w(px(640.))
                .children(self.meta.iter().map(|(label, f)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().text_color(t.muted).child(*label))
                        .child(f.clone())
                }))
                .child(div().pt_2().child(word_button(
                    "meta-apply",
                    None,
                    "Change",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.apply_meta(cx)),
                )))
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
                                .rounded_md()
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
                                    if self.cover.is_some() {
                                        "Replace cover…"
                                    } else {
                                        "Add a cover…"
                                    },
                                    false,
                                    t,
                                    cx.listener(|this, _, _, cx| this.pick_cover(cx)),
                                ))),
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
                        .child(row("Where", self.path.clone()))
                }))
                .into_any_element(),
            Mode::Check => div()
                .id("book-check")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .flex()
                .flex_col()
                .gap_1()
                .children(match &self.issues {
                    Some(v) if v.is_empty() => vec![div()
                        .text_color(t.ok)
                        .child("Nothing wrong found.")
                        .into_any_element()],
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
                .into_any_element(),
            Mode::Find => {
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
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .p_4()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .items_center()
                            .child(div().flex_1().flex().flex_col().child(f.clone()))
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
                            ))
                            .child(div().flex_1().flex().flex_col().child(r.clone()))
                            .child(opt(
                                "book-keep",
                                "AB",
                                "Preserve case: Foo becomes Bar, FOO becomes BAR",
                                self.keep_case,
                                |_, k| *k = !*k,
                            ))
                            .child(word_button(
                                "book-replace",
                                None,
                                "Replace all",
                                false,
                                t,
                                cx.listener(|this, _, _, cx| this.replace_all(cx)),
                            )),
                    )
                    .child(
                        div()
                            .id("book-hits")
                            .flex_1()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(self.hits.iter().take(500).map(|(ch, s)| {
                                div()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(t.line)
                                    .child(div().text_xs().text_color(t.muted).child(ch.clone()))
                                    .child(div().truncate().child(s.clone()))
                            })),
                    )
                    .into_any_element()
            }
        }
    }
}
