//! The column view's strip: a column for each folder from the top down to the one shown, each
//! as wide as it was dragged to, then, when a ZIP file is picked, a column for each of its
//! folders opened.

use super::*;
use crate::scrollbar::Scrollbars;
use ferry_core::preview::archive;

/// The narrowest and widest a column is dragged to.
const COL_MIN: f32 = 140.0;
const COL_MAX: f32 = 600.0;
/// The shown folder's column before it's dragged: as wide as the others.
pub(super) const SHOWN_W: f32 = super::COLUMN_W;
/// A column's right edge being dragged: the column's key (its folder, or `zip:n`).
#[derive(Clone)]
pub(super) struct ColGrip(String);

impl Render for ColGrip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// A folder's files as listed for its column, or why they couldn't be.
pub(super) type Listing = Result<Arc<Vec<Entry>>, String>;

/// A ZIP's items (the first few thousand) and how many it has in all.
type Listed = (Arc<Vec<archive::Packed>>, u64);

/// A ZIP picked in the column view, and what's shown of it.
pub(super) struct ZipCols {
    zip: Entry,
    /// What's in it, and how many items there are in all; None while it's read.
    got: Option<Result<Listed, String>>,
    /// Each column: the folder in the ZIP ("" for the top, else ending in /) and what's in it.
    levels: Vec<(String, Vec<ZipItem>)>,
    /// The item clicked last, and what the preview shows of the file picked.
    picked: Option<String>,
    shown: Option<ZipShown>,
    /// Each column's scroll, made as it's first drawn: the arrow keys keep their item in view.
    scrolls: std::cell::RefCell<Vec<gpui::UniformListScrollHandle>>,
}

impl ZipCols {
    fn scroll(&self, n: usize) -> gpui::UniformListScrollHandle {
        let mut s = self.scrolls.borrow_mut();
        while s.len() <= n {
            s.push(Default::default());
        }
        s[n].clone()
    }
}

/// What the preview shows of a file picked in a ZIP.
#[derive(Clone)]
pub(super) enum ZipShown {
    /// The file copied out on the computer, with where it's from.
    Copy(Entry, crate::preview::ZipContext),
    /// A PDF, video or sound read in place, or a picture read into memory.
    InPlace(crate::preview::ZipFile),
    /// Words: it's too big, or couldn't be read.
    Note(String, String, crate::preview::ZipContext),
}

/// An item in a folder of a ZIP: its full name in the ZIP (a folder's ends in /), its own name,
/// and its unpacked size.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ZipItem {
    pub(super) path: String,
    pub(super) name: String,
    pub(super) dir: bool,
    /// Unpacked; a folder's is all that's in it.
    pub(super) size: u64,
    pub(super) stored: bool,
}

/// What's in folder `prefix` ("" or "a/b/") of a ZIP: folders first, then by name. Folders are
/// also made up from the files' names, as a ZIP needn't list them.
pub(super) fn zip_items(items: &[archive::Packed], prefix: &str) -> Vec<ZipItem> {
    let mut out: Vec<ZipItem> = Vec::new();
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for i in items {
        let Some(rest) = i.name.strip_prefix(prefix).filter(|r| !r.is_empty()) else {
            continue;
        };
        let item = match rest.find('/') {
            Some(cut) => ZipItem {
                path: format!("{prefix}{}/", &rest[..cut]),
                name: rest[..cut].to_string(),
                dir: true,
                size: if rest.ends_with('/') { 0 } else { i.size },
                stored: false,
            },
            None => ZipItem {
                path: i.name.clone(),
                name: rest.to_string(),
                dir: i.dir,
                size: i.size,
                stored: i.stored,
            },
        };
        match at.get(&item.path) {
            // A folder again: what's in it adds up.
            Some(&k) if item.dir => out[k].size += if i.dir { 0 } else { item.size },
            Some(_) => {}
            None => {
                at.insert(item.path.clone(), out.len());
                out.push(item);
            }
        }
    }
    out.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| ferry_core::device::name_order(&a.name, &b.name))
    });
    out
}

/// The scratch folder a file picked in a ZIP is unpacked to, for the preview: this run's own.
fn unpack_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("ferry-ui-zipped-{}", std::process::id()))
}

impl Pane {
    /// Width dragged to for the column `key`, else `default`.
    fn col_w(&self, key: &str, default: f32) -> f32 {
        self.col_ws.get(key).copied().unwrap_or(default)
    }

