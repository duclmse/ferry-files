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

/// Whether a call of a uniform list's closure is its measuring of the rows: GPUI draws the
/// one row `item_to_measure_index` (0 here) alone each layout (gpui 0.2.2, `measure_item`). With
/// more than one row that's `0..1`; a list of one row is drawn in full by it either way.
fn is_measure(range: &std::ops::Range<usize>, rows: usize) -> bool {
    rows > 1 && *range == (0..1)
}

impl Pane {
    /// Forgets the thumbnails (another folder or device), freeing the pictures.
    pub(in crate::pane) fn clear_thumbs(&mut self, cx: &mut Context<Self>) {
        self.thumbs_hold = true;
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
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let to =
                                                    if to_dir { path.clone() } else { dir.clone() };
                                                this.go(&src, to, cx)
                                            }))
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .size_full(),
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
                        // The list draws row 0 alone to measure its rows: not a frame of the
                        // tiles in view, so it counts for nothing (see `is_measure`).
                        let live = !is_measure(&range, rows);
                        if live {
                            // The tiles in view are the ones whose thumbnails are still wanted.
                            this.thumbs.new_frame();
                        }
                        let rows = range
                            .map(|r| {
                                let from = r * per;
                                let to = (from + per).min(this.entries.len());
                                let tiles: Vec<gpui::AnyElement> =
                                    (from..to).map(|i| this.tile(i, live, cx)).collect();
                                div()
                                    .id(("tile-row", r))
                                    .h(px(TILE_H))
                                    .flex()
                                    .flex_row()
                                    .children(tiles)
                            })
                            .collect::<Vec<_>>();
                        if live {
                            this.pump_thumbs(cx);
                        }
                        rows
                    }),
                )
                .track_scroll(self.scroll.clone())
                .size_full(),
            )
            .into_any_element()
    }

    /// `live`: the tile is in view (not drawn only to measure), so its thumbnail is asked for.
    pub(in crate::pane) fn tile(
        &mut self,
        i: usize,
        live: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let e = self.entries[i].clone();
        let (e_dir, e_path) = (e.dir, e.path.clone());
        let got = if live {
            self.thumbs.touch(&e.path).cloned()
        } else {
            self.thumbs.peek(&e.path).cloned()
        };
        if live && got.is_none() {
            self.want_thumb(&e, cx);
        }
        let chosen = self.selected.contains(&i);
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
            .p_1()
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
            .child(
                div()
                    .w_full()
                    .text_xs()
                    .text_center()
                    .truncate()
                    .child(e.name.clone()),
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

#[cfg(test)]
mod tests {
    use super::is_measure;

    #[test]
    fn the_measuring_of_row_0_is_told_from_a_real_range() {
        assert!(is_measure(&(0..1), 10));
        assert!(!is_measure(&(0..6), 10));
        assert!(!is_measure(&(3..4), 10));
        // One row: the measuring is the whole list.
        assert!(!is_measure(&(0..1), 1));
    }
}
