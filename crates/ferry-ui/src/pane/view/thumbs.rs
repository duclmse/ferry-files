//! The thumbnails, made as their tiles come into view. Grouped, each group's heading comes
//! before its tiles, which start a row of their own (`Slot`).

use super::*;

/// How many slots a row of tiles takes in a grouped list; a heading takes one, so a slot must
/// be as high as a heading (`size::row`, 32) or it runs on over the tiles under it.
const SPAN: usize = 4;

/// A slot's height in a grouped list: the list's rows must all be as high, so a row of tiles
/// spans `SPAN` slots, drawn from its first and overflowing the rest.
pub(in crate::pane) fn unit() -> f32 {
    TILE_STEP / SPAN as f32
}

/// A slot of the grouped thumbnails: a group's heading (its name and count), a row of tiles
/// (the items from..to), or the rest of a row's height (how many slots back it starts).
#[derive(Clone, Debug, PartialEq)]
pub(in crate::pane) enum Slot {
    Head(String, usize),
    Tiles(usize, usize),
    Under(usize),
}

/// The slots for `rows` (headings and items, in order), `per` tiles to a row: each group's
/// tiles start a row of their own.
pub(in crate::pane) fn slots_of(rows: &[Row], per: usize) -> Vec<Slot> {
    let mut out = vec![];
    let mut run: Option<(usize, usize)> = None;
    let flush = |out: &mut Vec<Slot>, run: &mut Option<(usize, usize)>| {
        if let Some((from, to)) = run.take() {
            let mut a = from;
            while a < to {
                let b = (a + per).min(to);
                out.push(Slot::Tiles(a, b));
                out.extend((1..SPAN).map(Slot::Under));
                a = b;
            }
        }
    };
    for r in rows {
        match r {
            Row::Head(name, n) => {
                flush(&mut out, &mut run);
                out.push(Slot::Head(name.clone(), *n));
            }
            Row::Item(i) => {
                run = match run {
                    Some((from, to)) if to == *i => Some((from, to + 1)),
                    other => {
                        let mut other = other;
                        flush(&mut out, &mut other);
                        Some((*i, *i + 1))
                    }
                };
            }
        }
    }
    flush(&mut out, &mut run);
    out
}

/// The row of tiles slot `s` is part of: its first slot and items.
pub(in crate::pane) fn row_at(slots: &[Slot], s: usize) -> Option<(usize, usize, usize)> {
    let start = match slots.get(s)? {
        Slot::Head(..) => return None,
        Slot::Tiles(..) => s,
        Slot::Under(k) => s.checked_sub(*k)?,
    };
    match slots.get(start)? {
        Slot::Tiles(a, b) => Some((start, *a, *b)),
        _ => None,
    }
}

/// The tiles a rectangle from `a` to `b` touches in grouped slots, each tile `w` wide and each
/// slot `h` high, `per` to a row.
pub(in crate::pane) fn slots_hit(
    slots: &[Slot],
    a: gpui::Point<f32>,
    b: gpui::Point<f32>,
    (w, h): (f32, f32),
    per: usize,
) -> Vec<usize> {
    let (left, right) = (a.x.min(b.x).max(0.), a.x.max(b.x).max(0.));
    let first_col = (left / w).floor() as usize;
    if first_col >= per || slots.is_empty() {
        return vec![];
    }
    let last_col = ((right / w).floor() as usize).min(per - 1);
    let (top, bottom) = (a.y.min(b.y).max(0.), a.y.max(b.y).max(0.));
    let first = (top / h).floor() as usize;
    let last = ((bottom / h).floor() as usize).min(slots.len() - 1);
    let mut out = vec![];
    let mut seen = None;
    for s in first..=last.max(first).min(slots.len() - 1) {
        let Some((start, from, to)) = row_at(slots, s) else {
            continue;
        };
        if seen == Some(start) {
            continue;
        }
        seen = Some(start);
        out.extend((first_col..=last_col).map(|c| from + c).filter(|&i| i < to));
    }
    out
}

/// Where ↑ (`down` false) or ↓ goes from item `i` in grouped slots: the same place in the row
/// above or below, or that row's last tile when it's shorter.
pub(in crate::pane) fn slot_step(slots: &[Slot], i: usize, down: bool) -> Option<usize> {
    let rows: Vec<(usize, usize)> = slots
        .iter()
        .filter_map(|s| match s {
            Slot::Tiles(a, b) => Some((*a, *b)),
            _ => None,
        })
        .collect();
    let at = rows.iter().position(|(a, b)| (*a..*b).contains(&i))?;
    let col = i - rows[at].0;
    let to = if down {
        rows.get(at + 1)?
    } else {
        rows.get(at.checked_sub(1)?)?
    };
    Some((to.0 + col).min(to.1 - 1))
}