    /// A column of the strip, `key` wide as dragged to, with a grip on its right edge.
    fn col_frame(
        &self,
        key: String,
        default: f32,
        body: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let w = self.col_w(&key, default);
        let mine = key.clone();
        div()
            .relative()
            .w(px(w))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(t.line)
            .child(body)
            .child(
                div()
                    .id(SharedString::from(format!("grip-{key}")))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    // Inside the column's own edge: past it, the next column (drawn later)
                    // would take the clicks.
                    .right_0()
                    .w(px(5.))
                    .hover(|s| s.bg(t.line))
                    .cursor_col_resize()
                    .on_drag(ColGrip(key), |g: &ColGrip, _, _, cx| cx.new(|_| g.clone())),
            )
            .on_drag_move(
                cx.listener(move |this, e: &gpui::DragMoveEvent<ColGrip>, _, cx| {
                    if e.drag(cx).0 != mine {
                        return;
                    }
                    let w = f32::from(e.event.position.x - e.bounds.left()).clamp(COL_MIN, COL_MAX);
                    this.col_ws.insert(mine.clone(), w);
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// The strip: the folders on the way, the one shown (`files`), and the picked ZIP's
    /// folders, scrolling sideways when they don't fit and kept at its right end.
    pub(super) fn strip(
        &self,
        files: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        // What a search found has no folders on the way to it: its column comes first.
        let mut cols = if self.found.is_some() {
            vec![]
        } else {
            self.left_columns(cx)
        };
        let here = self.path.clone();
        // The column the keys act in has a wash: this one, unless an item of a ZIP is picked.
        let files = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(self.active && self.zip_level().is_none(), |d| {
                d.bg(theme(cx).hover)
            })
            .child(files);
        cols.push(self.col_frame(here, SHOWN_W, files, cx));
        cols.extend(self.next_column(cx));
        cols.extend(self.zip_columns(cx));
        crate::scrollbar::div_with(
            div()
                .id("col-strip")
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .overflow_x_scroll()
                .track_scroll(&self.col_strip)
                // Up and down scroll a column, not the strip sideways.
                .map(|mut d| {
                    d.style().restrict_scroll_to_axis = Some(true);
                    d
                })
                .children(cols),
            &self.col_strip,
        )
        .into_any_element()
    }

    /// The column view's columns to the left of the files: each folder the shown one is in,
    /// with the one on the way here marked. A click on an item goes to its folder, picking it, so
    /// the columns after that close; a double click on a folder goes into it. Each is a list
    /// drawing only the rows in view.
    fn left_columns(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        (0..self.columns.len())
            .map(|c| {
                let n = self.col_rows.get(c).map_or(0, |r| r.len());
                let scroll = self.col_scrolls.get(c).cloned().unwrap_or_default();
                let list = crate::scrollbar::uniform(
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
                            let Some(rows) = this.col_rows.get(c).cloned() else {
                                return vec![];
                            };
                            let grouped = this.group != folder::Group::None;
                            let shown: Vec<(usize, ColRow)> = range
                                .filter_map(|r| match rows.get(r)? {
                                    Row::Head(h, n) => Some((r, Err((h.clone(), *n)))),
                                    Row::Item(i) => es.get(*i).map(|e| (*i, Ok(e.clone()))),
                                })
                                .collect();
                            let (src, dir) = (this.src.clone(), dir.clone());
                            shown
                                .into_iter()
                                .map(|(i, e)| {
                                    let e = match e {
                                        Ok(e) => e,
                                        Err((h, n)) => {
                                            let open = !this
                                                .col_folded
                                                .get(&dir)
                                                .is_some_and(|s| s.contains(&h));
                                            let (dir, name) = (dir.clone(), h.clone());
                                            return col_head(
                                                ("col-head", c * 100_000 + i),
                                                h,
                                                n,
                                                open,
                                                t,
                                            )
                                            .on_click(cx.listener(
                                                move |this, ev: &ClickEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_col_group(
                                                        dir.clone(),
                                                        name.clone(),
                                                        ev.modifiers().alt,
                                                        cx,
                                                    )
                                                },
                                            ));
                                        }
                                    };
                                    let (src, path, to_dir) = (src.clone(), e.path.clone(), e.dir);
                                    let dir = dir.clone();
                                    let (menu_dir, menu_path) = (dir.clone(), path.clone());
                                    let row = col_row(
                                        ("col-item", c * 100_000 + i),
                                        &e.name,
                                        e.dir,
                                        e.is_hidden(),
                                        e.path == next,
                                        None,
                                        t,
                                    )
                                    .debug_selector(|| format!("col-{c}-{}", e.name))
                                    .when(grouped, |d| d.pl(px(GROUP_IN)));
                                    col_drag(row, &src, &e.path, e.dir, cx)
                                        .on_click(cx.listener(
                                            move |this, ev: &ClickEvent, _, cx| {
                                                // Not the column's empty space (`drop_into`).
                                                cx.stop_propagation();
                                                if ev.modifiers().shift {
                                                    let range = this.left_range(c, &path);
                                                    this.shift_in_column(
                                                        &src,
                                                        dir.clone(),
                                                        range,
                                                        cx,
                                                    )
                                                } else if to_dir && ev.click_count() >= 2 {
                                                    // The first click's folder isn't listed yet,
                                                    // or this one would be on its rows.
                                                    this.pending_select = None;
                                                    this.go(&src, path.clone(), cx)
                                                } else {
                                                    this.keep_scroll(&dir);
                                                    this.pending_select = Some(path.clone());
                                                    this.go(&src, dir.clone(), cx)
                                                }
                                            },
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.column_menu(
                                                    menu_dir.clone(),
                                                    menu_path.clone(),
                                                    ev.position,
                                                    cx,
                                                )
                                            }),
                                        )
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&scroll)
                    .flex_1()
                    .px(px(ROW_INSET))
                    // A sideways swipe scrolls the strip, not this column.
                    .map(|mut l| {
                        l.style().restrict_scroll_to_axis = Some(true);
                        l
                    }),
                    Some(&scroll),
                );
                let key = self.columns[c].0.clone();
                let body = drop_into(key.clone(), list, cx);
                self.col_frame(key, COLUMN_W, body, cx)
            })
            .collect()
    }

    /// The column of the folder picked in the shown one: what's in it, drawn as the columns to
    /// the left are. A click goes into the folder with the item picked, so a folder picked
    /// there gets its own column next.
    fn next_column(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (dir, got) = self.next_col.as_ref()?;
        let t = theme(cx);
        let note = |words: String| {
            div()
                .p_3()
                .text_xs()
                .text_color(t.subtle)
                .child(words)
                .into_any_element()
        };
        let body = match got {
            // Nothing while it's read: most folders are read before it would show.
            None => div().into_any_element(),
            Some(Err(e)) => note(e.clone()),
            Some(Ok(es)) if es.is_empty() => note("Empty".into()),
            Some(Ok(_)) => uniform_list(
                "next-column",
                self.next_rows.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    let t = theme(cx);
                    let Some((dir, Some(Ok(es)))) = &this.next_col else {
                        return vec![];
                    };
                    let (src, dir) = (this.src.clone(), dir.clone());
                    let rows = this.next_rows.clone();
                    let grouped = this.group != folder::Group::None;
                    range
                        .filter_map(|r| match rows.get(r)? {
                            Row::Head(h, n) => Some((r, Err((h.clone(), *n)))),
                            Row::Item(i) => es.get(*i).map(|e| (*i, Ok(e.clone()))),
                        })
                        .map(|(i, e)| {
                            let e = match e {
                                Ok(e) => e,
                                Err((h, n)) => {
                                    let open =
                                        !this.col_folded.get(&dir).is_some_and(|s| s.contains(&h));
                                    let (dir, name) = (dir.clone(), h.clone());
                                    return col_head(("next-head", i), h, n, open, t).on_click(
                                        cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.toggle_col_group(
                                                dir.clone(),
                                                name.clone(),
                                                ev.modifiers().alt,
                                                cx,
                                            )
                                        }),
                                    );
                                }
                            };
                            let (src, dir, path) = (src.clone(), dir.clone(), e.path.clone());
                            let (menu_dir, menu_path) = (dir.clone(), path.clone());
                            let row = col_row(
                                ("next-item", i),
                                &e.name,
                                e.dir,
                                e.is_hidden(),
                                false,
                                None,
                                t,
                            )
                            .when(grouped, |d| d.pl(px(GROUP_IN)));
                            col_drag(row, &src, &e.path, e.dir, cx)
                                // Nothing is picked in it yet: a shift-click picks the one.
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.pending_select = Some(path.clone());
                                    this.go(&src, dir.clone(), cx)
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.column_menu(
                                            menu_dir.clone(),
                                            menu_path.clone(),
                                            ev.position,
                                            cx,
                                        )
                                    }),
                                )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .px(px(ROW_INSET))
            .map(|mut l| {
                l.style().restrict_scroll_to_axis = Some(true);
                l
            })
            .scrollbars()
            .into_any_element(),
        };
        let body = drop_into(dir.clone(), body, cx);
        Some(self.col_frame(dir.clone(), COLUMN_W, body, cx))
    }

    /// The folder `dir`, a column to the left, about to be shown: it stays scrolled as it is.
    fn keep_scroll(&mut self, dir: &str) {
        let at = self
            .columns
            .iter()
            .position(|(d, _)| d == dir)
            .and_then(|c| self.col_scrolls.get(c))
            .map(|s| s.0.borrow().base_handle.offset());
        self.arrive_at = at.map(|at| (dir.to_string(), at));
    }

    /// A click on the empty space of the column of the folder `dir`: that folder is shown with
    /// nothing picked, so the columns after it close.
    fn column_click(&mut self, dir: String, cx: &mut Context<Self>) {
        self.keep_scroll(&dir);
        let src = self.src.clone();
        self.go_picking(&src, dir, Arrive::Nothing, cx);
    }

    /// A shift-click on `to` in left column `c`: the items listed from the folder on the way
    /// (marked in it) to `to`, that folder first. Where it isn't listed, `to` alone.
    fn left_range(&self, c: usize, to: &str) -> Vec<String> {
        let (Some((_, es)), Some(rows)) = (self.columns.get(c), self.col_rows.get(c)) else {
            return vec![to.to_string()];
        };
        let next = match self.columns.get(c + 1) {
            Some((d, _)) => d.clone(),
            None => self.path.clone(),
        };
        let listed: Vec<&str> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Item(i) => es.get(*i).map(|e| e.path.as_str()),
                Row::Head(..) => None,
            })
            .collect();
        column_range(&listed, &next, to)
    }

    /// Goes to `dir`, selecting `range` there; its first item is where the next shift-click
    /// extends from.
    fn shift_in_column(
        &mut self,
        src: &str,
        dir: String,
        mut range: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if range.is_empty() {
            return;
        }
        self.pending_select = Some(range.remove(0));
        self.pending_also = range;
        self.go(src, dir, cx)
    }

    /// Follows what's picked in the column view: a folder alone gets a column listing it (read
    /// in the background), anything else none.
    pub(super) fn follow_folder(&mut self, cx: &mut Context<Self>) {
        let want = (self.view == View::Columns && self.selected.len() == 1)
            .then(|| self.chosen().into_iter().next())
            .flatten()
            .filter(|e| e.dir);
        let Some(e) = want else {
            self.drop_next_col();
            return;
        };
        if self.next_col.as_ref().is_some_and(|p| p.0 == e.path) {
            return;
        }
        self.next_col_asked += 1;
        let asked = self.next_col_asked;
        self.next_col = Some((e.path.clone(), None));
        let (dev, hidden, sort) = (self.dev.clone(), self.hidden, self.sort);
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    folder::read_with(&dev, &e.path, hidden)
                        .map(|mut es| {
                            folder::sort(&mut es, sort);
                            Arc::new(es)
                        })
                        .map_err(|e| format!("Couldn't list this folder: {e}"))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.next_col_asked != asked {
                    return;
                }
                if let Some(p) = &mut this.next_col {
                    p.1 = Some(got);
                }
                this.group_columns();
                this.col_strip.scroll_to_item(this.columns.len() + 1);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The picked folder's column goes.
    pub(super) fn drop_next_col(&mut self) {
        if self.next_col.take().is_some() {
            self.next_col_asked += 1;
        }
    }

    /// The picked ZIP's columns: a note while it's read or when it can't be, else the top and
    /// each folder opened in it.
    fn zip_columns(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some(z) = &self.zip else {
            return vec![];
        };
        let t = theme(cx);
        let note = |words: String| {
            div()
                .p_3()
                .text_xs()
                .text_color(t.subtle)
                .child(words)
                .into_any_element()
        };
        let (count, total) = match &z.got {
            None => {
                return vec![self.col_frame(
                    "zip:0".into(),
                    COLUMN_W,
                    note("Reading the archive…".into()),
                    cx,
                )];
            }
            Some(Err(e)) => {
                return vec![self.col_frame("zip:0".into(), COLUMN_W, note(e.clone()), cx)];
            }
            Some(Ok((items, total))) => (items.len() as u64, *total),
        };
        (0..z.levels.len())
            .map(|n| {
                let len = z.levels[n].1.len();
                let body: gpui::AnyElement = if len == 0 {
                    note("Empty".into())
                } else {
                    uniform_list(
                        ("zip-column", n),
                        len,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            let t = theme(cx);
                            let Some(z) = &this.zip else {
                                return vec![];
                            };
                            let Some((_, items)) = z.levels.get(n) else {
                                return vec![];
                            };
                            let open = z.levels.get(n + 1).map(|l| l.0.as_str());
                            let (src, archive) = (this.src.clone(), z.zip.path.clone());
                            range
                                .filter_map(|i| items.get(i).map(|it| (i, it)))
                                .map(|(i, it)| {
                                    let on = Some(it.path.as_str()) == open
                                        || z.picked.as_deref() == Some(it.path.as_str());
                                    let item = it.clone();
                                    let tip = SharedString::from(
                                        it.path.trim_end_matches('/').to_string(),
                                    );
                                    let path = ferry_core::inside::path_in(&archive, &it.path);
                                    let row = col_row(
                                        ("zip-item", n * 100_000 + i),
                                        &it.name,
                                        it.dir,
                                        it.name.starts_with('.'),
                                        on,
                                        Some(crate::folder::human_size(it.size)),
                                        t,
                                    )
                                    .tooltip(move |_, cx| {
                                        crate::widgets::Tip::view(tip.clone(), cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.zip_click(n, item.clone(), cx)
                                    }));
                                    let Some(path) = path else {
                                        return row;
                                    };
                                    // Copied out of the archive: dragged, or from its menu.
                                    let d = Dragged {
                                        src: src.clone(),
                                        paths: vec![path.clone()],
                                        folders: false,
                                    };
                                    row.on_drag(d, |d: &Dragged, at, _, cx| {
                                        super::drag::start_drag(d, at, cx)
                                    })
                                    .drags_out()
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(PaneEvent::Activated);
                                            this.menu = None;
                                            this.zip_menu = Some((ev.position, path.clone()));
                                            cx.notify();
                                        }),
                                    )
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&z.scroll(n))
                    .flex_1()
                    .px(px(ROW_INSET))
                    .map(|mut l| {
                        l.style().restrict_scroll_to_axis = Some(true);
                        l
                    })
                    .scrollbars()
                    .into_any_element()
                };
                // Inset as the other columns are (`drop_into`).
                let body = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .py(px(COL_ROOM))
                    .when(self.active && self.zip_level() == Some(n), |d| {
                        d.bg(t.hover)
                    })
                    .child(body)
                    .when(n == 0 && total > count, |d| {
                        d.child(note(format!(
                            "Only the first {count} of {total} items are shown."
                        )))
                    });
                self.col_frame(format!("zip:{n}"), COLUMN_W, body, cx)
            })
            .collect()
    }

    /// Follows what's picked in the column view: a ZIP file alone gets its columns (read in the
    /// background), anything else none. True when the preview shows a file from the ZIP.
    pub(super) fn follow_zip(&mut self, cx: &mut Context<Self>) -> bool {
        let want = (self.view == View::Columns && self.selected.len() == 1)
            .then(|| self.chosen().into_iter().next())
            .flatten()
            .filter(|e| {
                !e.dir && (crate::preview::is_zip(&e.name) || self.as_zip.contains(&e.path))
            });
        let Some(e) = want else {
            self.close_zip();
            return false;
        };
        if let Some(z) = &self.zip
            && z.zip.path == e.path
            && z.zip.mtime == e.mtime
            && z.zip.size == e.size
        {
            return z.shown.is_some();
        }
        self.close_zip();
        self.zip_asked += 1;
        let asked = self.zip_asked;
        self.zip = Some(ZipCols {
            zip: e.clone(),
            got: None,
            levels: vec![],
            picked: None,
            shown: None,
            scrolls: Default::default(),
        });
        let dev = self.dev.clone();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    ferry_core::preview::archive::zipped::list(&dev, &e.path, e.size)
                        .map(|l| (Arc::new(l.items), l.total))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.zip_asked != asked {
                    return;
                }
                if let Some(z) = &mut this.zip {
                    if let Ok((items, _)) = &got {
                        z.levels = vec![(String::new(), zip_items(items, ""))];
                    }
                    // A locked archive: its password, then it's read again.
                    if let Err(why) = &got
                        && crate::ask::password::wanted(why)
                    {
                        let me = cx.weak_entity();
                        crate::ask::password::ask_for(
                            this.dev.clone(),
                            &z.zip.path,
                            why,
                            move |_, cx| {
                                let _ = me.update(cx, |this, cx| {
                                    this.close_zip();
                                    this.show_preview(cx);
                                });
                            },
                            cx,
                        );
                    }
                    z.got = Some(got);
                }
                this.col_strip.scroll_to_item(this.columns.len() + 1);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        false
    }

    /// Which of the archive's columns the item picked in it is in, if one is.
    fn zip_level(&self) -> Option<usize> {
        let z = self.zip.as_ref()?;
        let picked = z.picked.as_deref()?;
        z.levels
            .iter()
            .position(|l| l.1.iter().any(|it| it.path == picked))
    }

    /// The path of the item picked in the archive's columns, as in the archive opened as a
    /// folder; None when the archive itself is what's picked.
    pub(super) fn zip_picked(&self) -> Option<String> {
        let z = self.zip.as_ref()?;
        ferry_core::inside::path_in(&z.zip.path, z.picked.as_deref()?)
    }

    /// The menu of an item in the archive's columns.
    pub(super) fn zip_menu_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, path) = self.zip_menu.clone()?;
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::copy_menu(
            "zip-item-menu",
            at,
            theme(cx),
            move |_, cx| {
                let _ = me.update(cx, |_, cx| {
                    cx.emit(PaneEvent::Clip {
                        paths: vec![path.clone()],
                        moving: false,
                    })
                });
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.zip_menu = None;
                    cx.notify();
                });
            },
        ))
    }

    /// The ZIP's columns go, with the file unpacked from it for the preview.
    pub(super) fn close_zip(&mut self) {
        self.zip_menu = None;
        if let Some(z) = self.zip.take() {
            self.zip_asked += 1;
            if matches!(z.shown, Some(ZipShown::Copy(..))) {
                // Only this run's own scratch folder.
                let _ = std::fs::remove_dir_all(unpack_dir());
            }
        }
    }

    /// The ZIP's item clicked in its column `n`: a folder opens as the next column; a file is
    /// shown in the preview: a PDF read in place, another kind copied out first (a stored one a
    /// piece at a time), or a note when it's too big.
    fn zip_click(&mut self, n: usize, item: ZipItem, cx: &mut Context<Self>) {
        let Some(z) = &mut self.zip else {
            return;
        };
        let Some(Ok((items, _))) = &z.got else {
            return;
        };
        let items = items.clone();
        z.levels.truncate(n + 1);
        z.picked = Some(item.path.clone());
        let had = matches!(z.shown.take(), Some(ZipShown::Copy(..)));
        let zip = z.zip.clone();
        if had {
            let _ = std::fs::remove_dir_all(unpack_dir());
        }
        if item.dir {
            z.levels
                .push((item.path.clone(), zip_items(&items, &item.path)));
            self.col_strip
                .scroll_to_item(self.columns.len() + 1 + n + 1);
            self.show_preview(cx);
            cx.notify();
            return;
        }
        self.zip_asked += 1;
        let asked = self.zip_asked;
        let context = crate::preview::ZipContext::of(&item.path, false);
        // A PDF is read in place; so is a video or sound stored as it is, when ffmpeg is there
        // to play it; a picture is read into memory. Anything else is copied out first.
        let plays_in_place = item.stored
            && crate::player::plays(&item.name)
            && ferry_core::preview::media::ffmpeg::available();
        let picture = crate::preview::zipped_picture(&item.name, item.size).is_some();
        if crate::preview::is_pdf(&item.name) || plays_in_place || picture {
            z.shown = Some(ZipShown::InPlace(crate::preview::ZipFile {
                zip,
                path: item.path.clone(),
                size: item.size,
                stored: item.stored,
            }));
            self.show_preview(cx);
            cx.notify();
            return;
        }
        let dev = self.dev.clone();
        let again = item.clone();
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move {
                    let file = ferry_core::preview::archive::zipped::extracted(
                        &dev,
                        &zip.path,
                        zip.size,
                        &item.path,
                        &unpack_dir(),
                    )?;
                    let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
                    Ok::<Entry, String>(Entry {
                        name: item.name.clone(),
                        path: platform::app_path(&file),
                        dir: false,
                        size,
                        mtime: 0,
                        hidden: false,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.zip_asked != asked {
                    return;
                }
                if let (Some(z), Err(why)) = (&this.zip, &made)
                    && crate::ask::password::wanted(why)
                {
                    let me = cx.weak_entity();
                    crate::ask::password::ask_for(
                        this.dev.clone(),
                        &z.zip.path,
                        why,
                        move |_, cx| {
                            let again = again.clone();
                            let _ = me.update(cx, |this, cx| this.zip_click(n, again, cx));
                        },
                        cx,
                    );
                }
                if let Some(z) = &mut this.zip {
                    z.shown = Some(match made {
                        Ok(e) => ZipShown::Copy(e, context),
                        Err(why) => ZipShown::Note(e_name(&z.picked), why, context),
                    });
                }
                this.show_preview(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The arrow keys in the ZIP's columns, `dx` across and `dy` down: → on the ZIP goes into
    /// it, on a folder in it into that; ← goes back to the folder it's in, or from the top to
    /// the ZIP; ↑ ↓ move in the column. False when the ZIP's columns don't take the key.
    pub(super) fn zip_key(&mut self, dx: isize, dy: isize, cx: &mut Context<Self>) -> bool {
        let Some(z) = &mut self.zip else {
            return false;
        };
        let Some(Ok(_)) = &z.got else {
            return false;
        };
        let Some(picked) = z.picked.clone() else {
            // On the ZIP itself: → goes in, to its first item.
            if dx > 0 {
                if let Some(first) = z.levels.first().and_then(|l| l.1.first()).cloned() {
                    self.zip_click(0, first, cx);
                }
                return true;
            }
            return false;
        };
        let Some((n, i)) = z
            .levels
            .iter()
            .enumerate()
            .find_map(|(n, l)| l.1.iter().position(|it| it.path == picked).map(|i| (n, i)))
        else {
            return false;
        };
        if dy != 0 {
            let items = &z.levels[n].1;
            let to = (i as isize + dy).clamp(0, items.len() as isize - 1) as usize;
            if to != i {
                let item = items[to].clone();
                z.scroll(n).scroll_to_item(to, gpui::ScrollStrategy::Top);
                self.zip_click(n, item, cx);
            }
            return true;
        }
        if dx > 0 {
            let first = z
                .levels
                .get(n + 1)
                .filter(|l| l.0 == picked)
                .and_then(|l| l.1.first())
                .cloned();
            if let Some(first) = first {
                self.zip_click(n + 1, first, cx);
            }
        } else if n == 0 {
            // Back out to the ZIP, picked in its folder.
            z.picked = None;
            z.levels.truncate(1);
            if matches!(z.shown.take(), Some(ZipShown::Copy(..))) {
                let _ = std::fs::remove_dir_all(unpack_dir());
            }
            self.zip_asked += 1;
            self.show_preview(cx);
            cx.notify();
        } else {
            let parent = z.levels[n].0.clone();
            if let Some(item) = z.levels[n - 1]
                .1
                .iter()
                .find(|it| it.path == parent)
                .cloned()
            {
                self.zip_click(n - 1, item, cx);
            }
        }
        true
    }

    /// What the preview shows of the file picked in the ZIP, if one is.
    pub(super) fn zip_shown(&self) -> Option<ZipShown> {
        self.zip.as_ref().and_then(|z| z.shown.clone())
    }

    /// ‹ and › in the ZIP's column view: the picture, video or audio before or after the file
    /// picked, among the files in its folder.
    pub(super) fn zip_step(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        let Some(z) = &self.zip else {
            return false;
        };
        let (Some(picked), Some(level)) = (z.picked.clone(), z.levels.last()) else {
            return false;
        };
        let names: Vec<&str> = level.1.iter().map(|i| i.name.as_str()).collect();
        let dirs: Vec<bool> = level.1.iter().map(|i| i.dir).collect();
        let Some(here) = level.1.iter().position(|i| i.path == picked) else {
            return false;
        };
        // At the first or last one it stays, rather than stepping in the folder shown.
        let Some(to) = step_media(&names, &dirs, here, by) else {
            return true;
        };
        let (n, item) = (z.levels.len() - 1, level.1[to].clone());
        self.zip_click(n, item, cx);
        true
    }
}

/// The name of the file picked in a ZIP, from its path.
/// The paths listed from `from` to `to` (either way round), `from` first; `to` alone when
/// `from` isn't listed.
pub(super) fn column_range(listed: &[&str], from: &str, to: &str) -> Vec<String> {
    let at = |p: &str| listed.iter().position(|l| *l == p);
    let (Some(a), Some(b)) = (at(from), at(to)) else {
        return vec![to.to_string()];
    };
    let mut v: Vec<String> = if a <= b {
        listed[a..=b].iter().map(|s| s.to_string()).collect()
    } else {
        listed[b..=a].iter().rev().map(|s| s.to_string()).collect()
    };
    v.dedup();
    v
}

fn e_name(picked: &Option<String>) -> String {
    picked
        .as_deref()
        .and_then(|p| p.rsplit('/').next())
        .unwrap_or("")
        .to_string()
}

/// The place of the picture, video or audio file `by` such files on from `here` among `names`
/// (-1: before), skipping other files and folders; None at the ends.
pub(super) fn step_media(names: &[&str], dirs: &[bool], here: usize, by: isize) -> Option<usize> {
    let media = |i: usize| !dirs[i] && crate::preview::is_media(names[i]);
    let mut i = here as isize;
    loop {
        i += by.signum();
        if i < 0 || i as usize >= names.len() {
            return None;
        }
        if media(i as usize) {
            return Some(i as usize);
        }
    }
}

/// A row of a column, as the shown folder's rows are drawn in the column view: across the
/// column, its icon, name (`col_name`) and › for a folder; marked when on the way.
/// A row of a column other than the shown folder's: it can be dragged (alone), and a folder
/// takes what's dropped on it, or opens in a new tab on a middle click.
fn col_drag(
    row: gpui::Stateful<gpui::Div>,
    src: &str,
    path: &str,
    dir: bool,
    cx: &mut Context<Pane>,
) -> gpui::Stateful<gpui::Div> {
    let d = Dragged {
        src: src.to_string(),
        paths: vec![path.to_string()],
        folders: dir,
    };
    let target = path.to_string();
    let tab = path.to_string();
    // A middle click opens a folder in a new tab.
    row.when(dir, |r| {
        r.on_mouse_up(
            MouseButton::Middle,
            cx.listener(move |_, _, _, cx| cx.emit(PaneEvent::OpenTab(tab.clone()))),
        )
    })
    .on_drag(d, |d: &Dragged, at, _, cx| {
        super::drag::start_drag(d, at, cx)
    })
    .drags_out()
    .when(dir, |r| {
        r.drag_over::<Dragged>(|s, _, _, cx| s.bg(theme(cx).selected))
            .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
                cx.stop_propagation();
                this.dropped(d, target.clone(), window, cx)
            }))
    })
}

/// A column's body that takes what's dropped on its empty space into its folder `dir`, and shows
/// that folder when it's clicked there.
fn drop_into(dir: String, body: impl IntoElement, cx: &mut Context<Pane>) -> gpui::AnyElement {
    let (outside, menu_dir, click_dir) = (dir.clone(), dir.clone(), dir.clone());
    let name = format!("col-body-{dir}");
    div()
        .id(SharedString::from(name.clone()))
        .debug_selector(|| name)
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        // Inset here, as the shown folder's column is (`Pane::render`), so that their rows start
        // level. The room above and below the rows is where a right-click opens the folder's
        // menu, a full column having no space left.
        .py(px(COL_ROOM))
        .child(body)
        .drag_over::<Dragged>(|s, _, _, cx| s.bg(theme(cx).hover))
        .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
            this.dropped(d, dir.clone(), window, cx)
        }))
        .on_drop(
            cx.listener(move |this, paths: &gpui::ExternalPaths, _, cx| {
                this.dropped_outside_into(paths, outside.clone(), cx)
            }),
        )
        // A row's click stops there; one on the space around the rows is the folder's.
        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
            // With a key held it's for what's picked, which stays.
            let m = ev.modifiers();
            if !m.shift && !m.secondary(cx) {
                this.column_click(click_dir.clone(), cx)
            }
        }))
        // A row's right-click stops here; one on the space below the rows is the folder's.
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.column_folder_menu(menu_dir.clone(), ev.position, cx)
            }),
        )
        .into_any_element()
}

