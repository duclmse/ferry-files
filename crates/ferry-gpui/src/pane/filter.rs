//! The filter line, searching the subfolders, kind, size and time, and fsd's results shown in a tab.

use super::*;

impl Pane {
    /// Shows what fsd found for `query` (anywhere on the computer) in place of the folder, once
    /// the folder being listed is in.
    pub fn show_found(
        &mut self,
        query: String,
        found: Vec<Entry>,
        complete: bool,
        cx: &mut Context<Self>,
    ) {
        if self.loading {
            self.pending_found = Some((query, found, complete));
        } else {
            self.put_found(query, found, complete);
        }
        cx.notify();
    }

    pub(super) fn put_found(&mut self, query: String, found: Vec<Entry>, complete: bool) {
        let n = found.len();
        self.entries = found;
        self.found = Some((query.clone(), complete));
        self.selected.clear();
        self.cursor = None;
        self.notice = Some(Notice::Done(format!(
            "{n} found on this computer for {query}{}.",
            if complete { "" } else { " (the first ones)" }
        )));
        self.global = Some(query);
    }

    /// What's shown again: the filter's matches, without the same items when only differences
    /// are wanted.
    pub(super) fn refilter(&mut self) {
        let mut v = filtered(&self.all, &self.filter_text);
        if self.narrow != (0, 0, 0) && self.filter.is_some() {
            let now = chrono::Utc::now().timestamp();
            v.retain(|e| ferry_core::files::find::narrowed_to(e, self.narrow, now));
        }
        if let (true, Some((_, m))) = (self.diff_only, &self.cmp) {
            v.retain(|e| m.get(&e.name).is_none_or(|x| *x != "same"));
        }
        self.entries = v;
    }

    /// Opens the filter box (or goes back to it), as ⌘F does in the Tauri app.
    pub(super) fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((f, _)) = &self.filter {
            window.focus(&f.focus_handle(cx));
            return;
        }
        let text = self.filter_text.clone();
        let field = cx.new(|cx| {
            let mut f = TextField::new(&text, 0..text.len(), cx);
            f.set_hint("Filter by name; Enter searches the subfolders too");
            f
        });
        let sub = cx.subscribe_in(
            &field,
            window,
            |this, _, ev: &FieldEvent, window, cx| match ev {
                FieldEvent::Changed(text) => {
                    this.filter_text = text.clone();
                    this.found = None;
                    this.refilter();
                    this.selected.clear();
                    this.cursor = None;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
                FieldEvent::Submit(text) => this.search(text.trim().to_string(), cx),
                FieldEvent::Cancel => {
                    this.close_filter(cx);
                    this.focus(window);
                }
            },
        );
        window.focus(&field.focus_handle(cx));
        self.filter = Some((field, sub));
        cx.notify();
    }

    /// Takes the filter away: the whole folder shows again.
    pub(super) fn close_filter(&mut self, cx: &mut Context<Self>) {
        self.filter = None;
        self.filter_text.clear();
        self.found = None;
        self.refilter();
        self.selected.clear();
        self.cursor = None;
        cx.notify();
    }

