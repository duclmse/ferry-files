//! The preview's title bar: the file's name and measures, and the buttons beside it.

use super::*;

impl Preview {
    /// The bar over what's shown, when something with a name is.
    pub(super) fn title_bar(&self, t: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        // While a picture is held for the next one, the name is the next one's.
        let waiting = self.holding || self.next_pic.is_some();
        let title = match &self.shown {
            _ if waiting && self.last.is_some() => self.last.as_ref().map(|l| l.2.name.clone()),
            Shown::Picture(name, ..)
            | Shown::Pdf(name, _)
            | Shown::Bytes(name, _)
            | Shown::Epub(name, _)
            | Shown::Patch(name, _)
            | Shown::Office(name, _)
            | Shown::Zip { name, .. }
            | Shown::Index { name, .. }
            | Shown::Text { name, .. }
            | Shown::Font(name, _)
            | Shown::Player(name, _)
            | Shown::Popped(name)
            | Shown::Message(name, _)
            | Shown::Loading(name) => Some(name.clone()),
            Shown::About(e) | Shown::NoFfmpeg(e) => Some(e.name.clone()),
            Shown::Failed(_) => match &self.context {
                Some(c) => c.path.rsplit('/').next().map(str::to_string),
                None => self.last.as_ref().map(|l| l.2.name.clone()),
            },
            _ => None,
        };
        // Beside the name: the size, and a picture's width × height.
        let mut measures: Vec<String> = vec![];
        if let Some((_, _, e)) = &self.last
            && !e.dir
            && title.is_some()
            && self.context.is_none()
        {
            measures.push(folder::human_size(e.size));
        }
        if let (false, Shown::Picture(_, _, Some((w, h)))) = (waiting, &self.shown) {
            measures.push(format!("{w} × {h}"));
        }
        // A video's or sound's size and length, once the player has read them.
        if let Shown::Player(_, view) = &self.shown {
            measures.extend(view.read(cx).summary());
        }
        let measures = measures.join(" · ");
        // Under it: the kind, when it changed, and the folder it's in; the path is the tooltip.
        let (info, full_path) = match &self.last {
            // A file from inside a ZIP: its path there, on hovering its name.
            _ if self.context.is_some() => (
                String::new(),
                self.context
                    .as_ref()
                    .map(|c| c.path.clone())
                    .unwrap_or_default(),
            ),
            Some((_, _, e)) if title.is_some() => (
                format!(
                    "{} · {} · {}",
                    folder::kind(e),
                    folder::date(e.mtime),
                    parent_name(&e.path)
                ),
                if self.last.as_ref().is_some_and(|l| l.0 == "pc") {
                    ferry_core::platform::shown(&e.path)
                } else {
                    e.path.clone()
                },
            ),
            _ => (String::new(), String::new()),
        };
        let (wide, max) = (self.wide, self.max);
        let is_text = matches!(self.shown, Shown::Text { .. });
        // A file opened from the preview's listing of an archive: the way back to it.
        let back = self.context.as_ref().is_some_and(|c| c.back);
        let title = title?;
        Some(
            div()
                .min_h(px(44.))
                .flex_none()
                .pl_3()
                .pr_2()
                .py_1()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .when(back, |d| {
                    d.child(crate::widgets::icon_button(
                        "zip-back",
                        Icon::Left,
                        "Back to the archive",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.zip_back(cx)),
                    ))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(
                                    div()
                                        .id("preview-name")
                                        .min_w_0()
                                        .truncate()
                                        .tooltip(move |_, cx| {
                                            crate::widgets::Tip::view(full_path.clone().into(), cx)
                                        })
                                        .child(title),
                                )
                                // Cut short in a narrow preview, rather than run under
                                // the buttons beside.
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(t.subtle)
                                        .child(measures),
                                ),
                        )
                        .when(!info.is_empty(), |d| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(t.subtle)
                                    .child(info),
                            )
                        }),
                )
                .when(is_text, |d| {
                    let p = crate::settings::prefs(cx);
                    let finding = self.find.is_on();
                    d.child(crate::widgets::icon_toggle(
                        "preview-find",
                        Icon::Search,
                        if cfg!(target_os = "macos") {
                            "Find in the text (⌘F)"
                        } else {
                            "Find in the text (Ctrl+F)"
                        },
                        finding,
                        t,
                        cx.listener(|this, _, window, cx| {
                            if this.find.is_on() {
                                this.close_find(cx);
                            } else {
                                this.open_find(window, cx);
                            }
                        }),
                    ))
                    .child(crate::widgets::icon_button(
                        "preview-language",
                        Icon::Code,
                        format!("Select language ({})", self.language_label()),
                        true,
                        t,
                        cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                            this.lang_menu = Some(ev.position());
                            cx.notify();
                        }),
                    ))
                    .child(crate::widgets::icon_toggle(
                        "preview-wrap",
                        Icon::Wrap,
                        if p.wrap_text {
                            "Wrap long lines: on"
                        } else {
                            "Wrap long lines: off"
                        },
                        p.wrap_text,
                        t,
                        cx.listener(|this, _, _, cx| {
                            let mut p = crate::settings::prefs(cx);
                            p.wrap_text = !p.wrap_text;
                            this.set_prefs(p, cx);
                        }),
                    ))
                    .child(crate::widgets::icon_toggle(
                        "preview-numbers",
                        Icon::LineNumbers,
                        if p.line_numbers {
                            "Line numbers: on"
                        } else {
                            "Line numbers: off"
                        },
                        p.line_numbers,
                        t,
                        cx.listener(|this, _, _, cx| {
                            let mut p = crate::settings::prefs(cx);
                            p.line_numbers = !p.line_numbers;
                            this.set_prefs(p, cx);
                        }),
                    ))
                })
                .child(crate::widgets::icon_button(
                    "preview-open-as",
                    Icon::Eye,
                    "Open as…",
                    true,
                    t,
                    cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                        this.open_as = Some(ev.position());
                        cx.notify();
                    }),
                ))
                // Clicked, narrower or wider; right-clicked, those and filling the pane.
                .child(
                    div()
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                                this.size_menu = Some(ev.position);
                                cx.notify();
                            }),
                        )
                        .child(crate::widgets::icon_toggle(
                            "preview-wide",
                            Icon::FitWidth,
                            if max {
                                "Show the files again (right-click for more)"
                            } else if wide {
                                "Make the preview narrower (right-click for more)"
                            } else {
                                "Make the preview wider (right-click for more)"
                            },
                            wide || max,
                            t,
                            cx.listener(|this, _, _, cx| {
                                let (wide, max) = if this.max {
                                    (false, false)
                                } else {
                                    (!this.wide, false)
                                };
                                this.set_size(wide, max, cx);
                            }),
                        )),
                )
                .into_any_element(),
        )
    }
}