/// A column's row as drawn: an item, or a group's heading and how many are in it.
type ColRow = Result<Entry, (String, usize)>;

/// Left of an item's icon under a group's heading in a column to the left or the next one,
/// so it starts under the heading's name (`col_head`: its padding 4, arrow 16, gap 4).
const GROUP_IN: f32 = 24.0;

/// A group's heading in a column to the left or the next one, with how many are in it, set
/// as the shown folder's are (`head_row`); a click opens or closes it, ⌥ every group there.
fn col_head(
    id: impl Into<gpui::ElementId>,
    name: String,
    count: usize,
    open: bool,
    t: Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w_full()
        .h(px(row_h()))
        // Its arrow 4 in, as the shown folder's headings have it (`head_row`).
        .pl_1()
        .pr_2()
        .rounded(crate::theme::size::r8())
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .flex()
        .flex_row()
        // The arrow centred on the words' line, which sits at the row's foot.
        .items_end()
        .pb_1()
        .text_xs()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .size(px(16.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .child(crate::widgets::sized_icon(
                            if open { Icon::Down } else { Icon::Right },
                            12.,
                            t.muted,
                        )),
                )
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(name),
                )
                .child(
                    div()
                        .text_color(t.subtle)
                        .child(super::helpers::grouped(count as u64)),
                ),
        )
}

