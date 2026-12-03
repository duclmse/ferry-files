//! The column view's strip: a column for each folder from the top down to the one shown, each
//! as wide as it was dragged to, then, when a ZIP file is picked, a column for each of its
//! folders opened.

use super::*;
use ferry_core::preview::archive;

/// The narrowest and widest a column is dragged to, and the shown folder's column before.
const COL_MIN: f32 = 140.0;
const COL_MAX: f32 = 600.0;
const SHOWN_W: f32 = 280.0;
/// The biggest file in a ZIP unpacked to show in the preview.
const UNPACK_MAX: u64 = 256 * 1024 * 1024;

/// A column's right edge being dragged: the column's key (its folder, or `zip:n`).
#[derive(Clone)]
pub(super) struct ColGrip(String);

impl Render for ColGrip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// A ZIP's items (the first few thousand) and how many it has in all.
type Listed = (Arc<Vec<archive::Packed>>, u64);

/// A ZIP picked in the column view, and what's shown of it.
pub(super) struct ZipCols {
    zip: Entry,
    /// What's in it, and how many items there are in all; None while it's read.
    got: Option<Result<Listed, String>>,
    /// Each column: the folder in the ZIP ("" for the top, else ending in /) and what's in it.
    levels: Vec<(String, Vec<ZipItem>)>,
    /// The item clicked last, and the file picked, unpacked on the computer for the preview.
    picked: Option<String>,
    shown: Option<Entry>,
}

/// An item in a folder of a ZIP: its full name in the ZIP (a folder's ends in /), its own name,
/// and its unpacked size.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ZipItem {
    pub(super) path: String,
    pub(super) name: String,
    pub(super) dir: bool,
    pub(super) size: u64,
}

/// What's in folder `prefix` ("" or "a/b/") of a ZIP: folders first, then by name. Folders are
/// also made up from the files' names, as a ZIP needn't list them.
pub(super) fn zip_items(items: &[archive::Packed], prefix: &str) -> Vec<ZipItem> {
    let mut out: Vec<ZipItem> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for i in items {
        let Some(rest) = i.name.strip_prefix(prefix).filter(|r| !r.is_empty()) else {
            continue;
        };
        let item = match rest.find('/') {
            Some(at) => ZipItem {
                path: format!("{prefix}{}/", &rest[..at]),
                name: rest[..at].to_string(),
                dir: true,
                size: 0,
            },
            None => ZipItem {
                path: i.name.clone(),
                name: rest.to_string(),
                dir: false,
                size: i.size,
            },
        };
        if seen.insert(item.path.clone()) {
            out.push(item);
        }
    }
    out.sort_by_key(|i| (!i.dir, i.name.to_lowercase()));
    out
}

