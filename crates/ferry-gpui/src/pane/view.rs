//! Drawing the files: the list, thumbnails, columns, the bar above them, the notice and status lines.

use super::*;

mod bars;
mod thumbs;

impl Pane {
    pub(super) fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let new_item = match &self.edit {
            Some((Edit::NewFolder(f), _)) => Some((Icon::Folder, f.clone())),
            Some((Edit::NewFile(f), _)) => Some((Icon::FileText, f.clone())),
            _ => None,
        };
        let body = if self.entries.is_empty() {
            let words = if self.loading {
                "Reading the folder…"
            } else if self.searching {
                "Searching…"
            } else if self.found.is_some() {
                "Nothing found."
            } else if !self.filter_text.is_empty() {
                "No name here has that in it. Press Enter to search the subfolders too."
            } else if self.diff_only && !self.all.is_empty() {
                "No differences: everything here is the same in the other pane."
            } else {
                "This folder is empty."
            };
            let i = if self.found.is_some() || !self.filter_text.is_empty() {
                Icon::Search
            } else {
                Icon::Folder
            };
            div()
                .flex_1()
                .child(crate::widgets::empty_state(i, words, None, t))
                .into_any_element()
        } else if self.view == View::Thumbs {
            self.tiles(cx)
        } else {
            // The list's rows have the groups' headings among the items; the columns' don't.
            let n = if self.view == View::List {
                self.rows.len()
            } else {
                self.entries.len()
            };
            uniform_list(
                "files",
                n,
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    // Scrolled to the end of what's here: the next page.
                    if range.end + MORE_NEAR >= n && this.more() {
                        cx.defer_in(window, |this, _, cx| this.load_more(cx));
                    }
                    range
                        .map(|i| {
                            if this.view != View::List {
                                return this.row(i, cx);
                            }
                            match this.rows.get(i).cloned() {
                                Some(Row::Item(j)) => this.row(j, cx),
                                Some(Row::Head(name, count)) => head_row(name, count, cx),
                                None => div().into_any_element(),
                            }
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(self.scroll.clone())
            .flex_1()
            .into_any_element()
        };
        div()
            .id("list")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when_some(new_item, |d, (i, f)| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .h(px(ROW_H))
                        .mx_1p5()
                        .px_2()
                        .rounded(crate::theme::size::r8())
                        .bg(t.selected)
                        .child(icon(i, t.accent))
                        .child(f),
                )
            })
            .child(body)
            .drag_over::<Dragged>(|s, _, _, cx| s.bg(theme(cx).hover))
            .on_drop(cx.listener(|this, d: &Dragged, window, cx| {
                let here = this.path.clone();
                this.dropped(d, here, window, cx)
            }))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                this.dropped_outside(paths, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev, _, cx| this.right_click(None, ev, cx)),
            )
    }

    pub(super) fn row(&self, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let e = &self.entries[i];
        let (e_dir, e_path) = (e.dir, e.path.clone());
        let chosen = self.selected.contains(&i);
        let renaming = match &self.edit {
            Some((Edit::Rename(p, f), _)) if *p == e.path => Some(f.clone()),
            _ => None,
        };
        let name: gpui::AnyElement = match renaming {
            Some(f) => div().flex_1().child(f).into_any_element(),
            None => div().truncate().child(e.name.clone()).into_any_element(),
        };
        let mark = self.mark_of(e);
        // In the tree: a folder's arrow (or room for one), indented by its depth.
        let twisty = self.tree_on().then(|| {
            let depth = self.depth.get(i).copied().unwrap_or(0);
            let open = self.kids.contains_key(&e.path);
            let path = e.path.clone();
            div()
                .flex()
                .flex_row()
                .flex_none()
                .child(div().w(px(depth as f32 * 16.)))
                .child(
                    div()
                        .id(("twisty", i))
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(crate::theme::size::r4())
                        .when(e_dir, |d| {
                            let label = if open { "Close" } else { "Open here" };
                            d.child(crate::widgets::sized_icon(
                                if open { Icon::ChevDown } else { Icon::Forward },
                                12.,
                                t.muted,
                            ))
                            .hover(|s| s.bg(t.hover_strong))
                            .tooltip(move |_, cx| crate::widgets::Tip::view(label.into(), cx))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_kids(path.clone(), cx)
                                },
                            ))
                        }),
                )
        });
        let (kind, date, size) = (
            col_shown("kind", cx),
            col_shown("date", cx),
            col_shown("size", cx),
        );
        let stripe = match mark {
            Some("only") => Some(t.accent),
            Some("newer") => Some(t.ok),
            Some("older") => Some(t.warn),
            Some("differs") => Some(t.danger),
            _ => None,
        };
        // Each row is inset from the list's sides, with round corners for its wash.
        let inner = div()
            .id(i)
            .size_full()
            .flex()
            .flex_row()
            .items_center()
            .rounded(crate::theme::size::r8())
            .when(mark == Some("same"), |d| d.text_color(t.subtle))
            .when(self.cmp.is_some(), |d| {
                d.child(
                    div()
                        .w(px(3.))
                        .h(px(16.))
                        .ml_1()
                        .rounded_full()
                        .flex_none()
                        .when_some(stripe, |d, c| d.bg(c)),
                )
            })
            .when(chosen && self.active, |d| d.bg(t.selected))
            .when(chosen && !self.active, |d| d.bg(t.selected_idle))
            .when(!chosen, |d| {
                d.hover(|s| s.bg(t.hover)).active(|s| s.bg(t.hover_strong))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .children(twisty)
                    .child(icon(
                        if e.dir { Icon::Folder } else { Icon::File },
                        if e.dir { t.accent } else { t.muted },
                    ))
                    .child(name),
            )
            .when(self.view != View::Columns && kind, |d| {
                d.child(cell(
                    if self.found.is_some() {
                        within(&self.path, &dirname(&e.path))
                    } else {
                        folder::kind(e)
                    },
                    KIND_W,
                    t,
                ))
            })
            .when(self.view != View::Columns && date, |d| {
                d.child(cell(folder::date(e.mtime), DATE_W, t))
            })
            .when(size, |d| {
                d.child(cell(
                    if e.dir {
                        String::new()
                    } else {
                        folder::human_size(e.size)
                    },
                    SIZE_W,
                    t,
                ))
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.click_row(i, ev, cx)))
            .on_drag(self.dragged(i), |d: &Dragged, _, _, cx| {
                cx.new(|_| d.clone())
            })
            .when(e_dir, |d| {
                let target = e_path.clone();
                d.drag_over::<Dragged>(move |s, _, _, cx| s.bg(theme(cx).selected))
                    .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
                        cx.stop_propagation();
                        this.dropped(d, target.clone(), window, cx)
                    }))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.right_click(Some(i), ev, cx)
                }),
            );
        div()
            .w_full()
            .h(px(ROW_H))
            .px_1p5()
            .child(inner)
            .into_any_element()
    }

    pub(super) fn toggle_view(&mut self, _: &ToggleView, _: &mut Window, cx: &mut Context<Self>) {
        self.view = match self.view {
            View::List => View::Thumbs,
            View::Thumbs => View::Columns,
            View::Columns => View::List,
        };
        if self.view == View::Columns {
            self.load(cx);
        } else {
            self.rearrange();
        }
        cx.emit(PaneEvent::Moved);
        cx.notify();
    }

    pub(super) fn toggle_hidden(
        &mut self,
        _: &ToggleHidden,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hidden = !self.hidden;
        self.tell(
            if self.hidden {
                "Hidden files are shown.".into()
            } else {
                "Hidden files aren't shown.".into()
            },
            false,
            cx,
        );
        self.load(cx);
    }

    /// A box in place of the folder's buttons, to type a path to go to (⌘L): on the computer
    /// as the system writes it, with ~ and variables; elsewhere as the device's own.
    pub(super) fn type_path(&mut self, _: &TypePath, window: &mut Window, cx: &mut Context<Self>) {
        let now = if self.src == "mac" {
            platform::native(&self.path).display().to_string()
        } else {
            self.path.clone()
        };
        let field = cx.new(|cx| TextField::new(&now, 0..now.len(), cx));
        let sub = cx.subscribe_in(&field, window, |this, _, ev: &FieldEvent, window, cx| {
            match ev {
                FieldEvent::Submit(text) => {
                    let text = text.trim();
                    let to = if this.src == "mac" {
                        let expanded = platform::expand(text);
                        platform::app_path(std::path::Path::new(&expanded))
                    } else {
                        text.to_string()
                    };
                    this.typing = None;
                    let src = this.src.clone();
                    this.go(&src, to, cx);
                }
                FieldEvent::Cancel => this.typing = None,
                FieldEvent::Changed(_) => return,
            }
            this.focus(window);
            cx.notify();
        });
        window.focus(&field.focus_handle(cx));
        self.typing = Some((field, sub));
        cx.notify();
    }

    /// Asks how much room the device has, once for each device shown.
    pub(super) fn want_space(&mut self, cx: &mut Context<Self>) {
        if self.space_of == self.src {
            return;
        }
        self.space_of = self.src.clone();
        let (dev, src) = (self.dev.clone(), self.src.clone());
        cx.spawn(async move |this, cx| {
            let space = cx
                .background_executor()
                .spawn(async move { dev.space() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.src == src {
                    this.space = space;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// "12 GB free of 64 GB" for the storage holding the folder shown.
    pub(super) fn free_text(&self) -> Option<String> {
        let inside = |s: &ferry_core::device::Space| {
            !s.path.is_empty()
                && (self.path == s.path
                    || self
                        .path
                        .starts_with(&format!("{}/", s.path.trim_end_matches('/'))))
        };
        let s = self
            .space
            .iter()
            .filter(|s| inside(s))
            .max_by_key(|s| s.path.len())
            .or_else(|| self.space.first())?;
        Some(format!(
            "{} free of {}",
            folder::human_size(s.free),
            folder::human_size(s.total)
        ))
    }
}