/// `size`, when given, goes between the name and the ›.
fn col_row(
    id: impl Into<gpui::ElementId>,
    name: &str,
    dir: bool,
    hidden: bool,
    on: bool,
    size: Option<String>,
    t: Theme,
) -> gpui::Stateful<gpui::Div> {
    let faded = |d: gpui::Div| if hidden { d.opacity(HIDDEN_DIM) } else { d };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .w_full()
        .px_2()
        .h(px(row_h()))
        .rounded(crate::theme::size::r8())
        .when(on, |d| d.bg(t.selected_idle))
        .when(!on, |d| d.hover(|s| s.bg(t.hover)))
        .child(faded(div().flex_none().child(icon(
            if dir { Icon::Folder } else { Icon::File },
            if dir { t.accent } else { t.muted },
        ))))
        .child(faded(col_name(name, dir)))
        .children(size.map(|s| div().flex_none().text_xs().text_color(t.subtle).child(s)))
        .children(col_end(dir, t))
}

/// A name in the column and list views: whole when it fits, else cut short with an ellipsis and
/// a file's extension against the right edge, so cut names' extensions line up.
pub(super) fn col_name(name: &str, dir: bool) -> gpui::Div {
    let tail = name_parts(name, dir).1.map_or(0, str::len);
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .child(crate::fitted::fitted(name.to_string(), tail))
}

