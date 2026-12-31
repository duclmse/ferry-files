//! The Space dialog: what fills a folder of the computer, biggest first, each item's share of it as
//! a bar, or as a tile of a map. A folder is opened to see what fills it in turn. ferry-core's `space::map` does the
//! summing, from fsd's index where it can.

use crate::folder::human_size;
use crate::icons::Icon;
use crate::theme::theme;
use crate::widgets::Named as _;
use crate::widgets::{icon, icon_button, icon_button_in};
use ferry_core::space::{Space, share};
use ferry_core::treemap::{Rect, biggest, squarify};
use gpui::{Context, EventEmitter, SharedString, Window, div, prelude::*, px};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub enum SpaceEvent {
    Close,
    /// Show this item of the computer in the files pane.
    Show(String),
    /// A choice changed, to be saved.
    Prefs,
}

/// The most tiles the map has for items of their own; the rest share one.
const TILES: usize = 200;

pub struct SpaceView {
    /// The folder mapped, an app path; the one it was opened on is the top Up goes to.
    dir: String,
    top: String,
    space: Space,
    error: Option<String>,
    working: bool,
    /// Set to stop the map being made: another folder was opened, or the dialog closed.
    stop: Arc<AtomicBool>,
    /// The room the tiles were last drawn in.
    room: Rc<Cell<(f32, f32)>>,
    scroll: gpui::UniformListScrollHandle,
    focus: gpui::FocusHandle,
}

impl EventEmitter<SpaceEvent> for SpaceView {}

