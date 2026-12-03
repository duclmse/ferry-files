//! The thumbnails (made as their tiles come into view) and the column view's columns.

use super::*;

/// Lets go of pictures GPUI drew: out of its atlas, so the memory goes back. Deferred, as
/// `drop_image` only reaches the windows not being updated, and this may be called in an
/// update of the one that has them.
fn free_images(imgs: Vec<Arc<gpui::RenderImage>>, cx: &mut App) {
    if imgs.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        for i in imgs {
            cx.drop_image(i, None);
        }
    });
}

impl Pane {
    /// Forgets the thumbnails (another folder or device), freeing the pictures.
    pub(in crate::pane) fn clear_thumbs(&mut self, cx: &mut Context<Self>) {
        self.thumbs_hold = true;
        self.tiles_seen = None;
        let imgs = self.thumbs.clear();
        free_images(imgs, cx);
    }

    /// Asks for `e`'s thumbnail, once, when its tile is drawn. Asked, they wait their turn
    /// (`pump_thumbs`).
    pub(in crate::pane) fn want_thumb(&mut self, e: &Entry, cx: &mut Context<Self>) {
        if self.thumbs_hold || self.thumbs.contains(&e.path) {
            return;
        }
        let system = self.src == "mac" && platform::SYSTEM_THUMBS;
        let ext = e
            .name
            .rsplit_once('.')
            .map(|(_, x)| x.to_lowercase())
            .unwrap_or_default();
        let wanted = !e.dir
            && (system
                || (e.size <= ferry_core::preview::thumbs::MAX_SOURCE
                    && THUMB_EXTS.contains(&ext.as_str())));
        let allowed = self.src == "mac" || crate::settings::prefs_ref(cx).phone_thumbs;
        if !wanted || !allowed {
            return;
        }
        self.thumbs.ask(e.path.clone(), e.size, e.mtime);
    }

