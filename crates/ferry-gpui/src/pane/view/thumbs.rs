//! The thumbnails (made as their tiles come into view) and the column view's columns.

use super::*;

impl Pane {
    /// Asks for `e`'s thumbnail, once, when its tile is drawn: the cached one, or one made from
    /// the file (ferry-core's `preview::thumbs`, as the Tauri app's thumbnails are). A phone's are
    /// made one at a time (`AppState::thumb_lock`), so they don't crowd out its other work.
    pub(in crate::pane) fn want_thumb(&mut self, e: &Entry, cx: &mut Context<Self>) {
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
        let allowed = self.src == "mac" || crate::settings::prefs(cx).phone_thumbs;
        if !wanted || !allowed || self.thumbs.contains_key(&e.path) {
            return;
        }
        // Kept to a few screens' worth; what's dropped is asked for again (and read from the disk
        // cache) when its tile comes back.
        if self.thumbs.len() >= THUMBS_KEPT {
            self.thumbs.clear();
        }
        self.thumbs.insert(e.path.clone(), Thumb::Asked);
        let (st, dev, key, phone) = (
            self.st.clone(),
            self.dev.clone(),
            self.cache_key(),
            self.src != "mac",
        );
        let (path, size, mtime) = (e.path.clone(), e.size, e.mtime);
        let asked_key = key.clone();
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let made = cx
                .background_executor()
                .spawn(async move {
                    use ferry_core::preview::thumbs;
                    if let Some(t) = thumbs::cached(&key, &p, size, mtime) {
                        return t;
                    }
                    let _one = phone.then(|| st.thumb_lock.lock());
                    thumbs::make(&key, &dev, &p, size, mtime).unwrap_or(thumbs::Thumb::None)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // The pane went to another device meanwhile: the picture is for its path there.
                if this.cache_key() != asked_key {
                    return;
                }
                let got = match made {
                    ferry_core::preview::thumbs::Thumb::Image(bytes, mime) => {
                        let format = if mime == "image/png" {
                            gpui::ImageFormat::Png
                        } else {
                            gpui::ImageFormat::Jpeg
                        };
                        Thumb::Got(Arc::new(gpui::Image::from_bytes(format, bytes)))
                    }
                    ferry_core::preview::thumbs::Thumb::None => Thumb::None,
                };
                this.thumbs.insert(path, got);
                cx.notify();
            });
        })
        .detach();
    }

    /// The column view's columns to the left of the files: each folder the shown one is in,
    /// with the one on the way here marked. A click on a folder goes there; on a file, to its
    /// folder.
    pub(in crate::pane) fn left_columns(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme(cx);
        let src = self.src.clone();
        let n = self.columns.len();
        self.columns
            .iter()
            .enumerate()
            .map(|(c, (dir, es))| {
                // The folder on the way to the one shown.
                let next = match self.columns.get(c + 1) {
                    Some((d, _)) => d.clone(),
                    None => self.path.clone(),
                };
                let mut col = div()
                    .id(("column", c))
                    .w(px(COLUMN_W))
                    .flex_none()
                    .h_full()
                    .overflow_y_scroll()
                    .border_r_1()
                    .border_color(t.line)
                    .py_1();
                for (i, e) in es.iter().enumerate() {
                    let on_way = e.path == next;
                    let (src, path, to_dir) = (src.clone(), e.path.clone(), e.dir);
                    let dir = dir.clone();
                    col = col.child(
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
                                let to = if to_dir { path.clone() } else { dir.clone() };
                                this.go(&src, to, cx)
                            })),
                    );
                }
                let _ = n;
                col.into_any_element()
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

    pub(in crate::pane) fn tile(&mut self, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let e = self.entries[i].clone();
        let (e_dir, e_path) = (e.dir, e.path.clone());
        self.want_thumb(&e, cx);
        let chosen = self.selected.contains(&i);
        let picture: gpui::AnyElement = match self.thumbs.get(&e.path) {
            Some(Thumb::Got(img)) => gpui::img(img.clone())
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
