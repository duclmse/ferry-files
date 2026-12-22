//! What the preview shows under its title, for each kind of file.

use super::*;
use crate::scrollbar::WheelOnAxis;

impl Preview {
    /// What's shown for the file, with the way back to a ZIP it came from.
    pub(super) fn body(
        &mut self,
        window: &mut Window,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let full = self.full;
        let mut compare_body =
            matches!(self.shown, Shown::Compare(_)).then(|| self.compare_view(window, t, cx));
        // A locked archive asks for its password once, as it fails.
        if let Shown::Failed(why) = &self.shown {
            if crate::password_ask::wanted(why) && self.password_for != self.asked {
                self.password_for = self.asked;
                let why = why.clone();
                cx.defer_in(window, move |this, _, cx| this.ask_password(&why, cx));
            }
        }
        let body = match &self.shown {
            Shown::Nothing => crate::widgets::empty_state(
                Icon::Preview,
                "No preview",
                Some("Select one file to see it here.".into()),
                t,
            )
            .into_any_element(),
            Shown::Several(n, bytes) => {
                let state = crate::widgets::empty_state(
                    Icon::File,
                    format!("{n} items picked"),
                    Some(format!("{} in all.", folder::human_size(*bytes)).into()),
                    t,
                );
                if self.can_compare() {
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(state)
                        .child(crate::widgets::word_button(
                            "preview-compare",
                            Some(Icon::Compare),
                            "Compare side by side",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.start_compare(cx)),
                        ))
                        .into_any_element()
                } else if self.can_compare_text() {
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(state)
                        .child(crate::widgets::word_button(
                            "preview-compare-text",
                            Some(Icon::Compare),
                            "Compare the two files",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.start_text_compare(cx)),
                        ))
                        .into_any_element()
                } else {
                    state.into_any_element()
                }
            }
            Shown::Compare(_) => compare_body
                .take()
                .unwrap_or_else(|| div().into_any_element()),
            // The next picture is being read: stay full screen, on black, and keep the keys.
            Shown::Loading(name) if full => {
                let vp = window.viewport_size();
                let shown = div()
                    .id("picture-full")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::picture_keys))
                    .w(vp.width)
                    .h(vp.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::black())
                    .text_color(t.muted)
                    .child(format!("Reading {name}…"));
                div()
                    .flex_1()
                    .child(note(
                        "Shown full screen (F or Esc to leave).".into(),
                        t.muted,
                    ))
                    .child(
                        gpui::deferred(
                            gpui::anchored()
                                .position(gpui::point(px(0.), px(0.)))
                                .child(shown),
                        )
                        .with_priority(2),
                    )
                    .into_any_element()
            }
            Shown::Loading(name) => note(format!("Reading {name}…"), t.muted),
            Shown::Bytes(_, view) => div()
                .flex_1()
                .min_h_0()
                .child(view.clone())
                .into_any_element(),
            Shown::ToBytes(_) | Shown::ToEpub(_) | Shown::ToOffice(..) | Shown::ToPatch(..) => {
                note(String::new(), t.muted)
            }
            Shown::Office(_, view) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(view.clone())
                .into_any_element(),
            Shown::Patch(_, view) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(view.clone())
                .into_any_element(),
            Shown::Epub(_, view) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(view.clone())
                .into_any_element(),
            Shown::Zip { tree, .. } => self.zip_view(tree, t, cx),
            Shown::Message(_, words) => note(words.clone(), t.muted),
            // What went wrong, then what's known of the file, as for one it doesn't show.
            Shown::Failed(why) => div()
                .flex()
                .flex_col()
                .items_start()
                .child(note(why.clone(), t.danger))
                .child(div().px_4().child(if crate::password_ask::wanted(why) {
                    let why = why.clone();
                    crate::widgets::icon_button(
                        "preview-password",
                        Icon::Lock,
                        "Type the password",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.ask_password(&why, cx)),
                    )
                    .into_any_element()
                } else {
                    crate::widgets::icon_button(
                        "preview-retry",
                        Icon::Refresh,
                        "Try again",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.showing = None;
                            this.load(cx);
                        }),
                    )
                    .into_any_element()
                }))
                .children(
                    self.last
                        .as_ref()
                        .filter(|_| self.context.is_none())
                        .map(|(_, _, e)| about(e, None, (None, None), t).w_full().pt_4()),
                )
                .into_any_element(),
            Shown::ToPlayer(_) => note(String::new(), t.muted),
            Shown::Popped(name) => note(
                format!("{name} is playing in a window of its own."),
                t.muted,
            ),
            Shown::NoFfmpeg(e) => self.no_ffmpeg(e, t, cx),
            Shown::Player(_, view) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().child(view.clone()))
                .into_any_element(),
            Shown::Picture(_, image, _) => self.picture_view(image, window, t, cx),
            Shown::Font(_, family) => font_view(family, t),
            Shown::FontBytes(..) => note(String::new(), t.muted),
            Shown::About(e) => self.about_view(e, t, cx),
            Shown::Pdf(_, view) => div()
                .flex_1()
                .min_h_0()
                .child(view.clone())
                .into_any_element(),
            Shown::Opened(..) => note(String::new(), t.muted),
            Shown::Text { lines, next, .. } => self.text_view(lines, *next, window, t, cx),
        };
        // A file opened from the preview's listing of a ZIP: the way back to it.
        match &self.context {
            Some(c) if c.back => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .px_3()
                        .pb_1()
                        .child(crate::widgets::icon_button(
                            "zip-back",
                            Icon::Left,
                            "Back to the archive",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.zip_back(cx)),
                        )),
                )
                .child(body)
                .into_any_element(),
            _ => body,
        }
    }

    /// A ZIP's entries as a tree, folders opened in place.
    pub(super) fn zip_view(&self, tree: &ZipTree, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let n = tree.visible.len();
        let more = (tree.total as usize).saturating_sub(tree.nodes.len());
        let summary = tree.summary.clone();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .pb_1()
                    .text_xs()
                    .text_color(t.subtle)
                    .child(summary),
            )
            .child(
                uniform_list(
                    "zip-rows",
                    n,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let t = theme(cx);
                        let Shown::Zip { tree, .. } = &this.shown else {
                            return vec![];
                        };
                        // An archive unpacked from another for the preview has no lasting place to
                        // copy from.
                        let archive = this
                            .last
                            .as_ref()
                            .filter(|_| this.context.is_none())
                            .map(|l| l.2.path.clone());
                        range
                            .filter_map(|i| {
                                let at = *tree.visible.get(i)?;
                                tree.nodes.get(at).map(|r| (i, at, r))
                            })
                            .map(|(i, at, r)| {
                                let open = tree.open.contains(&r.path);
                                let pdf = !r.dir && ext(&r.name) == "pdf";
                                let path = archive
                                    .as_ref()
                                    .and_then(|a| ferry_core::inside::path_in(a, &r.path));
                                let tip =
                                    SharedString::from(r.path.trim_end_matches('/').to_string());
                                div()
                                    .id(i)
                                    .h(px(26.))
                                    .mx_1p5()
                                    .px_2()
                                    .pl(px(8. + 16. * r.depth as f32))
                                    .rounded(crate::theme::size::r8())
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .hover(|s| s.bg(t.hover))
                                    .when_some(path, |d, path| {
                                        d.on_mouse_down(
                                            gpui::MouseButton::Right,
                                            cx.listener(
                                                move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    this.zip_menu =
                                                        Some((ev.position, path.clone()));
                                                    cx.notify();
                                                },
                                            ),
                                        )
                                    })
                                    .when(r.dir || pdf, |d| {
                                        d.cursor_pointer().on_click(
                                            cx.listener(move |this, _, _, cx| this.zip_row(at, cx)),
                                        )
                                    })
                                    .child(if r.dir {
                                        let c =
                                            crate::widgets::sized_icon(Icon::Right, 12., t.subtle);
                                        if open {
                                            c.with_transformation(gpui::Transformation::rotate(
                                                gpui::percentage(0.25),
                                            ))
                                            .into_any_element()
                                        } else {
                                            c.into_any_element()
                                        }
                                    } else {
                                        div().w(px(12.)).flex_none().into_any_element()
                                    })
                                    .child(crate::widgets::icon(
                                        if r.dir { Icon::Folder } else { Icon::File },
                                        if r.dir { t.accent } else { t.subtle },
                                    ))
                                    .child(
                                        div()
                                            .id(("zip-name", i))
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(r.name.clone())
                                            .tooltip(move |_, cx| {
                                                crate::widgets::Tip::view(tip.clone(), cx)
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.subtle)
                                            .child(folder::human_size(r.size)),
                                    )
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .scrollbars(),
            )
            .when(more > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_1p5()
                        .text_xs()
                        .text_color(t.subtle)
                        .child(format!("{more} more items aren't listed.")),
                )
            })
            .into_any_element()
    }

    /// What's known of a file it doesn't show, and Open in Databases for a database.
    fn about_view(&self, e: &Entry, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let thumb = self
            .about_thumb
            .as_ref()
            .filter(|(p, _)| *p == e.path)
            .map(|(_, r)| r.clone());
        let e2 = e.clone();
        let dir_kids = self
            .dir_kids
            .as_ref()
            .filter(|(p, _)| e.dir && *p == e.path)
            .map(|(_, kids)| children_words(*kids));
        // A folder that could be listed can be counted, when asked.
        let dir_size = match self
            .dir_size
            .as_ref()
            .filter(|(p, _)| e.dir && *p == e.path)
        {
            Some((_, size)) => Some(div().child(folder_size_words(*size)).into_any_element()),
            None if dir_kids.is_some() => Some(
                crate::widgets::icon_button(
                    "preview-count-size",
                    Icon::Sum,
                    "Count the size of everything in it",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.count_size(cx)),
                )
                .into_any_element(),
            ),
            None => None,
        };
        about(e, thumb, (dir_kids, dir_size), t)
            .when(!e.dir && crate::db::queries(&e.name), |d| {
                d.child(
                    div()
                        .pt_3()
                        .flex()
                        .flex_row()
                        .child(crate::widgets::icon_button(
                            "preview-open-db",
                            Icon::Database,
                            "Open in Databases",
                            true,
                            t,
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(PreviewEvent::OpenDb(e2.clone()))
                            }),
                        )),
                )
            })
            .into_any_element()
    }

    /// The longest line (in characters, as the font is monospaced), found again only when lines
    /// were added: pieces are only ever put after the last line, or joined to it.
    fn widest_line(&self, lines: &[Line]) -> usize {
        let key = (lines.len(), lines.last().map_or(0, |l| l.0.len()));
        let (had, i) = self.widest.get();
        if had == key {
            return i;
        }
        let i = text::widest(lines);
        self.widest.set((key, i));
        i
    }

    /// Text a line at a time, wrapped or not, with the find bar.
    fn text_view(
        &self,
        lines: &[Line],
        next: Option<u64>,
        window: &mut Window,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefs = crate::settings::prefs(cx);
        let (wrap, numbers) = (prefs.wrap_text, prefs.line_numbers);
        let n = lines.len();
        let list_el = if n == 0 && next.is_none() {
            note("Empty".into(), t.muted)
        } else if wrap {
            let me = cx.entity().downgrade();
            crate::scrollbar::list(
                "preview-wrapped",
                list(self.wrapped.clone(), move |i, _, cx| {
                    let Some(me) = me.upgrade() else {
                        return div().into_any_element();
                    };
                    me.update(cx, |this, cx| this.text_row(i, numbers, true, cx))
                })
                .flex_1()
                .font_family(MONO)
                .text_xs()
                .py_1(),
                &self.wrapped,
            )
            .into_any_element()
        } else {
            let lines = uniform_list(
                "preview-lines",
                n + 1,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    if range.end + 40 >= n {
                        this.more(cx);
                    }
                    range
                        .map(|i| this.text_row(i, numbers, false, cx))
                        .collect()
                }),
            )
            .with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
            // The list is as wide as the row it measures (the first, unless told), so a short
            // first line would keep the long ones from scrolling sideways.
            .with_width_from_item(Some(self.widest_line(lines)))
            .track_scroll(&self.lines_scroll)
            .flex_1()
            .py_1();
            crate::scrollbar::uniform(lines, Some(&self.lines_scroll)).into_any_element()
        };
        let find_bar = self.find_bar(t, window, cx);
        // Selecting: the pane's copy and select-all keys act on this while it has focus.
        div()
            .id("preview-text")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .key_context("PreviewText")
            .on_action(cx.listener(Self::copy_text))
            .on_action(cx.listener(Self::select_all_text))
            .on_action(
                cx.listener(|this, _: &find::FindInText, window, cx| this.open_find(window, cx)),
            )
            .on_action(cx.listener(|this, _: &find::FindNextInText, _, cx| this.step_find(1, cx)))
            .on_action(
                cx.listener(|this, _: &find::FindPreviousInText, _, cx| this.step_find(-1, cx)),
            )
            .on_action(cx.listener(|this, _: &find::CloseTextFind, _, cx| {
                if this.find.is_on() {
                    this.close_find(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.selecting = false),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.selecting = false),
            )
            .children(find_bar)
            .child(list_el)
            .into_any_element()
    }
}