    /// Starts thumbnails for the tiles waiting that are still in view, a few at a time: the
    /// cached one, or one made from the file (ferry-core's `preview::thumbs`, as the Tauri app's
    /// thumbnails are), decoded away from the UI thread. A phone's are made one at a time
    /// (`AppState::thumb_lock`), so they don't crowd out its other work.
    pub(in crate::pane) fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        while self.thumbs.active < THUMB_WORKERS {
            let Some(req) = self.thumbs.next() else {
                break;
            };
            self.thumbs.active += 1;
            let generation = self.thumbs.generation;
            let (st, dev, key, phone) = (
                self.st.clone(),
                self.dev.clone(),
                self.cache_key(),
                self.src != "mac",
            );
            let svg = cx.svg_renderer();
            cx.spawn(async move |this, cx| {
                let (p, size, mtime) = (req.path.clone(), req.size, req.mtime);
                let made = cx
                    .background_executor()
                    .spawn(async move {
                        use ferry_core::preview::thumbs;
                        let t = match thumbs::cached(&key, &p, size, mtime) {
                            Some(t) => t,
                            None => {
                                let _one = phone.then(|| st.thumb_lock.lock());
                                thumbs::make(&key, &dev, &p, size, mtime)
                                    .unwrap_or(thumbs::Thumb::None)
                            }
                        };
                        match t {
                            thumbs::Thumb::Image(bytes, mime) => {
                                let format = if mime == "image/png" {
                                    gpui::ImageFormat::Png
                                } else {
                                    gpui::ImageFormat::Jpeg
                                };
                                gpui::Image::from_bytes(format, bytes)
                                    .to_image_data(svg)
                                    .ok()
                            }
                            thumbs::Thumb::None => None,
                        }
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.thumbs.active = this.thumbs.active.saturating_sub(1);
                    // The pane went to another folder or device meanwhile: this was for the
                    // one before.
                    if this.thumbs.generation == generation {
                        let freed = this.thumbs.put(req.path, made);
                        free_images(freed, cx);
                        this.thumbs_arrived(cx);
                    }
                    this.pump_thumbs(cx);
                });
            })
            .detach();
        }
    }

    /// Thumbnails came in: the tiles are drawn again, once for a few that come together.
    fn thumbs_arrived(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.thumb_notify, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(60))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.thumb_notify = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// The column view's columns to the left of the files: each folder the shown one is in,
    /// with the one on the way here marked. A click on a folder goes there; on a file, to its
    /// folder. Each is a list drawing only the rows in view.
    pub(in crate::pane) fn left_columns(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme(cx);
        (0..self.columns.len())
            .map(|c| {
                let n = self.columns[c].1.len();
                let scroll = self.col_scrolls.get(c).cloned().unwrap_or_default();
                div()
                    .w(px(COLUMN_W))
                    .flex_none()
                    .h_full()
                    .border_r_1()
                    .border_color(t.line)
                    .py_1()
                    .child(
                        uniform_list(
                            ("column", c),
                            n,
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                let t = theme(cx);
                                let Some((dir, es)) = this.columns.get(c) else {
                                    return vec![];
                                };
                                // The folder on the way to the one shown.
                                let next = match this.columns.get(c + 1) {
                                    Some((d, _)) => d.clone(),
                                    None => this.path.clone(),
                                };
                                let shown: Vec<(usize, Entry)> = range
                                    .filter_map(|i| es.get(i).map(|e| (i, e.clone())))
                                    .collect();
                                let (src, dir) = (this.src.clone(), dir.clone());
                                shown
                                    .into_iter()
                                    .map(|(i, e)| {
                                        let on_way = e.path == next;
                                        let (src, path, to_dir) =
                                            (src.clone(), e.path.clone(), e.dir);
                                        let dir = dir.clone();
                                        div()
                                            .id(("col-item", c * 100_000 + i))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .mx_1p5()
                                            .px_2()
                                            .h(px(ROW_H))
                                            .rounded(crate::theme::size::r8())
                                            .when(on_way, |d| d.bg(t.selected_idle))
                                            .when(!on_way, |d| d.hover(|s| s.bg(t.hover)))
                                            .child(icon(
                                                if e.dir { Icon::Folder } else { Icon::File },
                                                if e.dir { t.accent } else { t.muted },
                                            ))
                                            .child(div().flex_1().truncate().child(e.name.clone()))
                                            .when(e.dir, |d| d.child(icon(Icon::Forward, t.subtle)))
                                            // A folder opens; a file is shown picked in its
                                            // folder.
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if to_dir {
                                                    this.go(&src, path.clone(), cx)
                                                } else {
                                                    this.pending_select = Some(path.clone());
                                                    this.go(&src, dir.clone(), cx)
                                                }
                                            }))
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(scroll)
                        .size_full()
                        // A sideways swipe scrolls the strip of columns, not this one.
                        .map(|mut l| {
                            l.style().restrict_scroll_to_axis = Some(true);
                            l
                        }),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// How many tiles go in a row, for the width the view was last drawn at.
    pub(in crate::pane) fn per_row(&self) -> usize {
        ((self.view_width.get() / TILE_W).floor() as usize).max(1)
    }

    /// The files as tiles with thumbnails, a row of tiles at a time so only the rows in view are
    /// drawn (and only their thumbnails made).
    pub(in crate::pane) fn tiles(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let per = self.per_row();
        let rows = self.entries.len().div_ceil(per);
        let width = self.view_width.clone();
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                gpui::canvas(
                    move |bounds, window, _| {
                        // A new width redraws, with as many tiles in a row as now fit.
                        let w: f32 = bounds.size.width.into();
                        if (w - width.get()).abs() > 1.0 {
                            width.set(w);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                uniform_list(
                    "tiles",
                    rows,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        // The list also draws a row alone to measure them all, before the rows
                        // in view: so the tiles are only drawn here, and the last rows asked for
                        // in a frame (the ones in view) ask for their thumbnails once it's drawn.
                        if this.tiles_seen.replace(range.clone()).is_none() {
                            let me = cx.entity().downgrade();
                            cx.defer(move |cx| {
                                let _ = me.update(cx, |this, cx| this.tiles_drawn(per, cx));
                            });
                        }
                        range
                            .map(|r| {
                                let from = r * per;
                                let to = (from + per).min(this.entries.len());
                                let tiles: Vec<gpui::AnyElement> =
                                    (from..to).map(|i| this.tile(i, cx)).collect();
                                div()
                                    .id(("tile-row", r))
                                    .h(px(TILE_H))
                                    .flex()
                                    .flex_row()
                                    .children(tiles)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .size_full(),
            )
            .into_any_element()
    }

    /// The tiles of the rows drawn last (`tiles_seen`) are the ones in view: their thumbnails
    /// count as used, and those not made yet are asked for.
    fn tiles_drawn(&mut self, per: usize, cx: &mut Context<Self>) {
        let Some(rows) = self.tiles_seen.take() else {
            return;
        };
        self.thumbs.new_frame();
        let n = self.entries.len();
        for i in (rows.start * per).min(n)..(rows.end * per).min(n) {
            if self.thumbs.touch(&self.entries[i].path).is_none() {
                let e = self.entries[i].clone();
                self.want_thumb(&e, cx);
            }
        }
        self.pump_thumbs(cx);
    }

    pub(in crate::pane) fn tile(&mut self, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let e = self.entries[i].clone();
        let (e_dir, e_path) = (e.dir, e.path.clone());
        let got = self.thumbs.peek(&e.path).cloned();
        let chosen = self.selected.contains(&i);
        let about = if e.dir {
            folder::kind(&e)
        } else {
            format!("{} · {}", folder::kind(&e), folder::human_size(e.size))
        };
        let picture: gpui::AnyElement = match got {
            Some(img) => gpui::img(gpui::ImageSource::Render(img))
                .size(px(PICTURE))
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element(),
            _ => gpui::svg()
                .path(if e.dir { Icon::Folder } else { Icon::File }.path())
                .size(px(48.))
                .text_color(if e.dir { t.accent } else { t.subtle })
                .into_any_element(),
        };
        div()
            .id(("tile", i))
            .w(px(TILE_W))
            .h(px(TILE_H))
            .p_0p5()
            .flex()
            .flex_col()
            .items_center()
            .rounded_md()
            .when(chosen && self.active, |d| d.bg(t.selected))
            .when(chosen && !self.active, |d| d.bg(t.hover))
            .when(!chosen, |d| d.hover(|s| s.bg(t.hover)))
            .child(
                div()
                    .size(px(PICTURE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(picture),
            )
            // A long name takes two lines, then ends in an ellipsis; its kind and size below.
            .child(
                div()
                    .w_full()
                    .px_0p5()
                    .text_xs()
                    .text_center()
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(e.name.clone()),
            )
            .child(
                div()
                    .w_full()
                    .text_xs()
                    .text_center()
                    .text_color(t.subtle)
                    .truncate()
                    .child(about),
            )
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
            )
            .into_any_element()
    }
}