impl Pane {
    /// The grouped thumbnails' slots, `per` to a row; None when they aren't grouped.
    pub(in crate::pane) fn tile_slots(&self) -> Option<Vec<Slot>> {
        (self.view == View::Thumbs && self.rows.iter().any(|r| matches!(r, Row::Head(..))))
            .then(|| slots_of(&self.rows, self.per_row()))
    }

    /// Forgets the thumbnails (another folder or device), freeing the pictures.
    pub(in crate::pane) fn clear_thumbs(&mut self) {
        self.thumbs_hold = true;
        self.tiles_seen = None;
        let imgs = self.thumbs.clear();
        self.doomed_thumbs.extend(imgs);
    }

    /// Asks for `e`'s thumbnail, once, when its tile is drawn. Asked, they wait their turn
    /// (`pump_thumbs`).
    pub(in crate::pane) fn want_thumb(&mut self, e: &Entry, cx: &mut Context<Self>) {
        if self.thumbs_hold || self.thumbs.contains(&e.path) {
            return;
        }
        let system = self.on_disk() && platform::SYSTEM_THUMBS;
        let wanted = !e.dir && (system || ferry_core::preview::thumbs::wanted(&e.name, e.size));
        let allowed = self.src == "pc" || crate::settings::prefs_ref(cx).phone_thumbs;
        if !wanted || !allowed {
            return;
        }
        self.thumbs.ask(e.path.clone(), e.size, e.mtime);
    }