/// A font's letters and a line of it at several sizes.
fn font_view(family: &SharedString, t: Theme) -> AnyElement {
    let sample = |size: f32| {
        div()
            .flex()
            .flex_row()
            .items_baseline()
            .gap_3()
            .child(
                div()
                    .w(px(24.))
                    .flex_none()
                    .text_xs()
                    .text_color(t.subtle)
                    .child(format!("{size}")),
            )
            .child(
                div()
                    .font_family(family.clone())
                    .text_size(px(size))
                    .child("The quick brown fox jumps over the lazy dog"),
            )
    };
    div()
        .id("font-sample")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .wheel_on_axis()
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .font_family(family.clone())
                .text_size(px(20.))
                .pb_2()
                .child("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
                .child("abcdefghijklmnopqrstuvwxyz")
                .child("0123456789 !?&@#%(){}"),
        )
        .children([12., 16., 24., 36., 56.].map(sample))
        .scrollbars()
        .into_any_element()
}

/// What a folder holds itself, for its card: "3 folders, 12 files", "1 file", "Nothing".
fn children_words((folders, files): (u64, u64)) -> String {
    let count = |n: u64, one: &str, many: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{} {many}", crate::pane::grouped(n)),
    };
    match (folders, files) {
        (0, 0) => "Nothing".into(),
        (0, f) => count(f, "file", "files"),
        (d, 0) => count(d, "folder", "folders"),
        (d, f) => format!(
            "{}, {}",
            count(d, "folder", "folders"),
            count(f, "file", "files")
        ),
    }
}