/// A name split before a file's extension (the dot with it); a folder's, or a name without
/// one, is left whole.
pub(super) fn name_parts(name: &str, dir: bool) -> (&str, Option<&str>) {
    match extension(name).filter(|_| !dir) {
        Some(ext) => {
            let at = name.len() - ext.len() - 1;
            (&name[..at], Some(&name[at..]))
        }
        None => (name, None),
    }
}

/// The end of a column's row: › for a folder.
pub(super) fn col_end(dir: bool, t: Theme) -> Option<gpui::AnyElement> {
    dir.then(|| crate::widgets::sized_icon(Icon::Right, 12., t.subtle).into_any_element())
}

/// A file's extension: after the last dot, when something comes before it.
pub(super) fn extension(name: &str) -> Option<&str> {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => Some(ext),
        _ => None,
    }
}

#[cfg(test)]
mod zip_tests {
    use super::*;

    fn p(name: &str, size: u64, stored: bool) -> archive::Packed {
        archive::Packed {
            crc: None,
            packed: None,
            name: name.into(),
            size,
            dir: name.ends_with('/'),
            mtime: 0,
            stored,
        }
    }

    #[test]
    fn a_folder_item_adds_up_what_is_in_it() {
        let items = [
            p("a/", 0, false),
            p("a/x", 5, true),
            p("a/b/y", 7, false),
            p("z", 1, true),
        ];
        let top = zip_items(&items, "");
        let got: Vec<(&str, u64)> = top.iter().map(|i| (i.name.as_str(), i.size)).collect();
        assert_eq!(got, vec![("a", 12), ("z", 1)]);
        let inner = zip_items(&items, "a/");
        let got: Vec<(&str, u64, bool)> = inner
            .iter()
            .map(|i| (i.name.as_str(), i.size, i.stored))
            .collect();
        assert_eq!(got, vec![("b", 7, false), ("x", 5, true)]);
    }

