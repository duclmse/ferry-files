//! The thumbnails, made as their tiles come into view.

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

    /// Starts thumbnails for the tiles waiting that are still in view, `thumb_workers` at a
    /// time: the cached one, or one made from the file (ferry-core's `preview::thumbs`, as the
    /// Tauri app's thumbnails are), decoded away from the UI thread. A phone's are made one at a
    /// time (`AppState::thumb_lock`), so they don't crowd out its other work.
    pub(in crate::pane) fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        while self.thumbs.active < thumb_workers(&self.src) {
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

    /// How many tiles go in a row, for the width the view was last drawn at.
    pub(in crate::pane) fn per_row(&self) -> usize {
        ((self.view_width.get() / TILE_W).floor() as usize).max(1)
    }

    /// The room each tile has in its row: the row's width shared by the tiles in it, so the
    /// room left over goes between them, evenly, as the pane is made wider.
    pub(in crate::pane) fn tile_cell(&self) -> f32 {
        (self.view_width.get() / self.per_row() as f32)
            .floor()
            .max(TILE_W)
    }

    /// The files as tiles with thumbnails, a row of tiles at a time so only the rows in view are
    /// drawn (and only their thumbnails made).
    pub(in crate::pane) fn tiles(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let per = self.per_row();
        let cell = self.tile_cell();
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
                            // Drawn again next frame: `refresh` while drawing does nothing.
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(crate::scrollbar::uniform(
                uniform_list(
                    "tiles",
                    rows,
                    cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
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
                                // Each tile in the middle of its share of the row; a last row
                                // that isn't full lines up with the ones above it.
                                let tiles: Vec<gpui::AnyElement> = (from..to)
                                    .map(|i| {
                                        div()
                                            .w(px(cell))
                                            .flex_none()
                                            .flex()
                                            .justify_center()
                                            .child(this.tile(i, window, cx))
                                            .into_any_element()
                                    })
                                    .collect();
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
                Some(&self.scroll),
            ))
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

    pub(in crate::pane) fn tile(
        &mut self,
        i: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let e = self.entries[i].clone();
        let (e_dir, e_path) = (e.dir, e.path.clone());
        let got = self.thumbs.peek(&e.path).cloned();
        let chosen = self.selected.contains(&i);
        let (line1, line2) = two_lines(&e.name, TILE_W - 8., window, cx);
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
            .rounded(crate::theme::size::r6())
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
            // A long name takes two lines, the second cut with an ellipsis when the rest doesn't
            // fit; its kind and size below.
            .child(
                div()
                    .w_full()
                    .px_0p5()
                    .text_xs()
                    .text_center()
                    .child(div().truncate().child(line1))
                    .children(line2.map(|l| div().truncate().child(l))),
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
            // A middle click opens a folder in a new tab.
            .when(e_dir, |d| {
                let path = e_path.clone();
                d.on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |_, _, _, cx| cx.emit(PaneEvent::OpenTab(path.clone()))),
                )
            })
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

/// `name` as the tile's two lines: the first as much as fits in `width` (broken after a word
/// when it can be), the rest for the second. A second line that doesn't fit is cut to what
/// fits with an ellipsis, so neither line runs past the tile's edges.
fn two_lines(name: &str, width: f32, window: &Window, cx: &App) -> (String, Option<String>) {
    // As drawn: the window's font at text_xs (0.75 rem).
    let size = window.rem_size() * 0.75;
    let mut wrapper = cx
        .text_system()
        .line_wrapper(window.text_style().font(), size);
    // Where `s` first breaks in `width`, if it does.
    let mut breaks = |s: &str| {
        let parts = [gpui::LineFragment::text(s)];
        let ix = wrapper.wrap_line(&parts, px(width)).next().map(|b| b.ix);
        ix
    };
    let first = breaks(name);
    match first {
        Some(ix) if ix > 0 && ix < name.len() && name.is_char_boundary(ix) => {
            let rest = name[ix..].trim_start();
            let second = if breaks(rest).is_none() {
                rest.to_string()
            } else {
                let chars: Vec<char> = rest.chars().collect();
                (1..chars.len())
                    .rev()
                    .map(|keep| format!("{}…", chars[..keep].iter().collect::<String>()))
                    .find(|s| breaks(s).is_none())
                    .unwrap_or_else(|| "…".to_string())
            };
            (name[..ix].trim_end().to_string(), Some(second))
        }
        _ => (name.to_string(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_long_name_ends_in_an_ellipsis(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let name = "holiday_photos_from_the_long_summer_trip_to_the_coast.zip";
            let (one, two) = two_lines(name, TILE_W - 8., window, cx);
            let two = two.expect("two lines");
            assert!(name.starts_with(&one), "{one}");
            let head = two.strip_suffix('…').expect("an ellipsis");
            assert!(
                name[one.len()..].starts_with(head) && !head.is_empty(),
                "{two}"
            );
            let (one, two) = two_lines("holiday_photos_2024.zip", TILE_W - 8., window, cx);
            assert_eq!(
                format!("{one}{}", two.unwrap_or_default()),
                "holiday_photos_2024.zip"
            );
        });
    }
}