/// A folder's size for its card: "1.2 GB in 3,456 files", or that it's still being counted.
fn folder_size_words(size: Option<Counted>) -> String {
    let Some(c) = size else {
        return "Counting…".into();
    };
    let files = match c.files {
        1 => "1 file".to_string(),
        n => format!("{} files", crate::pane::grouped(n)),
    };
    let size = folder::human_size(c.bytes);
    if c.more {
        format!("At least {size} in {files}, from the index; counting the folders it leaves out…")
    } else {
        format!("{size} in {files}")
    }
}

#[cfg(test)]
mod size_tests {
    #[test]
    fn a_folder_size_is_said_in_words() {
        let counted = |files, bytes, more| Some(super::Counted { files, bytes, more });
        assert_eq!(super::folder_size_words(None), "Counting…");
        let one = super::folder_size_words(counted(1, 10, false));
        assert!(one.ends_with(" in 1 file"), "{one}");
        let many = super::folder_size_words(counted(12_345, 5_000_000, false));
        assert!(many.ends_with(" in 12,345 files"), "{many}");
        let part = super::folder_size_words(counted(12_345, 5_000_000, true));
        assert!(part.starts_with("At least "), "{part}");
        assert!(
            part.ends_with("counting the folders it leaves out…"),
            "{part}"
        );
        assert_eq!(super::children_words((0, 0)), "Nothing");
        assert_eq!(super::children_words((1, 0)), "1 folder");
        assert_eq!(super::children_words((0, 1)), "1 file");
        assert_eq!(super::children_words((3, 1_200)), "3 folders, 1,200 files");
    }
}