    /// Searches the folder and its subfolders for names with `text` in them (* and ? match any
    /// run of characters and any one): an Everything server's own index when it has one, else by
    /// walking the folders (ferry-core's `files::find`, as the Tauri app's library does).
    pub(super) fn search(&mut self, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        let (dev, dir) = (self.dev.clone(), self.path.clone());
        self.searching = true;
        self.asked += 1;
        let asked = self.asked;
        cx.notify();
        let q = text.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    match dev.search(&dir, &q, false, false, false, SEARCH_MAX) {
                        Some(r) => r.map_err(|e| e.to_string()),
                        None => {
                            let m = ferry_core::files::find::find_in(
                                &dev,
                                &dir,
                                &ferry_core::files::find::Query::text(&q),
                                false,
                                SEARCH_MAX,
                                SEARCH_TIME,
                            );
                            Ok((m.entries, m.complete))
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.searching = false;
                match found {
                    Ok((mut entries, complete)) => {
                        folder::sort(&mut entries, this.sort);
                        this.entries = entries;
                        this.found = Some((text, complete));
                        this.selected.clear();
                        this.cursor = None;
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(e) => this.notice = Some(Notice::Error(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn filter_line(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (field, _) = self.filter.as_ref()?;
        let t = theme(cx);
        let words = if self.searching {
            Some("Searching…".to_string())
        } else {
            self.found.as_ref().map(|(q, complete)| {
                let n = self.entries.len();
                format!(
                    "{n} found for {q}{}",
                    if *complete {
                        ""
                    } else {
                        ", the first ones only"
                    }
                )
            })
        };
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(t.line)
                .bg(t.side)
                .child(icon(Icon::Search, t.muted))
                .child(div().flex_1().child(field.clone()))
                .when_some(words, |d, w| {
                    d.child(div().text_xs().text_color(t.muted).child(w))
                })
                .children(
                    [
                        (
                            0usize,
                            ferry_core::files::find::KINDS
                                .iter()
                                .map(|x| x.0)
                                .collect::<Vec<_>>(),
                        ),
                        (
                            1,
                            ferry_core::files::find::SIZES.iter().map(|x| x.0).collect(),
                        ),
                        (
                            2,
                            ferry_core::files::find::TIMES.iter().map(|x| x.0).collect(),
                        ),
                    ]
                    .into_iter()
                    .map(|(which, names)| {
                        let at = [self.narrow.0, self.narrow.1, self.narrow.2][which];
                        let on = at > 0;
                        div()
                            .id(("narrow", which))
                            .px_2()
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .rounded_md()
                            .border_1()
                            .border_color(if on { t.accent } else { t.line })
                            .when(on, |d| d.bg(t.selected))
                            .text_xs()
                            .child(names[at])
                            .tooltip(|_, cx| {
                                crate::widgets::Tip::view(
                                    "Click for the next choice, right-click for the one before"
                                        .into(),
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.step_narrow(which, names.len(), true, cx)
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let n = match which {
                                        0 => ferry_core::files::find::KINDS.len(),
                                        1 => ferry_core::files::find::SIZES.len(),
                                        _ => ferry_core::files::find::TIMES.len(),
                                    };
                                    this.step_narrow(which, n, false, cx)
                                }),
                            )
                    }),
                )
                .child(icon_button(
                    "replace-shown",
                    Icon::Rename,
                    "Rename the items shown (Replace with)",
                    !self.entries.is_empty() && self.found.is_none(),
                    t,
                    cx.listener(|this, _, _, cx| {
                        let names = this.all.iter().map(|e| e.name.clone()).collect();
                        cx.emit(PaneEvent::RenameMany(this.entries.clone(), names));
                    }),
                ))
                .child(icon_button(
                    "search-sub",
                    Icon::Search,
                    "Search the subfolders too (Enter)",
                    !self.filter_text.trim().is_empty(),
                    t,
                    cx.listener(|this, _, _, cx| {
                        let q = this.filter_text.trim().to_string();
                        this.search(q, cx)
                    }),
                ))
                .child(icon_button(
                    "filter-close",
                    Icon::Close,
                    "Show the whole folder (Escape)",
                    true,
                    t,
                    cx.listener(|this, _, window, cx| {
                        this.close_filter(cx);
                        this.focus(window);
                    }),
                )),
        )
    }

    /// The next (or, with `forward` false, the one before) kind, size or time.
    pub(super) fn step_narrow(
        &mut self,
        which: usize,
        n: usize,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        let at = match which {
            0 => &mut self.narrow.0,
            1 => &mut self.narrow.1,
            _ => &mut self.narrow.2,
        };
        *at = if forward {
            (*at + 1) % n
        } else {
            (*at + n - 1) % n
        };
        self.found = None;
        self.refilter();
        self.selected.clear();
        self.cursor = None;
        cx.notify();
    }
}
