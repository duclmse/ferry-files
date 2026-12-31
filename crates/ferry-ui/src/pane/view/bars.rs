//! The bar above the files, the column headers, and the notice and status lines.

use super::super::tags::TAGS_COL;
use super::*;

/// Whether the status bar, `w` wide (0 before it's drawn), has room for the storage's free space
/// beside the counts, the device and the buttons.
fn shows_free(w: f32) -> bool {
    w >= 480.
}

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
            .h(px(36.))
            .flex_none()
            .border_b_1()
            .border_color(t.line)
            .when_some(self.place, |d, at| {
                let grip = crate::app::pane_grip(cx.entity_id(), self.tab_name(cx), t);
                d.pl_1()
                    .child(grip.debug_selector(move || format!("grip-pane-{at}")))
            })
            .child(crate::widgets::prev_next(
                "history",
                (Icon::Left, Icon::Right),
                ("Back", "Forward"),
                (!self.back.is_empty(), !self.forward.is_empty()),
                t,
                cx.listener(|this, _, w, cx| this.back(&Back, w, cx)),
                cx.listener(|this, _, w, cx| this.forward(&Forward, w, cx)),
            ))
            .child(icon_button(
                "up",
                Icon::ArrowUp,
                "Up to the folder holding this one",
                self.path != "/",
                t,
                cx.listener(|this, _, w, cx| this.up(&Up, w, cx)),
            ))
            .child(match (&self.typing, self.search_shown()) {
                (Some((f, _)), _) => self.path_field(f, cx).into_any_element(),
                (None, Some(Reopen::Search(q))) => self
                    .search_crumb(q, format!("on this {}", platform::COMPUTER), cx)
                    .into_any_element(),
                (None, Some(Reopen::Listed(l))) => self
                    .search_crumb(l.title.to_string(), l.from.to_string(), cx)
                    .into_any_element(),
                (None, Some(Reopen::SearchHere(q))) => self
                    .search_crumb(
                        q,
                        format!("in {}", folder_name(&self.label, &self.path)),
                        cx,
                    )
                    .into_any_element(),
                (None, _) => self.crumbs(window, cx).into_any_element(),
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
            // A Search tab's results aren't a folder to make one in, nor is an archive that's only read.
            .when(
                !self.is_search() && ferry_core::inside::fixed(&self.path).is_none(),
                |d| {
                    d.child(icon_button(
                        "new-folder",
                        Icon::FolderPlus,
                        "New folder",
                        true,
                        t,
                        cx.listener(|this, _, w, cx| this.new_folder(&NewFolder, w, cx)),
                    ))
                },
            )
            .children(match self.search_shown() {
                Some(Reopen::Search(q)) => Some(icon_button(
                    "save-search",
                    Icon::Star,
                    "Keep this search in the sidebar",
                    true,
                    t,
                    cx.listener(move |_, _, _, cx| cx.emit(PaneEvent::SaveSearch(q.clone()))),
                )),
                _ => None,
            })
            .child(icon_button(
                "refresh",
                Icon::Refresh,
                if self.listed.is_some() {
                    "List these files again"
                } else if self.is_search() {
                    "Search again"
                } else {
                    "List this folder again"
                },
                true,
                t,
                cx.listener(|this, _, w, cx| this.refresh(&Refresh, w, cx)),
            ))
            .when(self.view != View::Code, |d| {
                d.child(icon_button(
                    "preview",
                    Icon::Preview,
                    match (self.preview_on, cfg!(target_os = "macos")) {
                        (true, true) => "Hide the preview (⌘P)",
                        (true, false) => "Hide the preview (Ctrl+P)",
                        (false, true) => "Show the preview (⌘P)",
                        (false, false) => "Show the preview (Ctrl+P)",
                    },
                    true,
                    t,
                    cx.listener(|this, _, w, cx| this.toggle_preview(&TogglePreview, w, cx)),
                ))
            })
            .when_some(self.place, |d, at| {
                d.child(
                    div()
                        .debug_selector(move || format!("close-pane-{at}"))
                        .child(icon_button(
                            "close-pane",
                            Icon::Close,
                            keys("Close pane (⌘W)", "Close pane (Ctrl+W)"),
                            true,
                            t,
                            cx.listener(|_, _, _, cx| cx.emit(PaneEvent::ClosePane)),
                        )),
                )
            })
    }

    /// The list's columns after the name as shown, in order, with their widths. The columns
    /// view has none: a folder's row ends in › (`strip::col_end`).
    pub(in crate::pane) fn shown_cols(&self, cx: &App) -> Vec<(&'static str, f32)> {
        let p = crate::settings::prefs_ref(cx);
        // A search's results say first which folder each is in.
        let folder = self.found.is_some().then_some(FOLDER_COL);
        folder
            .into_iter()
            .chain(list_order(&p.list_cols))
            .filter(|k| !p.hide_cols.contains(*k))
            .chain(self.script_col.is_some().then_some(SCRIPT_COL))
            .chain((self.has_tags() && !p.hide_cols.contains(TAGS_COL)).then_some(TAGS_COL))
            .filter(|_| self.view != View::Columns)
            .map(|k| (k, col_w(&self.list_w, list_widths(cx), k)))
            .collect()
    }

    pub(in crate::pane) fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        // A column sorted by when clicked; a search's Folder column isn't.
        let column = |key: Option<SortKey>, label: SharedString, cx: &mut Context<Self>| {
            // The sorted column's chevron points the way it goes: up from the smallest.
            // The column sorted by second has a 2 beside its own.
            let first = key.filter(|&k| self.sort.key == k).map(|_| self.sort.down);
            let second = (self.sort.then).and_then(|(k, down)| (key == Some(k)).then_some(down));
            let down = first.or(second);
            let mark = down.map(|down| if down { Icon::Down } else { Icon::Up });
            let id = gpui::ElementId::from(label.clone());
            div()
                .id(id.clone())
                .px_2()
                .when(key.is_some(), |d| {
                    let way = match down {
                        None => "",
                        Some(true) => ", sorted from the last",
                        Some(false) => ", sorted from the first",
                    };
                    let place = if second.is_some() { ", second" } else { "" };
                    d.button_named(format!("Sort by {label}{way}{place}"))
                })
                .flex()
                .flex_row()
                // From the right, the chevron before the name, which stays over the cells' ends.
                .when(matches!(key, Some(SortKey::Date | SortKey::Size)), |d| {
                    d.flex_row_reverse()
                })
                .items_center()
                .gap_1()
                .when(key.is_some() && self.hot.is(&id), |d| d.text_color(t.text))
                .child(
                    div()
                        .debug_selector({
                            let label = label.clone();
                            move || format!("head-{label}")
                        })
                        .min_w_0()
                        .truncate()
                        .child(label),
                )
                .when_some(mark, |d, i| {
                    d.child(crate::widgets::sized_icon(i, 10., t.subtle).flex_none())
                })
                .when(second.is_some(), |d| d.child(div().flex_none().child("2")))
                .when_some(key, |d, key| {
                    d.on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        if this.hot.follow(id.clone(), *on) {
                            cx.notify()
                        }
                    }))
                    .on_click(cx.listener(
                        move |this, ev: &gpui::ClickEvent, _, cx| {
                            this.sort_by(key, ev.modifiers().shift, cx)
                        },
                    ))
                })
        };
        let mut head = div()
            .flex()
            .flex_row()
            .h(px(row_h() - 4.))
            .flex_none()
            .px(px(ROW_INSET))
            .items_center()
            .text_xs()
            .text_color(t.subtle)
            .child(
                column(Some(SortKey::Name), "Name".into(), cx)
                    .flex_1()
                    .min_w(px(list_widths(cx).name))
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
            let dragging = self.resizing.is_some_and(|r| r.0 == key);
            let (sort, label) = match key {
                "folder" => (None, "Folder"),
                SCRIPT_COL => (None, "Script"),
                TAGS_COL => (Some(SortKey::Tags), "Tags"),
                "kind" => (Some(SortKey::Kind), "Kind"),
                "date" => (Some(SortKey::Date), "Modified"),
                _ => (Some(SortKey::Size), "Size"),
            };
            head = head.child(
                div()
                    .relative()
                    .w(px(w))
                    .flex_none()
                    .child(
                        column(
                            sort,
                            match (&self.script_col, key) {
                                (Some(c), SCRIPT_COL) => c.name.clone().into(),
                                _ => label.into(),
                            },
                            cx,
                        )
                        .w_full(),
                    )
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
                            .group(SharedString::from(format!("grip-{key}")))
                            // A slim line shows where to grab; the accent under the pointer
                            // and while dragged.
                            .child(
                                div()
                                    .absolute()
                                    .left(px(2.5))
                                    .top(px(5.))
                                    .bottom(px(5.))
                                    .w(px(1.))
                                    .bg(if dragging { t.accent } else { t.line })
                                    .group_hover(SharedString::from(format!("grip-{key}")), |s| {
                                        s.bg(t.accent)
                                    }),
                            )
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
                    .on_drag(DraggedCol(key, label), |d: &DraggedCol, at, _, cx| {
                        crate::widgets::near_pointer(d.clone(), at, cx)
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
                    let min = list_widths(cx).min(key);
                    let w = (w0 + x0 - f32::from(ev.event.position.x)).clamp(min, COL_MAX);
                    // This tab's alone, kept with the tab once let go.
                    this.list_w.insert(key.to_string(), w);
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
        // A search's Folder column stays first, and a script's and Tags last.
        let fixed = [FOLDER_COL, SCRIPT_COL, TAGS_COL];
        if fixed.contains(&key) || to.is_some_and(|to| fixed.contains(&to)) {
            return;
        }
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
        let folder = self.found.is_some().then_some((FOLDER_COL, "Folder"));
        let tags = self.has_tags().then_some((TAGS_COL, "Tags"));
        for (key, label) in folder.into_iter().chain(LIST_COLS).chain(tags) {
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
        // Scripts with a `--@column` line: one of them shows after the others.
        let scripts: Vec<ferry_core::scripts::ScriptInfo> = crate::scripts::found(cx)
            .iter()
            .filter(|s| s.column.is_some())
            .cloned()
            .collect();
        if !scripts.is_empty() {
            m = m.child(separator(t));
            for (i, s) in scripts.into_iter().enumerate() {
                let on = self.script_col.as_ref().is_some_and(|c| c.path == s.path);
                let label = format!(
                    "{} (script {})",
                    s.column.clone().unwrap_or_default(),
                    s.name
                );
                m = m.child(menu_item(
                    ("c-script", i),
                    if on { Icon::Check } else { Icon::Blank },
                    label,
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.col_menu = None;
                        this.set_script_col((!on).then_some(&s), cx);
                    }),
                ));
            }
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
                        .role(gpui::Role::Menu)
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
        let mut words = match (n, self.found.as_ref().and(self.found_took)) {
            // A search's results say how long it took.
            (n, Some(took)) => format!("{n} found in {}", super::super::helpers::took_text(took)),
            (1, None) => "1 item".to_string(),
            (n, None) => format!("{n} items"),
        };
        let (count, bytes) = self.chosen_totals();
        if count > 0 {
            words.push_str(&format!(", {count} selected"));
            if bytes > 0 {
                words.push_str(&format!(" · {}", folder::human_size(bytes)));
            }
        }
        let (bar_w, me) = (self.bar_w.clone(), cx.entity().downgrade());
        div()
            .relative()
            .child(
                gpui::canvas(
                    move |b, window, _| {
                        let w = f32::from(b.size.width);
                        // Drawn for the width before: again when that changes what's shown.
                        if shows_free(bar_w.replace(w)) != shows_free(w) {
                            window.on_next_frame(move |_, cx| {
                                let _ = me.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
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
            .child(self.kind_button(cx))
            // In a narrow pane the counts are cut short, not run into the free space.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr_3()
                    .flex()
                    .child(crate::fitted::fitted(words, 0)),
            )
            .when_some(
                self.free_text().filter(|_| shows_free(self.bar_w.get())),
                |d, f| {
                    d.child(
                        div()
                            .debug_selector(|| "free-space".into())
                            .flex_none()
                            .whitespace_nowrap()
                            .pr_3()
                            .child(f),
                    )
                },
            )
            .child(self.device_label(cx))
            .child(self.view_seg(cx))
    }

    /// The device's name, at the status bar's end: a click shows the notifications so far.
    fn device_label(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .id("device-label")
            .named(gpui::Role::Button, format!("{}: notifications", self.label))
            .reached()
            .flex_none()
            .whitespace_nowrap()
            .mr_2()
            .px_1p5()
            .rounded(crate::theme::size::r4())
            .cursor_pointer()
            .hover(|s| s.bg(t.hover_strong).text_color(t.text))
            .child(self.label.clone())
            .tooltip(|_, cx| crate::widgets::Tip::view("Notifications".into(), cx))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PaneEvent::ToggleNotifications)))
    }

    /// The Editor's status bar, across the tree and the text: the text file's own line, or the
    /// device when none is shown (an empty one, or a preview tab), then the view buttons and the
    /// terminal's.
    pub(in crate::pane) fn code_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let text = self.doc().map(|d| d.read(cx).text.clone());
        div()
            .debug_selector(|| "code-status".into())
            .px_3()
            .h(px(28.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(t.subtle)
            .border_t_1()
            .border_color(t.line)
            .child(self.kind_button(cx))
            .map(|d| match text {
                Some(e) => d.child(e.update(cx, |e, cx| e.status_line(cx))),
                None => d.child(div().flex_1()).child(self.device_label(cx)),
            })
            .child(self.view_seg(cx))
    }

    /// As `code_status`, for a pane showing one file: without the ways to show a folder.
    pub(in crate::pane) fn one_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let text = self.doc().map(|d| d.read(cx).text.clone());
        div()
            .debug_selector(|| "one-status".into())
            .px_3()
            .h(px(28.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(t.subtle)
            .border_t_1()
            .border_color(t.line)
            .child(self.kind_button(cx))
            .map(|d| match text {
                Some(e) => d.child(e.update(cx, |e, cx| e.status_line(cx))),
                None => d.child(div().flex_1()).child(self.device_label(cx)),
            })
            .child(self.term_button(cx))
    }

    /// What the pane is, at the start of its status bar: it's changed from there.
    fn kind_button(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let me = cx.entity().downgrade();
        let icon = crate::app::kind_icon(self.kind());
        crate::app::kind_button(icon, theme(cx), move |at, _, cx| {
            let _ = me.update(cx, |_, cx| cx.emit(PaneEvent::Kinds(at)));
        })
    }

    fn term_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let term = cx.entity().downgrade();
        Self::status_toggle(
            "terminal",
            Icon::Terminal,
            "Terminal: a shell in this folder, in a pane under this one (Ctrl+`)",
            false,
            move |_, w, cx| {
                let _ = term.update(cx, |this, cx| this.toggle_terminal(&ToggleTerminal, w, cx));
            },
            theme(cx),
        )
    }

    /// The four ways to show the folder (the one in use lit), and the terminal's button.
    fn view_seg(&self, cx: &mut Context<Self>) -> gpui::Div {
        let (me, now, t) = (cx.entity().downgrade(), self.view, theme(cx));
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
            .child(self.term_button(cx))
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
            .toggle_named(words.clone(), on)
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

    /// The pane's work going on, as a row for the window's notifications.
    pub(crate) fn doing_line(&self, t: crate::theme::Theme) -> Option<gpui::AnyElement> {
        let line = || {
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .py_1p5()
                .border_t_1()
                .border_color(t.line)
                .text_color(t.muted)
        };
        Some(match self.notice.as_ref()? {
            Notice::Working(w) => line().child(format!("{w}…")).into_any_element(),
            Notice::Counting(w, m) => {
                let (done, total) = (m.done(), m.total.max(1));
                let frac = done.min(total) as f32 / total as f32;
                let stopping = m.stopped();
                let stop = m.clone();
                line()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(if stopping && m.began.is_some() {
                                format!("{w}: stopping…")
                            } else if stopping {
                                format!("{w}: stopping after the one it's on…")
                            } else if m.percent {
                                let percent = done * 100 / total;
                                match m.left() {
                                    Some(left) => format!("{w}: {percent}%, {left}…"),
                                    None => format!("{w}: {percent}%…"),
                                }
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
                        match m.began {
                            Some(_) => "Stop",
                            None => "Stop after the item it's on now",
                        },
                        !stopping,
                        t,
                        move |_, _, _| stop.stop.store(true, std::sync::atomic::Ordering::Relaxed),
                    ))
                    .into_any_element()
            }
            _ => return None,
        })
    }
}