/// The scratch folder a file picked in a ZIP is unpacked to, for the preview: this run's own.
fn unpack_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("ferry-gpui-zipped-{}", std::process::id()))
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
        let mut cols = self.left_columns(cx);
        let here = self.path.clone();
        cols.push(self.col_frame(here, SHOWN_W, files, cx));
        cols.extend(self.zip_columns(cx));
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
            .children(cols)
            .into_any_element()
    }

    /// The column view's columns to the left of the files: each folder the shown one is in,
    /// with the one on the way here marked. A click on a folder goes there; on a file, to its
    /// folder, picking it. Each is a list drawing only the rows in view.
    fn left_columns(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        (0..self.columns.len())
            .map(|c| {
                let n = self.columns[c].1.len();
                let scroll = self.col_scrolls.get(c).cloned().unwrap_or_default();
                let list = uniform_list(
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
                                let (src, path, to_dir) = (src.clone(), e.path.clone(), e.dir);
                                let dir = dir.clone();
                                col_row(
                                    ("col-item", c * 100_000 + i),
                                    &e.name,
                                    e.dir,
                                    e.path == next,
                                    t,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if to_dir {
                                            this.go(&src, path.clone(), cx)
                                        } else {
                                            this.pending_select = Some(path.clone());
                                            this.go(&src, dir.clone(), cx)
                                        }
                                    },
                                ))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(scroll)
                .flex_1()
                .py_1()
                // A sideways swipe scrolls the strip, not this column.
                .map(|mut l| {
                    l.style().restrict_scroll_to_axis = Some(true);
                    l
                });
                let key = self.columns[c].0.clone();
                self.col_frame(key, COLUMN_W, list, cx)
            })
            .collect()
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
                    note("Reading the ZIP…".into()),
                    cx,
                )]
            }
            Some(Err(e)) => {
                return vec![self.col_frame("zip:0".into(), COLUMN_W, note(e.clone()), cx)]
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
                            range
                                .filter_map(|i| items.get(i).map(|it| (i, it)))
                                .map(|(i, it)| {
                                    let on = Some(it.path.as_str()) == open
                                        || z.picked.as_deref() == Some(it.path.as_str());
                                    let item = it.clone();
                                    col_row(("zip-item", n * 100_000 + i), &it.name, it.dir, on, t)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.zip_click(n, item.clone(), cx)
                                        }))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .flex_1()
                    .py_1()
                    .map(|mut l| {
                        l.style().restrict_scroll_to_axis = Some(true);
                        l
                    })
                    .into_any_element()
                };
                let body = div().flex_1().min_h_0().flex().flex_col().child(body).when(
                    n == 0 && total > count,
                    |d| {
                        d.child(note(format!(
                            "Only the first {count} of {total} items are shown."
                        )))
                    },
                );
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
            .filter(|e| !e.dir && crate::preview::is_zip(&e.name));
        let Some(e) = want else {
            self.close_zip();
            return false;
        };
        if let Some(z) = &self.zip {
            if z.zip.path == e.path && z.zip.mtime == e.mtime && z.zip.size == e.size {
                return z.shown.is_some();
            }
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
        });
        let dev = self.dev.clone();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let mut read = |at: u64, len: u64| {
                        dev.read_range(&e.path, at, len).map_err(|e| e.to_string())
                    };
                    archive::list(e.size, &mut read).map(|l| (Arc::new(l.items), l.total))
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

    /// The ZIP's columns go, with the file unpacked from it for the preview.
    pub(super) fn close_zip(&mut self) {
        if let Some(z) = self.zip.take() {
            self.zip_asked += 1;
            if z.shown.is_some() {
                // Only this run's own scratch folder.
                let _ = std::fs::remove_dir_all(unpack_dir());
            }
        }
    }

    /// The ZIP's item clicked in its column `n`: a folder opens as the next column; a file is
    /// unpacked and shown in the preview.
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
        let had = z.shown.take().is_some();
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
        let dev = self.dev.clone();
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move {
                    let mut read = |at: u64, len: u64| {
                        dev.read_range(&zip.path, at, len)
                            .map_err(|e| e.to_string())
                    };
                    let bytes = archive::unpack(zip.size, &mut read, &item.path, UNPACK_MAX)?;
                    let dir = unpack_dir();
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    // Its own name, numbered: the preview tells files apart by path.
                    let name: String = item
                        .name
                        .chars()
                        .map(|c| if matches!(c, '\\' | ':') { '_' } else { c })
                        .collect();
                    let file = dir.join(format!("{asked}-{name}"));
                    std::fs::write(&file, &bytes).map_err(|e| e.to_string())?;
                    Ok::<Entry, String>(Entry {
                        name: item.name.clone(),
                        path: platform::app_path(&file),
                        dir: false,
                        size: bytes.len() as u64,
                        mtime: 0,
                        hidden: false,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.zip_asked != asked {
                    return;
                }
                match made {
                    Ok(e) => {
                        if let Some(z) = &mut this.zip {
                            z.shown = Some(e);
                        }
                        this.show_preview(cx);
                    }
                    Err(why) => this.tell(why, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The file from the ZIP shown in the preview, if one is.
    pub(super) fn zip_shown(&self) -> Option<Entry> {
        self.zip.as_ref().and_then(|z| z.shown.clone())
    }
}

/// A row of a column: its icon, name, and at its end › for a folder or the file's extension;
/// marked when on the way.
fn col_row(
    id: impl Into<gpui::ElementId>,
    name: &str,
    dir: bool,
    on: bool,
    t: Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .mx_1p5()
        .px_2()
        .h(px(ROW_H))
        .rounded(crate::theme::size::r8())
        .when(on, |d| d.bg(t.selected_idle))
        .when(!on, |d| d.hover(|s| s.bg(t.hover)))
        .child(icon(
            if dir { Icon::Folder } else { Icon::File },
            if dir { t.accent } else { t.muted },
        ))
        .child(div().flex_1().min_w_0().truncate().child(name.to_string()))
        .child(col_end(name, dir, t))
}

/// The end of a column's row: › for a folder, else the file's extension (nothing without one).
pub(super) fn col_end(name: &str, dir: bool, t: Theme) -> gpui::AnyElement {
    if dir {
        return crate::widgets::sized_icon(Icon::Chevron, 12., t.subtle).into_any_element();
    }
    let ext = extension(name).unwrap_or_default();
    div()
        .flex_none()
        .max_w(px(64.))
        .truncate()
        .text_xs()
        .text_color(t.subtle)
        .child(ext.to_string())
        .into_any_element()
}

/// A file's extension: after the last dot, when something comes before it.
pub(super) fn extension(name: &str) -> Option<&str> {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => Some(ext),
        _ => None,
    }
}