#[cfg(test)]
mod width_tests {
    use gpui::{
        div, prelude::*, px, uniform_list, Context, ListHorizontalSizingBehavior,
        UniformListScrollHandle, Window,
    };

    /// Lines as the preview lists them, unwrapped: the list measured at `measure`.
    struct Lines {
        measure: usize,
        scroll: UniformListScrollHandle,
    }

    impl Render for Lines {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let lines = ["a".to_string(), "x".repeat(300)];
            div().size_full().flex().child(
                uniform_list("lines", lines.len(), move |r, _, _| {
                    r.map(|i| {
                        div()
                            .w_full()
                            .h(px(16.))
                            .whitespace_nowrap()
                            .child(lines[i].clone())
                    })
                    .collect()
                })
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .with_width_from_item(Some(self.measure))
                .track_scroll(&self.scroll)
                .flex_1(),
            )
        }
    }

    /// How far a sideways swipe takes the lines, measured at `measure`.
    fn swiped(measure: usize, cx: &mut gpui::TestAppContext) -> f32 {
        let scroll = UniformListScrollHandle::new();
        let s = scroll.clone();
        let (_, cx) = cx.add_window_view(|_, _| Lines { measure, scroll: s });
        cx.simulate_resize(gpui::size(px(300.), px(200.)));
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
        cx.simulate_event(gpui::ScrollEvent {
            source: gpui::ScrollSource::Pointer,
            position: gpui::point(px(100.), px(8.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(-200.), px(0.))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx)
        });
        let h = scroll.0.borrow().base_handle.clone();
        // The room the scroll bar draws its sideways bar for.
        assert_eq!(h.max_offset().x > px(0.), measure == 1);
        f32::from(h.offset().x)
    }

    /// The list is as wide as the row it measures: measured at a short first line, the long one
    /// can't be scrolled to; measured at the longest (as `widest_line` picks), it can.
    #[gpui::test]
    fn long_lines_scroll_sideways_after_a_short_first_one(cx: &mut gpui::TestAppContext) {
        assert_eq!(swiped(0, cx), 0.);
        let x = swiped(1, cx);
        assert!(x < -100., "{x}");
    }
}
