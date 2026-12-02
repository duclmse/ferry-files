//! The bar above the files, the column headers, and the notice and status lines.

use super::*;

impl Pane {
    pub(in crate::pane) fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_0p5()
            .px_2()
            .h(px(44.))
            .flex_none()
            .child(icon_button(
                "back",
                Icon::Back,
                "Back",
                !self.back.is_empty(),
                t,
                cx.listener(|this, _, w, cx| this.back(&Back, w, cx)),
            ))
            .child(icon_button(
                "forward",
                Icon::Forward,
                "Forward",
                !self.forward.is_empty(),
                t,
                cx.listener(|this, _, w, cx| this.forward(&Forward, w, cx)),
            ))
            .child(icon_button(
                "up",
                Icon::Up,
                "Up to the folder holding this one",
                self.path != "/",
                t,
                cx.listener(|this, _, w, cx| this.up(&Up, w, cx)),
            ))
            .child(match &self.typing {
                Some((f, _)) => div().flex_1().child(f.clone()).into_any_element(),
                None => self.crumbs(cx).into_any_element(),
            })
            .child(icon_button(
                "view",
                match self.view {
                    View::List => Icon::Grid,
                    View::Thumbs => Icon::Columns,
                    View::Columns => Icon::List,
                },
                match self.view {
                    View::List => "Show thumbnails",
                    View::Thumbs => "Show in columns",
                    View::Columns => "Show as a list",
                },
                true,
                t,
                cx.listener(|this, _, w, cx| this.toggle_view(&ToggleView, w, cx)),
            ))
            .child(icon_button(
                "find",
                Icon::Search,
                "Filter by name, or search the subfolders",
                true,
                t,
                cx.listener(|this, _, w, cx| this.find(&Find, w, cx)),
            ))
            .child(icon_button(
                "new-folder",
                Icon::FolderPlus,
                "New folder",
                true,
                t,
                cx.listener(|this, _, w, cx| this.new_folder(&NewFolder, w, cx)),
            ))
            .child(icon_button(
                "refresh",
                Icon::Refresh,
                "List this folder again",
                true,
                t,
                cx.listener(|this, _, w, cx| this.refresh(&Refresh, w, cx)),
            ))
            .child(icon_button(
                "terminal",
                Icon::Terminal,
                if self.term_on {
                    "Hide the terminal (Ctrl+`)"
                } else {
                    "Terminal: a shell on this device, in this folder (Ctrl+`)"
                },
                true,
                t,
                cx.listener(|this, _, w, cx| this.toggle_terminal(&ToggleTerminal, w, cx)),
            ))
            .child(icon_button(
                "preview",
                Icon::Eye,
                if self.preview_on {
                    "Hide the preview"
                } else {
                    "Show the preview"
                },
                true,
                t,
                cx.listener(|this, _, w, cx| this.toggle_preview(&TogglePreview, w, cx)),
            ))
    }

    /// The folder's path, a button per folder in it.
    pub(in crate::pane) fn crumbs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut parts: Vec<(String, String)> = vec![];
        let mut at = String::new();
        for name in self.path.split('/').filter(|s| !s.is_empty()) {
            at = format!("{at}/{name}");
            parts.push((name.to_string(), at.clone()));
        }
        let top = if self.src == "mac" {
            platform::COMPUTER.to_string()
        } else {
            self.label.clone()
        };
        let mut all = vec![(top, "/".to_string())];
        // A deep folder shows its top and its last few folders; "…" goes to the one above them.
        const KEEP: usize = 4;
        if parts.len() > KEEP + 1 {
            let cut = parts.len() - KEEP;
            all.push(("…".to_string(), parts[cut - 1].1.clone()));
            all.extend(parts.into_iter().skip(cut));
        } else {
            all.extend(parts);
        }
        let n = all.len();
        div()
            .id("crumbs")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            // The end shows when they don't all fit: the folder itself is what matters.
            .justify_end()
            .overflow_hidden()
            .children(all.into_iter().enumerate().map(|(i, (name, path))| {
                let last = i + 1 == n;
                let src = self.src.clone();
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .when(i > 0, |d| d.child(icon(Icon::Forward, t.disabled)))
                    .child(
                        div()
                            .id(("crumb", i))
                            .px_1p5()
                            .h(px(crate::theme::size::CTL_XS))
                            .flex()
                            .items_center()
                            .rounded(crate::theme::size::r4())
                            .when(last, |d| {
                                d.text_color(t.text).font_weight(gpui::FontWeight::MEDIUM)
                            })
                            .when(!last, |d| d.text_color(t.muted))
                            .hover(|s| s.bg(t.hover_strong).text_color(t.text))
                            .child(name)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.go(&src, path.clone(), cx)),
                            ),
                    )
            }))
    }

    pub(in crate::pane) fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (kind, date, size) = (
            col_shown("kind", cx),
            col_shown("date", cx),
            col_shown("size", cx),
        );
        let column = |key: SortKey, label: &'static str, cx: &mut Context<Self>| {
            let arrow = match (self.sort.key == key, self.sort.down) {
                (false, _) => "",
                (true, false) => " ▲",
                (true, true) => " ▼",
            };
            div()
                .id(label)
                .px_2()
                .truncate()
                .hover(|s| s.text_color(t.text))
                .child(format!("{label}{arrow}"))
                .on_click(cx.listener(move |this, _, _, cx| this.sort_by(key, cx)))
        };
        div()
            .flex()
            .flex_row()
            .h(px(ROW_H - 4.))
            .flex_none()
            .px_1p5()
            .items_center()
            .text_xs()
            .text_color(t.subtle)
            .child(column(SortKey::Name, "Name", cx).flex_1().pl(px(32.)))
            .when(self.view != View::Columns && kind, |d| {
                d.child(
                    column(
                        SortKey::Kind,
                        if self.found.is_some() {
                            "Folder"
                        } else {
                            "Kind"
                        },
                        cx,
                    )
                    .w(px(KIND_W)),
                )
            })
            .when(self.view != View::Columns && date, |d| {
                d.child(column(SortKey::Date, "Modified", cx).w(px(DATE_W)))
            })
            .when(size, |d| {
                d.child(column(SortKey::Size, "Size", cx).w(px(SIZE_W)))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.menu = None;
                    this.col_menu = Some(ev.position);
                    cx.notify();
                }),
            )
    }

    /// The header's menu: Name always, the other columns ticked when shown, and the default.
    pub(in crate::pane) fn col_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.col_menu?;
        let t = theme(cx);
        let hidden = crate::settings::prefs(cx).hide_cols;
        let tree = self.tree;
        let mut m = menu_box(t)
            .child(menu_item(
                "c-tree",
                if tree { Icon::Check } else { Icon::Blank },
                "Show as a tree",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.col_menu = None;
                    this.set_tree(!tree, cx)
                }),
            ))
            .child(separator(t))
            .child(menu_item(
                "c-name",
                Icon::Check,
                "Name",
                "",
                false,
                t,
                |_, _, _| {},
            ));
        for (key, label) in LIST_COLS {
            let on = !hidden.contains(key);
            m = m.child(menu_item(
                key,
                if on { Icon::Check } else { Icon::Blank },
                label,
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    let mut p = crate::settings::prefs(cx);
                    toggle_col(&mut p.hide_cols, key);
                    cx.set_global(p);
                    this.col_menu = None;
                    cx.emit(PaneEvent::Moved);
                    cx.notify();
                }),
            ));
        }
        m = m.child(separator(t)).child(menu_item(
            "c-default",
            Icon::Blank,
            "Default columns",
            "",
            !hidden.is_empty(),
            t,
            cx.listener(|this, _, _, cx| {
                let mut p = crate::settings::prefs(cx);
                p.hide_cols.clear();
                cx.set_global(p);
                this.col_menu = None;
                cx.emit(PaneEvent::Moved);
                cx.notify();
            }),
        ));
        Some(
            deferred(
                anchored().position(at).snap_to_window().child(
                    m.id("col-menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.col_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }

    pub(in crate::pane) fn status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.entries.len();
        let mut words = match n {
            1 => "1 item".to_string(),
            n => format!("{n} items"),
        };
        let chosen = self.chosen();
        if !chosen.is_empty() {
            let bytes: u64 = chosen.iter().filter(|e| !e.dir).map(|e| e.size).sum();
            words.push_str(&format!(", {} selected", chosen.len()));
            if bytes > 0 {
                words.push_str(&format!(" · {}", folder::human_size(bytes)));
            }
        }
        div()
            .px_3()
            .h(px(28.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .text_xs()
            .text_color(t.subtle)
            .border_t_1()
            .border_color(t.line)
            .child(div().flex_1().child(words))
            .when_some(self.free_text(), |d, f| d.child(div().pr_3().child(f)))
            .child(self.label.clone())
    }

    pub(in crate::pane) fn notice_line(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let line = |color| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .mx_2()
                .mb_1()
                .px_3()
                .py_1p5()
                .rounded(crate::theme::size::r8())
                .text_color(color)
        };
        let dismiss = cx.listener(|this, _, _, cx| {
            this.notice = None;
            cx.notify();
        });
        Some(match self.notice.as_ref()? {
            Notice::Working(w) => line(t.muted).child(format!("{w}…")).into_any_element(),
            Notice::Error(e) => line(t.danger)
                .bg(t.danger_wash)
                .child(div().flex_1().child(e.clone()))
                .child(icon_button(
                    "dismiss",
                    Icon::Close,
                    "Dismiss",
                    true,
                    t,
                    dismiss,
                ))
                .into_any_element(),
            Notice::Done(m) => line(t.ok)
                .child(div().flex_1().child(m.clone()))
                .child(icon_button(
                    "dismiss",
                    Icon::Close,
                    "Dismiss",
                    true,
                    t,
                    dismiss,
                ))
                .into_any_element(),
            Notice::Delete(items) => {
                let mac = self.src == "mac";
                let words = match (items.as_slice(), mac) {
                    ([e], true) => format!("Move {} to the {}?", e.name, trash_name()),
                    (_, true) => format!("Move {} items to the {}?", items.len(), trash_name()),
                    ([e], false) => format!(
                        "Delete {} from {}? A backup is kept on {}.",
                        e.name,
                        self.label,
                        platform::COMPUTER
                    ),
                    _ => format!(
                        "Delete {} items from {}? Files are backed up on {}; folders are deleted only when empty.",
                        items.len(),
                        self.label,
                        platform::COMPUTER
                    ),
                };
                let items = items.clone();
                line(t.text)
                    .child(div().flex_1().child(words))
                    .child(word_button(
                        "delete-yes",
                        Some(Icon::Trash),
                        "Delete",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.delete_now(items.clone(), cx)),
                    ))
                    .child(word_button("delete-no", None, "Cancel", false, t, dismiss))
                    .into_any_element()
            }
            Notice::DeleteForever(items) => {
                let words = match items.as_slice() {
                    [e] => format!(
                        "Delete {} permanently? It isn't put in the {} and no backup is kept.",
                        e.name,
                        trash_name()
                    ),
                    _ => format!(
                        "Delete {} items permanently, folders with everything in them? Nothing is put in the {} and no backup is kept.",
                        items.len(),
                        trash_name()
                    ),
                };
                let items = items.clone();
                line(t.danger)
                    .child(div().flex_1().child(words))
                    .child(word_button(
                        "forever-yes",
                        Some(Icon::Trash),
                        "Delete permanently",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.delete_forever_now(items.clone(), cx)
                        }),
                    ))
                    .child(word_button("forever-no", None, "Cancel", false, t, dismiss))
                    .into_any_element()
            }
        })
    }
}
