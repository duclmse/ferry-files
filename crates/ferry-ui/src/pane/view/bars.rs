//! The bar above the files, the column headers, and the notice and status lines.

use super::*;

impl Pane {
    pub(in crate::pane) fn toolbar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_0p5()
            .px_2()
            .h(px(44.))
            .flex_none()
            .child(crate::widgets::prev_next(
                "history",
                (Icon::Back, Icon::Forward),
                ("Back", "Forward"),
                (!self.back.is_empty(), !self.forward.is_empty()),
                t,
                cx.listener(|this, _, w, cx| this.back(&Back, w, cx)),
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
                Some((f, _)) => self.path_field(f, cx).into_any_element(),
                None => self.crumbs(window, cx).into_any_element(),
            })
            // The Editor's tree isn't filtered.
            .when(self.view != View::Code, |d| {
                d.child(icon_button(
                    "find",
                    Icon::Filter,
                    "Filter by name, or search the subfolders",
                    true,
                    t,
                    cx.listener(|this, _, w, cx| this.find(&Find, w, cx)),
                ))
            })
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
            .when(self.view != View::Code, |d| {
                d.child(icon_button(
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
            })
    }

    /// The list's columns after the name as shown, in order, with their widths. The columns
    /// view has none: a folder's row ends in › (`strip::col_end`).
    pub(in crate::pane) fn shown_cols(&self, cx: &App) -> Vec<(&'static str, f32)> {
        let p = crate::settings::prefs_ref(cx);
        list_order(&p.list_cols)
            .into_iter()
            .filter(|k| !p.hide_cols.contains(*k))
            .filter(|_| self.view != View::Columns)
            .map(|k| (k, col_w(p, k)))
            .collect()
    }

    pub(in crate::pane) fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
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
        let mut head = div()
            .flex()
            .flex_row()
            .h(px(row_h() - 4.))
            .flex_none()
            .px_1p5()
            .items_center()
            .text_xs()
            .text_color(t.subtle)
            .child(
                column(SortKey::Name, "Name", cx)
                    .flex_1()
                    .min_w(px(super::super::NAME_MIN))
                    .pl(px(32.))
                    // A column dropped on the name goes first.
                    .drag_over::<DraggedCol>(move |s, _, _, cx| {
                        s.border_r_2().border_color(theme(cx).accent)
                    })
                    .on_drop(
                        cx.listener(|this, d: &DraggedCol, _, cx| this.move_col(d.0, None, cx)),
                    ),
            );
        for (key, w) in self.shown_cols(cx) {
            let (sort, label) = match key {
                "kind" if self.found.is_some() => (SortKey::Kind, "Folder"),
                "kind" => (SortKey::Kind, "Kind"),
                "date" => (SortKey::Date, "Modified"),
                _ => (SortKey::Size, "Size"),
            };
            head = head.child(
                div()
                    .relative()
                    .w(px(w))
                    .flex_none()
                    .child(column(sort, label, cx).w_full())
                    // Its left edge, dragged, makes it wider or narrower.
                    .child(
                        div()
                            .id(SharedString::from(format!("grip-{key}")))
                            .absolute()
                            .left_0()
                            .top_0()
                            .h_full()
                            .w(px(6.))
                            .cursor(gpui::CursorStyle::ResizeColumn)
                            .hover(|s| s.bg(t.line_strong))
                            .on_mouse_down(
                                MouseButton::Left,
                                // The grip's drag starts before the header's (it's on top).
                                cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                                    this.resizing = Some((key, f32::from(ev.position.x), w));
                                }),
                            )
                            .on_drag(ColResize, |_, _, _, cx| cx.new(|_| gpui::Empty)),
                    )
                    .id(SharedString::from(format!("col-{key}")))
                    .on_drag(DraggedCol(key, label), |d: &DraggedCol, _, _, cx| {
                        cx.new(|_| d.clone())
                    })
                    .drag_over::<DraggedCol>(move |s, _, _, cx| {
                        s.border_l_2().border_color(theme(cx).accent)
                    })
                    .on_drop(cx.listener(move |this, d: &DraggedCol, _, cx| {
                        this.move_col(d.0, Some(key), cx)
                    })),
            );
        }
        head.on_drag_move(
            cx.listener(|this, ev: &gpui::DragMoveEvent<ColResize>, _, cx| {
                if let Some((key, x0, w0)) = this.resizing {
                    let w = (w0 + x0 - f32::from(ev.event.position.x)).clamp(col_min(key), COL_MAX);
                    // In place: this runs for every pixel dragged.
                    if cx.has_global::<crate::settings::Prefs>() {
                        cx.global_mut::<crate::settings::Prefs>()
                            .list_w
                            .insert(key.to_string(), w);
                    } else {
                        let mut p = crate::settings::prefs(cx);
                        p.list_w.insert(key.to_string(), w);
                        cx.set_global(p);
                    }
                    cx.notify();
                }
            }),
        )
        // Kept once let go, wherever that is.
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.resizing.take().is_some() {
                    cx.emit(PaneEvent::Moved);
                }
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.resizing.take().is_some() {
                    cx.emit(PaneEvent::Moved);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                this.menu = None;
                this.col_menu = Some(ev.position);
                cx.notify();
            }),
        )
    }

    /// Puts column `key` where `to` is (it moves aside), or first when `to` is the name.
    fn move_col(&mut self, key: &'static str, to: Option<&'static str>, cx: &mut Context<Self>) {
        let mut p = crate::settings::prefs(cx);
        let order = list_order(&p.list_cols);
        let to = to.or(order.first().copied()).unwrap_or(key);
        p.list_cols = crate::app::moved_section(&order, key, to)
            .into_iter()
            .map(String::from)
            .collect();
        cx.set_global(p);
        cx.emit(PaneEvent::Moved);
        cx.notify();
    }

    /// The header's menu: Name always, the other columns ticked when shown, and the default.
    pub(in crate::pane) fn col_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.col_menu?;
        let t = theme(cx);
        let hidden = crate::settings::prefs_ref(cx).hide_cols.clone();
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
        // Closed groups' items count too.
        let n = self.entries.len() + self.folded_out;
        let mut words = match n {
            1 => "1 item".to_string(),
            n => format!("{n} items"),
        };
        let (count, bytes) = self.chosen_totals();
        if count > 0 {
            words.push_str(&format!(", {count} selected"));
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
            // In a narrow pane the counts are cut short, not run into the free space.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr_3()
                    .flex()
                    .child(crate::fitted::fitted(words, 0)),
            )
            .when_some(self.free_text(), |d, f| {
                d.child(div().flex_none().whitespace_nowrap().pr_3().child(f))
            })
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .pr_2()
                    .child(self.label.clone()),
            )
            .child(self.view_seg(cx))
    }

    /// The Editor's status bar with no text file shown (an empty one, or a preview tab): the
    /// device, the view buttons and the terminal's. A text file's editor has its own, which ends
    /// in the same buttons (`editor_trailer`).
    pub(in crate::pane) fn code_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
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
            .child(div().flex_1())
            .child(div().pr_2().child(self.label.clone()))
            .child(self.view_seg(cx))
    }

    fn view_seg(&self, cx: &mut Context<Self>) -> gpui::Div {
        Self::view_seg_of(cx.entity().downgrade(), self.view, self.term_on, theme(cx))
    }

    /// The four ways to show the folder (the one in use lit) and the terminal's button, for the
    /// pane `me`.
    fn view_seg_of(me: gpui::WeakEntity<Self>, now: View, term_on: bool, t: Theme) -> gpui::Div {
        let views = [
            (View::List, "view-list", Icon::List, "Show as a list"),
            (View::Thumbs, "view-thumbs", Icon::Grid, "Show thumbnails"),
            (
                View::Columns,
                "view-columns",
                Icon::Columns,
                "Show in columns",
            ),
            (
                View::Code,
                "view-code",
                Icon::Code,
                "Editor: a folder tree and text files in tabs",
            ),
        ];
        let term = me.clone();
        div()
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_0p5()
                    .pr_1()
                    .mr_1()
                    .border_r_1()
                    .border_color(t.line)
                    .children(views.map(|(v, id, i, words)| {
                        let me = me.clone();
                        Self::status_toggle(
                            id,
                            i,
                            words,
                            now == v,
                            move |_, _, cx| {
                                let _ = me.update(cx, |this, cx| this.set_view(v, cx));
                            },
                            t,
                        )
                    })),
            )
            .child(Self::status_toggle(
                "terminal",
                Icon::Terminal,
                if term_on {
                    "Hide the terminal (Ctrl+`)"
                } else {
                    "Terminal: a shell on this device, in this folder (Ctrl+`)"
                },
                term_on,
                move |_, w, cx| {
                    let _ =
                        term.update(cx, |this, cx| this.toggle_terminal(&ToggleTerminal, w, cx));
                },
                t,
            ))
    }

    /// The end of a text file's status bar in the Editor: the pane's view and terminal buttons.
    pub(in crate::pane) fn editor_trailer(cx: &mut Context<Self>) -> crate::editor::Trailer {
        let me = cx.entity().downgrade();
        std::rc::Rc::new(move |cx: &mut App| {
            let Some(p) = me.upgrade() else {
                return gpui::Empty.into_any_element();
            };
            let (now, term_on) = {
                let p = p.read(cx);
                (p.view, p.term_on)
            };
            div()
                .pl_2()
                .child(Self::view_seg_of(me.clone(), now, term_on, theme(cx)))
                .into_any_element()
        })
    }

    /// A small button in the status bar, lit while `on`.
    fn status_toggle(
        id: &'static str,
        i: Icon,
        words: &'static str,
        on: bool,
        click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
        t: Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let words: SharedString = words.into();
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(22.))
            .rounded(crate::theme::size::r8())
            .when(on, |d| d.bg(t.hover_strong))
            .child(icon(i, if on { t.accent } else { t.muted }))
            .tooltip(move |_, cx| crate::widgets::Tip::view(words.clone(), cx))
            .hover(|s| s.bg(t.hover_strong))
            .on_click(click)
    }

    pub(in crate::pane) fn notice_line(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let line = |color: gpui::Rgba| {
            // Edged in its colour, so it stands apart from the list under it.
            let edge = gpui::Rgba { a: 0.45, ..color };
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .mx_2()
                .my_1()
                .px_3()
                .py_1p5()
                .rounded(crate::theme::size::r8())
                .border_1()
                .border_color(edge)
                .text_color(color)
        };
        let dismiss = cx.listener(|this, _, _, cx| {
            this.notice = None;
            cx.notify();
        });
        Some(match self.notice.as_ref()? {
            Notice::Working(w) => line(t.muted).child(format!("{w}…")).into_any_element(),
            Notice::Counting(w, m) => {
                let (done, total) = (m.done(), m.total.max(1));
                let frac = done.min(total) as f32 / total as f32;
                let stopping = m.stopped();
                let stop = m.clone();
                line(t.muted)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(if stopping {
                                format!("{w}: stopping after the one it's on…")
                            } else {
                                format!("{w}: {done} of {total}…")
                            })
                            .child(
                                div()
                                    .h(px(4.))
                                    .w_full()
                                    .rounded(px(2.))
                                    .bg(t.hover_strong)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(frac))
                                            .rounded(px(2.))
                                            .bg(t.accent),
                                    ),
                            ),
                    )
                    .child(icon_button(
                        "stop-counting",
                        Icon::Stop,
                        "Stop after the item it's on now",
                        !stopping,
                        t,
                        move |_, _, _| stop.stop.store(true, std::sync::atomic::Ordering::Relaxed),
                    ))
                    .into_any_element()
            }
            Notice::Error(e) => line(t.danger)
                .bg(t.danger_wash)
                .child(div().flex_1().min_w_0().child(e.clone()))
                .child(icon_button(
                    "dismiss",
                    Icon::Close,
                    "Dismiss",
                    true,
                    t,
                    dismiss,
                ))
                .into_any_element(),
            Notice::Again(m, error, again) => {
                let again = again.clone();
                line(if *error { t.danger } else { t.muted })
                    .when(*error, |d| d.bg(t.danger_wash))
                    .child(div().flex_1().min_w_0().child(m.clone()))
                    .child(
                        div()
                            .id("retry-tip")
                            .tooltip(|_, cx| {
                                crate::widgets::Tip::view(
                                    "Run it again: files already copied are counted as done".into(),
                                    cx,
                                )
                            })
                            .child(word_button(
                                "retry",
                                Some(Icon::Restore),
                                "Retry",
                                false,
                                t,
                                cx.listener(move |this, _, _, cx| {
                                    this.notice = None;
                                    cx.emit(PaneEvent::Retry(again.clone()));
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(icon_button(
                        "dismiss",
                        Icon::Close,
                        "Dismiss",
                        true,
                        t,
                        dismiss,
                    ))
                    .into_any_element()
            }
            Notice::Done(m) => line(t.ok)
                .child(div().flex_1().min_w_0().child(m.clone()))
                .when(cfg!(feature = "fsd") && self.global.is_some(), |d| {
                    d.child(icon_button(
                        "save-found",
                        Icon::Save,
                        "Save everything found as an Everything file list (.efu)…",
                        true,
                        t,
                        cx.listener(|_this, _, _, _cx| {
                            #[cfg(feature = "fsd")]
                            _this.save_found(_cx)
                        }),
                    ))
                })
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
                    .child(div().flex_1().min_w_0().child(words))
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
                let words = match (items.as_slice(), self.src == "mac") {
                    ([e], true) => format!(
                        "Delete {} permanently? It isn't put in the {} and no backup is kept.",
                        e.name,
                        trash_name()
                    ),
                    (_, true) => format!(
                        "Delete {} items permanently, folders with everything in them? Nothing is put in the {} and no backup is kept.",
                        items.len(),
                        trash_name()
                    ),
                    ([e], false) => format!(
                        "Delete {} from the phone permanently? No backup is kept on the computer.",
                        e.name
                    ),
                    (_, false) => format!(
                        "Delete {} items from the phone permanently, folders with everything in them? No backup is kept on the computer.",
                        items.len()
                    ),
                };
                let items = items.clone();
                line(t.danger)
                    .child(div().flex_1().min_w_0().child(words))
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