impl gpui::Focusable for SpaceView {
    fn focus_handle(&self, _: &gpui::App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Drop for SpaceView {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl SpaceView {
    pub fn new(dir: String, cx: &mut Context<Self>) -> Self {
        let mut v = SpaceView {
            top: dir.clone(),
            dir: String::new(),
            space: Space::default(),
            error: None,
            working: false,
            stop: Arc::new(AtomicBool::new(false)),
            room: Default::default(),
            scroll: Default::default(),
            focus: cx.focus_handle(),
        };
        v.open(dir, cx);
        v
    }

    /// Maps folder `dir`, the map shown as it fills in.
    fn open(&mut self, dir: String, cx: &mut Context<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        self.dir = dir.clone();
        self.space = Space::default();
        self.scroll
            .scroll_to_item_strict(0, gpui::ScrollStrategy::Top);
        self.error = None;
        self.working = true;
        cx.notify();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Space>();
        let done = cx.background_executor().spawn(async move {
            ferry_core::space::map(&dir, &stop, |s| {
                let _ = tx.unbounded_send(s.clone());
            })
        });
        let mine = self.stop.clone();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(s) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    if Arc::ptr_eq(&this.stop, &mine) {
                        this.space = s;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            let r = done.await;
            let _ = this.update(cx, |this, cx| {
                if !Arc::ptr_eq(&this.stop, &mine) {
                    return;
                }
                this.working = false;
                match r {
                    Ok(s) => this.space = s,
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        let up = ferry_core::device::dirname(&self.dir);
        if self.dir != self.top && up != self.dir {
            self.open(up, cx);
        }
    }

    fn show_tiles(&mut self, tiles: bool, cx: &mut Context<Self>) {
        let mut p = crate::settings::prefs(cx);
        p.space_tiles = tiles;
        cx.set_global(p);
        cx.emit(SpaceEvent::Prefs);
        cx.notify();
    }

    /// The list's row for part `i`.
    fn row(&self, i: usize, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let total = self.space.bytes;
        let most = self.space.parts.first().map_or(0, |p| p.bytes);
        let p = self.space.parts.get(i)?;
        let row = {
            let path = p.path.clone();
            let (open, show) = (p.dir, p.path.clone());
            // Bars against the biggest, so the rest can be told apart; the share is in words.
            let w = share(p.bytes, most);
            let pct = (share(p.bytes, total) * 100.).round();
            div()
                .id(("space-row", i))
                .debug_selector(move || format!("space-row-{i}"))
                .named(
                    gpui::Role::Button,
                    format!("{}, {}, {pct}%", p.name, human_size(p.bytes)),
                )
                .reached()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .h(px(30.))
                .rounded(crate::theme::size::r6())
                .hover(|s| s.bg(t.hover))
                .child(icon(
                    if p.dir { Icon::Folder } else { Icon::File },
                    if p.dir { t.accent } else { t.muted },
                ))
                .child(
                    div()
                        .w(px(220.))
                        .flex_none()
                        .truncate()
                        .child(p.name.clone()),
                )
                .child(
                    div().flex_1().h(px(8.)).rounded_full().bg(t.line).child(
                        div()
                            .h_full()
                            .w(gpui::relative(w.clamp(0., 1.)))
                            .rounded_full()
                            .bg(if p.done { t.accent } else { t.line_strong }),
                    ),
                )
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .text_color(t.muted)
                        .child(if p.done {
                            format!("{} · {pct}%", human_size(p.bytes))
                        } else {
                            "summing…".into()
                        }),
                )
                .child(icon_button(
                    SharedString::from(format!("space-show-{i}")),
                    Icon::Eye,
                    "Show it in the pane",
                    true,
                    t,
                    cx.listener(move |_, _, _, cx| cx.emit(SpaceEvent::Show(show.clone()))),
                ))
                .when(open, |d| {
                    d.cursor_pointer()
                        .tooltip(|_, cx| crate::widgets::Tip::view("See what fills it".into(), cx))
                        .on_click(cx.listener(move |this, _, _, cx| this.open(path.clone(), cx)))
                })
        };
        Some(row.into_any_element())
    }

    /// The map: a tile for each item, as big as its share.
    fn tiles(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let parts = &self.space.parts;
        let total = self.space.bytes;
        let sizes: Vec<u64> = parts.iter().map(|p| p.bytes).collect();
        let (shares, rest) = biggest(&sizes, TILES);
        let (w, h) = self.room.get();
        let at = squarify(&shares, Rect::new(0., 0., w, h));
        let tiles = at.iter().enumerate().map(|(i, r)| {
            let part = parts.get(i).filter(|_| rest == 0 || i + 1 < at.len());
            let name = part.map_or_else(|| format!("{rest} smaller items"), |p| p.name.clone());
            let pct = (share(shares[i], total) * 100.).round();
            let size = format!("{} · {pct}%", human_size(shares[i]));
            let does = match part {
                Some(p) if p.dir => "\nClick to see what fills it",
                Some(_) => "\nClick to show it in the pane",
                None => "",
            };
            let tip = SharedString::from(format!("{name}\n{size}{does}"));
            let folder = part.is_some_and(|p| p.dir);
            let r = r.inset(1.);
            div()
                .id(("space-tile", i))
                .named(gpui::Role::Button, format!("{name}, {size}"))
                .reached()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .overflow_hidden()
                .rounded(crate::theme::size::r4())
                .bg(if folder { t.selected } else { t.hover_strong })
                .when(r.w >= 12. && r.h >= 12., |d| {
                    d.border_1()
                        .border_color(if folder { t.accent } else { t.line_strong })
                })
                .hover(|s| s.border_1().border_color(t.text))
                .when(r.w >= 56. && r.h >= 24., |d| {
                    d.px_1p5()
                        .py_0p5()
                        .child(div().truncate().child(name))
                        .when(r.h >= 54., |d| {
                            let short = if r.w >= 130. {
                                size
                            } else {
                                human_size(shares[i])
                            };
                            d.child(div().truncate().text_color(t.muted).child(short))
                        })
                })
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .when_some(part.map(|p| (p.dir, p.path.clone())), |d, (dir, path)| {
                    d.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if dir {
                                this.open(path.clone(), cx)
                            } else {
                                cx.emit(SpaceEvent::Show(path.clone()))
                            }
                        }))
                })
        });
        let tiles: Vec<_> = tiles.collect();
        let room = self.room.clone();
        let view = cx.entity().downgrade();
        div()
            .id("space-tiles")
            .relative()
            .flex_1()
            .min_h_0()
            .mx_3()
            .mb_3()
            .overflow_hidden()
            .child(
                gpui::canvas(
                    move |b, window, _| {
                        let now = (f32::from(b.size.width), f32::from(b.size.height));
                        if room.replace(now) != now {
                            // Laid out again for the new room, once this frame is drawn.
                            window.on_next_frame(move |_, cx| {
                                let _ = view.update(cx, |_, cx| cx.notify());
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
            .children(tiles)
            .when(total == 0 && !self.working && self.error.is_none(), |d| {
                d.child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(t.muted)
                        .child(if parts.is_empty() {
                            "This folder is empty."
                        } else {
                            "Nothing here takes up space."
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for SpaceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let as_tiles = crate::settings::prefs_ref(cx).space_tiles;
        let total = self.space.bytes;
        let summary = if let Some(e) = &self.error {
            e.clone()
        } else if self.working {
            let left = self.space.parts.iter().filter(|p| !p.done).count();
            format!("{} so far, {left} folders left to sum…", human_size(total))
        } else {
            format!("{} in {} items", human_size(total), self.space.parts.len())
        };
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, ev: &gpui::KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                if k.key == "escape" && k.modifiers.number_of_modifiers() == 0 {
                    cx.emit(SpaceEvent::Close);
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .flex_none()
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon_button(
                        "space-up",
                        Icon::ArrowUp,
                        "Up to the folder holding this one",
                        self.dir != self.top,
                        t,
                        cx.listener(|this, _, _, cx| this.up(cx)),
                    ))
                    .child(icon(Icon::Drive, t.muted))
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "Space in {}",
                        ferry_core::platform::shown(&self.dir)
                    )))
                    .when(self.working, |d| {
                        d.child(icon_button(
                            "space-stop",
                            Icon::Stop,
                            "Stop summing",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.stop.store(true, Ordering::Relaxed);
                                cx.notify();
                            }),
                        ))
                    })
                    .child(icon_button_in(
                        "space-list-view",
                        Icon::List,
                        "Show as a list",
                        true,
                        if as_tiles { t.muted } else { t.accent },
                        t,
                        cx.listener(|this, _, _, cx| this.show_tiles(false, cx)),
                    ))
                    .child(icon_button_in(
                        "space-tiles-view",
                        Icon::Grid,
                        "Show as a map: the bigger the tile, the more space it takes",
                        true,
                        if as_tiles { t.accent } else { t.muted },
                        t,
                        cx.listener(|this, _, _, cx| this.show_tiles(true, cx)),
                    ))
                    .child(icon_button(
                        "space-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(SpaceEvent::Close)),
                    )),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex_none()
                    .text_color(if self.error.is_some() {
                        t.danger
                    } else {
                        t.muted
                    })
                    .child(summary),
            )
            .child(if as_tiles {
                self.tiles(cx)
            } else {
                let rows = gpui::uniform_list(
                    "space-list",
                    self.space.parts.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range.filter_map(|i| this.row(i, cx)).collect()
                    }),
                );
                crate::scrollbar::uniform(
                    rows.track_scroll(&self.scroll).flex_1().min_h_0().px_1(),
                    Some(&self.scroll),
                )
                .into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_tile_opens_its_folder(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("ferry-space-map-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("big/inner")).unwrap();
        std::fs::write(dir.join("big/inner/a.bin"), vec![0; 90_000]).unwrap();
        std::fs::write(dir.join("small.bin"), vec![0; 10_000]).unwrap();
        std::fs::write(dir.join("empty"), "").unwrap();
        let top = ferry_core::platform::app_path(&dir);
        cx.executor().allow_parking();
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs {
                space_tiles: true,
                ..Default::default()
            })
        });
        let at = top.clone();
        let (v, cx) = cx.add_window_view(move |_, cx| SpaceView::new(at, cx));
        let summed = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..500 {
                cx.run_until_parked();
                if !v.read_with(cx, |v, _| v.working) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            // Once to measure the room, once to lay the tiles out in it.
            for _ in 0..3 {
                cx.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx)
                });
                cx.run_until_parked();
            }
        };
        summed(cx);
        let (w, h) = v.read_with(cx, |v, _| v.room.get());
        assert!(w > 100. && h > 100., "{w} × {h}");
        assert_eq!(v.read_with(cx, |v, _| v.space.bytes), 100_000);
        // The biggest is on the left, nine tenths of the map.
        let on_big = cx.update(|window, _| {
            let all = window.viewport_size();
            gpui::point(all.width * 0.4, all.height * 0.6)
        });
        cx.simulate_click(on_big, gpui::Modifiers::default());
        summed(cx);
        assert_eq!(v.read_with(cx, |v, _| v.dir.clone()), format!("{top}/big"));
        assert_eq!(v.read_with(cx, |v, _| v.space.bytes), 90_000);
        // Down to a folder with only an empty file, and one with nothing: no tiles, no panic.
        std::fs::remove_dir_all(dir.join("big/inner")).unwrap();
        for f in [Some("big/none"), None] {
            if let Some(f) = f {
                std::fs::write(dir.join(f), "").unwrap();
            }
            v.update(cx, |v, cx| v.open(format!("{top}/big"), cx));
            summed(cx);
            assert_eq!(v.read_with(cx, |v, _| v.space.bytes), 0);
            let _ = std::fs::remove_file(dir.join("big/none"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Only the rows in view are built, and another folder's list starts at its top.
    #[gpui::test]
    fn a_long_list_builds_the_rows_in_view(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("ferry-space-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let top = ferry_core::platform::app_path(&dir);
        cx.executor().allow_parking();
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs {
                space_tiles: false,
                ..Default::default()
            })
        });
        let at = top.clone();
        let (v, cx) = cx.add_window_view(move |_, cx| SpaceView::new(at, cx));
        cx.simulate_resize(gpui::size(px(800.), px(600.)));
        let draw = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..500 {
                cx.run_until_parked();
                if !v.read_with(cx, |v, _| v.working) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        };
        draw(cx);
        let fill = |v: &mut SpaceView, cx: &mut Context<SpaceView>| {
            v.space.parts = (0..5000)
                .map(|i| ferry_core::space::Part {
                    name: format!("folder {i}"),
                    path: top.clone(),
                    dir: true,
                    bytes: 5000 - i,
                    files: 1,
                    done: true,
                })
                .collect();
            cx.notify();
        };
        v.update(cx, fill);
        draw(cx);
        assert!(cx.debug_bounds("space-row-0").is_some());
        assert!(cx.debug_bounds("space-row-10").is_some());
        assert!(cx.debug_bounds("space-row-40").is_none());
        v.update(cx, |v, cx| {
            v.scroll
                .scroll_to_item_strict(3000, gpui::ScrollStrategy::Top);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("space-row-0").is_none());
        let row = cx.debug_bounds("space-row-3000").unwrap();
        assert!(row.size.width > px(700.), "{row:?}");
        // A click opens it: here the same folder again, which is summed anew.
        cx.simulate_click(row.center(), gpui::Modifiers::default());
        draw(cx);
        assert_eq!(v.read_with(cx, |v, _| v.space.parts.len()), 0);
        v.update(cx, fill);
        draw(cx);
        assert!(cx.debug_bounds("space-row-0").is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