    #[test]
    fn a_shift_click_in_a_column_takes_the_items_between() {
        let listed = ["/a", "/b", "/c", "/d"];
        assert_eq!(column_range(&listed, "/b", "/d"), ["/b", "/c", "/d"]);
        assert_eq!(column_range(&listed, "/c", "/a"), ["/c", "/b", "/a"]);
        assert_eq!(column_range(&listed, "/c", "/c"), ["/c"]);
        assert_eq!(column_range(&listed, "/gone", "/b"), ["/b"]);
    }

    #[test]
    fn a_name_is_cut_before_a_files_extension() {
        assert_eq!(name_parts("Cargo.toml", false), ("Cargo", Some(".toml")));
        assert_eq!(name_parts("a.tar.gz", false), ("a.tar", Some(".gz")));
        assert_eq!(name_parts("Cargo.toml", true), ("Cargo.toml", None));
        assert_eq!(name_parts(".bashrc", false), (".bashrc", None));
        assert_eq!(name_parts("README", false), ("README", None));
        assert_eq!(name_parts("odd.", false), ("odd.", None));
    }

    #[test]
    fn stepping_skips_what_is_not_media() {
        let names = ["a.txt", "b.png", "dir", "c.mp3", "d.zip", "e.jpg"];
        let dirs = [false, false, true, false, false, false];
        assert_eq!(step_media(&names, &dirs, 1, 1), Some(3));
        assert_eq!(step_media(&names, &dirs, 3, 1), Some(5));
        assert_eq!(step_media(&names, &dirs, 5, 1), None);
        assert_eq!(step_media(&names, &dirs, 3, -1), Some(1));
        assert_eq!(step_media(&names, &dirs, 1, -1), None);
    }
}