    /// Starts thumbnails for the tiles waiting that are still in view, `thumb_workers` at a time:
    /// the cached one, or one made from the file (ferry-core's `preview::thumbs`), decoded away
    /// from the UI thread. A phone's are made one at a time (`AppState::thumb_lock`), so they don't
    /// crowd out its other work.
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
                !self.on_disk(),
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
                        this.doomed_thumbs.extend(freed);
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
        let slots = self.tile_slots().map(Rc::new);
        let rows = match &slots {
            Some(s) => s.len(),
            None => self.entries.len().div_ceil(per),
        };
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
                        let first = range.start;
                        range
                            .map(|r| {
                                // Grouped: a heading, or a row of tiles from its first slot (or,
                                // scrolled partly out of view, from the first slot drawn).
                                let (from, to, lift) = match slots.as_deref() {
                                    None => {
                                        let from = r * per;
                                        (from, (from + per).min(this.entries.len()), None)
                                    }
                                    Some(slots) => match &slots[r] {
                                        Slot::Head(name, count) => {
                                            let open = this.group_open(name);
                                            return div()
                                                .id(("tile-slot", r))
                                                .h(px(unit()))
                                                .child(head_row(r, name.clone(), *count, open, cx))
                                                .into_any_element();
                                        }
                                        Slot::Tiles(a, b) => (*a, *b, Some(0)),
                                        Slot::Under(k) if r == first => (
                                            match row_at(slots, r) {
                                                Some((_, a, _)) => a,
                                                None => 0,
                                            },
                                            match row_at(slots, r) {
                                                Some((_, _, b)) => b,
                                                None => 0,
                                            },
                                            Some(*k),
                                        ),
                                        Slot::Under(_) => {
                                            return div()
                                                .id(("tile-slot", r))
                                                .h(px(unit()))
                                                .into_any_element();
                                        }
                                    },
                                };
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
                                let row = div()
                                    .id(("tile-row", r))
                                    .h(px(TILE_STEP))
                                    .flex()
                                    .flex_row()
                                    .children(tiles);
                                match lift {
                                    None => row.into_any_element(),
                                    // A slot as high as the others, the row overflowing it.
                                    Some(k) => div()
                                        .id(("tile-slot", r))
                                        .h(px(unit()))
                                        .relative()
                                        .child(
                                            row.absolute()
                                                .left_0()
                                                .w_full()
                                                .top(px(-(k as f32) * unit())),
                                        )
                                        .into_any_element(),
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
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
        let items = match self.tile_slots() {
            // Grouped: the items of the rows the slots drawn are part of.
            Some(slots) => {
                let mut items = vec![];
                let mut seen = None;
                for s in rows.clone() {
                    if let Some((start, a, b)) = row_at(&slots, s)
                        && seen != Some(start)
                    {
                        seen = Some(start);
                        items.extend(a..b);
                    }
                }
                items
            }
            None => ((rows.start * per).min(n)..(rows.end * per).min(n)).collect(),
        };
        for i in items {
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
        let (line1, line2) = two_lines(&e.name, e.dir, TILE_W - 8., window, cx);
        let renaming = match &self.edit {
            Some((Edit::Rename(p, f), _)) if *p == e.path => Some(f.clone()),
            _ => None,
        };
        let about = if e.dir {
            folder::kind(&e)
        } else {
            format!("{} · {}", folder::kind(&e), folder::human_size(e.size))
        };
        let picture: gpui::AnyElement = match got {
            Some(img) => {
                // As big as fits, at its own shape: a wide picture is no taller than it is, so
                // it sits right on the name rather than in the middle of a square.
                let s = img.size(0);
                let (w, h) = (s.width.0.max(1) as f32, s.height.0.max(1) as f32);
                let k = (PICTURE - PICTURE_GAP) / w.max(h);
                gpui::img(gpui::ImageSource::Render(img))
                    .w(px((w * k).round()))
                    .h(px((h * k).round()))
                    .object_fit(gpui::ObjectFit::Contain)
                    .into_any_element()
            }
            _ => gpui::svg()
                .path(
                    if e.dir {
                        Icon::BigFolder
                    } else {
                        Icon::BigFile
                    }
                    .path(),
                )
                .size(px(TILE_ICON))
                .debug_selector(|| format!("tile-icon-{i}"))
                .text_color(if e.dir { t.accent } else { t.subtle })
                .into_any_element(),
        };
        let tip: SharedString = e.name.clone().into();
        let hidden = e.is_hidden();
        div()
            .id(("tile", i))
            .debug_selector(|| format!("tile-{i}"))
            .map(|d| self.said_as(i, chosen, d))
            // Its whole name, which the tile cuts short.
            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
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
                // At the bottom of its square, just over the name.
                div()
                    .size(px(PICTURE))
                    .pb(px(PICTURE_GAP))
                    .flex()
                    .items_end()
                    .justify_center()
                    .when(hidden, |d| d.opacity(HIDDEN_DIM))
                    .child(picture),
            )
            // A long name takes two lines, the second cut with an ellipsis when the rest doesn't
            // fit; its kind and size below. Being renamed, the field to type the name in instead,
            // in the room of the two lines.
            .child(match renaming {
                Some(f) => div()
                    .w_full()
                    .h(px(2. * TILE_LINE))
                    .flex()
                    .items_center()
                    .text_xs()
                    .child(crate::text_field::in_row(f).h(px(TILE_LINE + 8.))),
                None => div()
                    .w_full()
                    .px_0p5()
                    .when(hidden, |d| d.opacity(HIDDEN_DIM))
                    .text_xs()
                    .line_height(px(TILE_LINE))
                    .text_center()
                    .child(div().truncate().child(line1))
                    .children(line2.map(|l| div().truncate().child(l))),
            })
            .child(
                div()
                    .w_full()
                    .mt(px(2.))
                    .text_xs()
                    .line_height(px(TILE_LINE))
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
            .on_drag(self.dragged(i), |d: &Dragged, at, _, cx| {
                crate::pane::drag::start_drag(d, at, cx)
            })
            .drags_out()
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
/// fits with an ellipsis, so neither line runs past the tile's edges; a file's extension (not a
/// folder's) is kept after the ellipsis where there's room, so its kind still shows. Both are cut
/// between whole letters as read (grapheme clusters), so an accent stays on its letter: a Mac's
/// file names keep "ế" as an e and two marks after it.
fn two_lines(
    name: &str,
    dir: bool,
    width: f32,
    window: &Window,
    cx: &App,
) -> (String, Option<String>) {
    use unicode_segmentation::UnicodeSegmentation;
    // As drawn: the window's font at text_xs (0.75 rem).
    let size = window.rem_size() * 0.75;
    let mut wrapper = cx
        .text_system()
        .line_wrapper(window.text_style().font(), size);
    // Where `s` first breaks in `width`, if it does.
    let mut breaks = |s: &str| {
        let parts = [gpui::LineFragment::text(s)];

        wrapper
            .wrap_line(&parts, px(width), gpui::IndentAdjustment::SameIndent)
            .next()
            .map(|b| b.ix)
    };
    // The wrapper breaks between characters: back to the start of the letter it fell in.
    let letter_start = |s: &str, ix: usize| {
        s.grapheme_indices(true)
            .map(|(i, _)| i)
            .take_while(|&i| i <= ix)
            .last()
            .unwrap_or(0)
    };
    let ext = (!dir)
        .then(|| name.rsplit_once('.'))
        .flatten()
        .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        .map(|(_, ext)| format!(".{ext}"));
    let first = breaks(name).map(|ix| letter_start(name, ix));
    match first {
        Some(ix) if ix > 0 && ix < name.len() => {
            let rest = name[ix..].trim_start();
            let second = if breaks(rest).is_none() {
                rest.to_string()
            } else {
                let letters: Vec<&str> = rest.graphemes(true).collect();
                (1..letters.len())
                    .rev()
                    .map(|keep| {
                        let head = letters[..keep].concat();
                        match &ext {
                            Some(ext) if !head.ends_with(ext.as_str()) => format!("{head}…{ext}"),
                            _ => format!("{head}…"),
                        }
                    })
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
            let (one, two) = two_lines(name, false, TILE_W - 8., window, cx);
            let two = two.expect("two lines");
            assert!(name.starts_with(&one), "{one}");
            // Cut short, but its extension (.zip) still shows past the ellipsis.
            let head = two
                .strip_suffix(".zip")
                .and_then(|s| s.strip_suffix('…'))
                .expect("an ellipsis before the kept extension");
            assert!(
                name[one.len()..].starts_with(head) && !head.is_empty(),
                "{two}"
            );
            let (one, two) = two_lines("holiday_photos_2024.zip", false, TILE_W - 8., window, cx);
            assert_eq!(
                format!("{one}{}", two.unwrap_or_default()),
                "holiday_photos_2024.zip"
            );
        });
    }

    #[gpui::test]
    fn a_folders_dot_isnt_kept_as_an_extension(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let name = "holiday_photos_from_the_long_summer_trip_to_the_coast.old";
            let (_, two) = two_lines(name, true, TILE_W - 8., window, cx);
            let two = two.expect("two lines");
            assert!(two.ends_with('…'), "{two}");
        });
    }

    #[gpui::test]
    fn an_accent_stays_with_its_vowel(cx: &mut gpui::TestAppContext) {
        use unicode_segmentation::UnicodeSegmentation;
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            // Decomposed, as a Mac names files: each vowel then its marks.
            let name = "Nguyê\u{0302}\u{0301}n Thi\u{0323} Ho\u{0300}ng Hu\u{031b}o\u{031b}\u{0300}ng \
                        nhu\u{031b}\u{0303}ng nga\u{0300}y mu\u{0300}a he\u{0300} o\u{031b}\u{0309} \
                        bie\u{0302}\u{0309}n ca\u{0309}.jpg";
            for width in [60., 75., 90., TILE_W - 8.] {
                let (one, two) = two_lines(name, false, width, window, cx);
                let mark = |s: &str| {
                    s.chars().next().is_some_and(|c| {
                        ('\u{0300}'..='\u{036f}').contains(&c) || ('\u{1dc0}'..='\u{1dff}').contains(&c)
                    })
                };
                let two = two.expect("two lines");
                assert!(!mark(&two), "the second line starts with an accent: {two:?}");
                // Each line is whole letters of the name: none split off its marks. The ellipsis
                // itself isn't one of them, kept extension aside (.jpg, after it).
                let all: Vec<&str> = name.graphemes(true).collect();
                let two_kept = two.replace('…', "");
                for g in one.graphemes(true).chain(two_kept.graphemes(true)) {
                    assert!(all.contains(&g), "{g:?} isn't a letter of the name ({width})");
                }
            }
        });
    }

    #[test]
    fn a_heading_fits_in_its_slot() {
        // The list's row height, plain and compact: a heading is drawn that high.
        assert!(unit() >= 32., "{}", unit());
    }

    #[test]
    fn groups_start_rows_of_their_own() {
        let rows = vec![
            Row::Head("A".into(), 3),
            Row::Item(0),
            Row::Item(1),
            Row::Item(2),
            Row::Head("B".into(), 1),
            Row::Item(3),
        ];
        let s = slots_of(&rows, 2);
        assert_eq!(s[0], Slot::Head("A".into(), 3));
        assert_eq!(s[1], Slot::Tiles(0, 2));
        assert_eq!(s[2], Slot::Under(1));
        assert_eq!(s[1 + SPAN], Slot::Tiles(2, 3));
        assert_eq!(s[1 + 2 * SPAN], Slot::Head("B".into(), 1));
        assert_eq!(s[2 + 2 * SPAN], Slot::Tiles(3, 4));
        assert_eq!(s.len(), 2 + 3 * SPAN);
        assert_eq!(row_at(&s, 4), Some((1, 0, 2)));
        assert_eq!(row_at(&s, 0), None);
        // Down from the second tile of the first row: the second of the next (one tile only).
        assert_eq!(slot_step(&s, 1, true), Some(2));
        assert_eq!(slot_step(&s, 2, true), Some(3));
        assert_eq!(slot_step(&s, 3, false), Some(2));
        assert_eq!(slot_step(&s, 0, false), None);
        // A rectangle over the first row's slots, both columns.
        let u = unit();
        let hit = slots_hit(
            &s,
            gpui::point(0., u * 1.5),
            gpui::point(150., u * 2.5),
            (100., u),
            2,
        );
        assert_eq!(hit, [0, 1]);
    }
}
