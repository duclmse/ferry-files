//! Trees shown as a table, folders opened in place: an archive's contents (`ZipTree`), and what
//! a file index or list has (`IndexTree`), whose entries are only listed.

use super::*;
use crate::db::fsid;
use std::cell::Cell;
use std::rc::Rc;

/// The dates go when the table is narrower than this, and what each takes in the archive then
/// goes below the next.
const DATES_FROM: f32 = 420.;
const PACKED_FROM: f32 = 300.;
const SIZE: f32 = 72.;
const DATE: f32 = 118.;
/// Between two columns.
const GAP: f32 = 8.;
/// The most of an index on another device that's copied here to show it.
const COPY_MAX: u64 = 64 * 1024 * 1024;

/// The columns shown after the names and sizes.
#[derive(Clone, Copy, PartialEq)]
struct Cols {
    packed: bool,
    dates: bool,
}

impl Cols {
    /// Those with room in a table `width` wide; `packed`: whether it has sizes in an archive.
    fn of(width: f32, packed: bool) -> Self {
        let packed = packed && width >= PACKED_FROM;
        // As much is left for the names with the extra column as without.
        let more = if packed { SIZE + GAP } else { 0. };
        Cols {
            packed,
            dates: width >= DATES_FROM + more,
        }
    }
}

/// What a row of either tree says.
struct Cells<'a> {
    depth: usize,
    name: &'a str,
    /// Its whole path, when it's known.
    tip: Option<SharedString>,
    dir: bool,
    /// Whether it's open, for one that opens in place.
    open: Option<bool>,
    size: Option<u64>,
    /// Its size in the archive, when it's known.
    packed: Option<u64>,
    mtime: i64,
}

/// An archive's contents as shown: its tree, the folders opened, and the rows in view.
pub(crate) struct ZipTree {
    nodes: Vec<archive::Node>,
    open: std::collections::HashSet<String>,
    pub(super) visible: Vec<usize>,
    pub(super) summary: String,
    /// How many items the archive has, listed or not.
    total: u64,
    /// Whether any file's size in the archive is known.
    packed: bool,
}

impl ZipTree {
    pub(crate) fn new(items: &[archive::Packed], total: u64, packed: u64) -> Self {
        let nodes = archive::tree(items);
        // A ZIP all in one folder opens with it open.
        let open = archive::sole_folder(&nodes)
            .map(|f| std::collections::HashSet::from([f.to_string()]))
            .unwrap_or_default();
        let unpacked: u64 = items.iter().filter(|i| !i.dir).map(|i| i.size).sum();
        let summary = archive::summary(
            total,
            &folder::human_size(packed),
            &folder::human_size(unpacked),
        );
        let visible = archive::visible(&nodes, &open);
        ZipTree {
            nodes,
            open,
            visible,
            summary,
            total,
            packed: items.iter().any(|i| !i.dir && i.packed.is_some()),
        }
    }

    pub(super) fn node(&self, at: usize) -> Option<&archive::Node> {
        self.nodes.get(at)
    }

    /// The node of the picture, video or sound `by` such files on from the file at `path`
    /// (-1: before), in the tree's order, its folders open or not; None at the ends.
    pub(super) fn media_step(&self, path: &str, by: isize) -> Option<usize> {
        let here = self.nodes.iter().position(|n| n.path == path)?;
        let media = |n: &archive::Node| !n.dir && is_media(&n.name);
        if by < 0 {
            self.nodes[..here].iter().rposition(media)
        } else {
            let after = self.nodes[here + 1..].iter().position(media)?;
            Some(here + 1 + after)
        }
    }

    /// Opens the folder at `path` in the tree if it's closed, else closes it.
    pub(super) fn toggle(&mut self, path: &str) {
        if !self.open.remove(path) {
            self.open.insert(path.to_string());
        }
        self.visible = archive::visible(&self.nodes, &self.open);
    }
}

/// An index's or list's entries as shown: the folders opened are read from it as they're opened.
pub(super) struct IndexTree {
    tree: Arc<fsid::Tree>,
    rows: Vec<IndexRow>,
    summary: String,
}

struct IndexRow {
    row: fsid::Row,
    depth: usize,
    open: bool,
}

impl IndexTree {
    fn new(tree: fsid::Tree) -> Result<Self, String> {
        let tree = Arc::new(tree);
        let count = |n: u64, what: &str| {
            let s = if n == 1 { "" } else { "s" };
            format!("{} {what}{s}", crate::pane::grouped(n))
        };
        let mut summary = count(tree.count(), "item");
        if tree.skipped() > 0 {
            let left_out = count(tree.skipped(), "line");
            summary.push_str(&format!(" · {left_out} couldn't be read"));
        }
        let mut t = IndexTree {
            rows: vec![],
            summary,
            tree: tree.clone(),
        };
        t.rows = tree
            .top()?
            .into_iter()
            .map(|row| at_depth(row, 0))
            .collect();
        // All in one folder: it starts open.
        if let [one] = &mut t.rows[..]
            && one.row.opens
        {
            one.open = true;
            let node = one.row.node;
            t.fill(node, tree.children(node)?);
        }
        Ok(t)
    }

    /// Opens or closes the row at `at`; the node to read when it's opened.
    fn toggle(&mut self, at: usize) -> Option<u32> {
        let r = self.rows.get_mut(at).filter(|r| r.row.opens)?;
        r.open = !r.open;
        let (open, depth, node) = (r.open, r.depth, r.row.node);
        if open {
            return Some(node);
        }
        let under = self.rows[at + 1..].iter().take_while(|r| r.depth > depth);
        let end = at + 1 + under.count();
        self.rows.drain(at + 1..end);
        None
    }

    /// Puts `kids` under the row of `node`, unless it was closed meanwhile, or they're there.
    fn fill(&mut self, node: u32, kids: Vec<fsid::Row>) {
        let Some(at) = self.rows.iter().position(|r| r.row.node == node) else {
            return;
        };
        let depth = self.rows[at].depth;
        let there = self.rows.get(at + 1).is_some_and(|r| r.depth > depth);
        if self.rows[at].open && !there {
            let kids = kids.into_iter().map(|row| at_depth(row, depth + 1));
            self.rows.splice(at + 1..at + 1, kids);
        }
    }
}

fn at_depth(row: fsid::Row, depth: usize) -> IndexRow {
    IndexRow {
        row,
        depth,
        open: false,
    }
}

/// Reads the index or list `e`. One on another device is copied here first, unless it's big.
pub(super) fn index(key: &str, dev: &Device, e: Entry) -> Shown {
    let here = key == "pc" && !ferry_core::inside::is_inside(&e.path);
    if !here && e.size > COPY_MAX {
        return Shown::About(e);
    }
    let tree = ferry_core::files::local_copy(dev, key == "pc", &e.path)
        .and_then(|file| fsid::Tree::open(&file))
        .and_then(IndexTree::new);
    match tree {
        Ok(tree) => Shown::Index { name: e.name, tree },
        Err(why) => Shown::Failed(why),
    }
}

/// A cell of a column `w` wide, in the headings or a row.
fn cell(w: f32, words: impl Into<SharedString>, name: String) -> gpui::Div {
    div()
        .debug_selector(|| name)
        .w(px(w))
        .flex_none()
        .truncate()
        .child(words.into())
}

/// The headings, over the rows' columns.
fn headings(cols: Cols, t: Theme) -> gpui::Div {
    div()
        .flex_none()
        .mx_1p5()
        .px_2()
        .pb_1()
        .flex()
        .flex_row()
        .gap(px(GAP))
        .text_xs()
        .text_color(t.subtle)
        .child(div().flex_1().min_w_0().child("Name"))
        .child(cell(SIZE, "Size", "head-size".into()).text_right())
        .when(cols.packed, |d| {
            d.child(cell(SIZE, "Packed", "head-packed".into()).text_right())
        })
        .when(cols.dates, |d| {
            d.child(cell(DATE, "Modified", "head-date".into()))
        })
}

/// The row `i` as drawn; `with` says what a click on it does.
fn row(
    i: usize,
    r: Cells,
    cols: Cols,
    t: Theme,
    with: impl FnOnce(gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div>,
) -> gpui::Div {
    let chevron = match r.open {
        Some(open) => {
            let c = crate::widgets::sized_icon(Icon::Right, 12., t.subtle);
            if open {
                c.with_transformation(gpui::Transformation::rotate(gpui::percentage(0.25)))
                    .into_any_element()
            } else {
                c.into_any_element()
            }
        }
        None => div().w(px(12.)).flex_none().into_any_element(),
    };
    let (icon, colour) = if r.dir {
        (Icon::Folder, t.accent)
    } else {
        (Icon::File, t.subtle)
    };
    let small = |w: f32, words: String, what: &str| {
        cell(w, words, format!("row-{what}-{i}"))
            .text_xs()
            .text_color(t.subtle)
    };
    let size = |n: Option<u64>| n.map(folder::human_size).unwrap_or_default();
    // Cut short as a whole: a deep row's indent doesn't push the columns aside.
    let name = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .when(r.depth > 0, |d| {
            // Not padding, which is never cut short.
            d.child(div().flex_none().w(px(16. * r.depth as f32 - GAP)))
        })
        .child(chevron)
        .child(crate::widgets::icon(icon, colour))
        .child(
            div()
                .id(("tree-name", i))
                .flex_1()
                .min_w_0()
                .truncate()
                .child(r.name.to_string())
                .when_some(r.tip, |d, tip| {
                    d.tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                }),
        );
    let row = div()
        .id(i)
        .h(px(26.))
        .px_2()
        .rounded(crate::theme::size::r8())
        .flex()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .hover(|s| s.bg(t.hover))
        .child(name)
        .child(small(SIZE, size(r.size), "size").text_right())
        .when(cols.packed, |d| {
            d.child(small(SIZE, size(r.packed), "packed").text_right())
        })
        .when(cols.dates, |d| {
            d.child(small(DATE, folder::date(r.mtime), "date"))
        });
    // A list lays each row out alone, where a flex box is as wide as its words and margins don't
    // move it: a plain box around it fills the width, so the columns line up.
    div().px_1p5().child(with(row))
}

/// A small line over or under the table.
fn line(words: String, t: Theme) -> gpui::Div {
    div()
        .flex_none()
        .px_3()
        .pb_1()
        .text_xs()
        .text_color(t.subtle)
        .child(words)
}

/// The table under its line of words: `width` is set to its width as it's drawn.
fn table(
    over: impl IntoElement,
    rows: impl IntoElement,
    width: &Rc<Cell<f32>>,
    packed: bool,
    t: Theme,
    me: gpui::EntityId,
) -> gpui::Div {
    let set = width.clone();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .relative()
        .child(over)
        .child(headings(Cols::of(width.get(), packed), t))
        .child(rows)
        .child(
            gpui::canvas(
                move |b, window, _| {
                    let now = f32::from(b.size.width);
                    let had = set.replace(now);
                    if Cols::of(had, packed) != Cols::of(now, packed) {
                        // Drawn again next frame: a notify while drawing is dropped.
                        window.on_next_frame(move |_, cx| cx.notify(me));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
}

impl Preview {
    /// An archive's entries as a tree: a folder opens in place, a file in the preview.
    pub(super) fn zip_view(&self, tree: &ZipTree, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let more = (tree.total as usize).saturating_sub(tree.nodes.len());
        let rows = crate::sticky::tree(
            "zip-rows",
            tree.visible.len(),
            &self.tree_scroll,
            t.bg,
            {
                let me = cx.entity().downgrade();
                move |top, most, cx| {
                    let Some(this) = me.upgrade() else {
                        return vec![];
                    };
                    let Shown::Zip { tree, .. } = &this.read(cx).shown else {
                        return vec![];
                    };
                    crate::sticky::stuck(top, most, tree.visible.len(), |i| {
                        tree.nodes[tree.visible[i]].depth
                    })
                }
            },
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let t = theme(cx);
                let Shown::Zip { tree, .. } = &this.shown else {
                    return vec![];
                };
                let cols = Cols::of(this.tree_width.get(), tree.packed);
                // An archive unpacked from another for the preview has no lasting place to
                // copy from.
                let archive = this
                    .last
                    .as_ref()
                    .filter(|_| this.context.is_none())
                    .map(|l| &l.2.path);
                range
                    .filter_map(|i| {
                        let at = *tree.visible.get(i)?;
                        tree.nodes.get(at).map(|r| (i, at, r))
                    })
                    .map(|(i, at, r)| {
                        let path = archive.and_then(|a| ferry_core::inside::path_in(a, &r.path));
                        let cells = Cells {
                            depth: r.depth,
                            name: &r.label,
                            tip: Some(r.path.trim_end_matches('/').to_string().into()),
                            dir: r.dir,
                            open: r.dir.then(|| tree.open.contains(&r.path)),
                            size: Some(r.size),
                            packed: r.packed,
                            mtime: r.mtime,
                        };
                        row(i, cells, cols, t, |d| {
                            d.when_some(path, |d, path| {
                                d.on_mouse_down(
                                    gpui::MouseButton::Right,
                                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.zip_menu = Some((ev.position, path.clone()));
                                        cx.notify();
                                    }),
                                )
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.zip_row(at, cx)))
                        })
                    })
                    .collect()
            }),
        )
        .flex_1()
        .scrollbars();
        let over = line(tree.summary.clone(), t);
        table(over, rows, &self.tree_width, tree.packed, t, cx.entity_id())
            .when(more > 0, |d| {
                d.child(line(format!("{more} more items aren't listed."), t).pt_1p5())
            })
            .into_any_element()
    }

    /// An index's or list's entries as a tree: folders open in place, and that's all.
    pub(super) fn index_view(
        &self,
        tree: &IndexTree,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = crate::sticky::tree(
            "index-rows",
            tree.rows.len(),
            &self.tree_scroll,
            t.bg,
            {
                let me = cx.entity().downgrade();
                move |top, most, cx| {
                    let Some(this) = me.upgrade() else {
                        return vec![];
                    };
                    let Shown::Index { tree, .. } = &this.read(cx).shown else {
                        return vec![];
                    };
                    crate::sticky::stuck(top, most, tree.rows.len(), |i| tree.rows[i].depth)
                }
            },
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let (t, cols) = (theme(cx), Cols::of(this.tree_width.get(), false));
                let Shown::Index { tree, .. } = &this.shown else {
                    return vec![];
                };
                range
                    .filter_map(|i| tree.rows.get(i).map(|r| (i, r)))
                    .map(|(i, r)| {
                        let cells = Cells {
                            depth: r.depth,
                            name: &r.row.name,
                            tip: Some(r.row.name.clone().into()),
                            dir: r.row.dir,
                            open: r.row.opens.then_some(r.open),
                            size: r.row.size,
                            packed: None,
                            mtime: r.row.mtime,
                        };
                        row(i, cells, cols, t, |d| {
                            d.when(r.row.opens, |d| {
                                d.cursor_pointer().on_click(
                                    cx.listener(move |this, _, _, cx| this.index_row(i, cx)),
                                )
                            })
                        })
                    })
                    .collect()
            }),
        )
        .flex_1()
        .scrollbars();
        let db = self.last.as_ref().map(|l| l.2.clone()).map(|e| {
            crate::widgets::icon_button(
                "preview-open-db",
                Icon::Database,
                "Open in Databases",
                true,
                t,
                cx.listener(move |_, _, _, cx| cx.emit(PreviewEvent::OpenDb(e.clone()))),
            )
        });
        let over = div()
            .flex_none()
            .pr_3()
            .pb_1()
            .flex()
            .flex_row()
            .items_center()
            .child(line(tree.summary.clone(), t).flex_1().min_w_0().pb_0())
            .children(db);
        table(over, rows, &self.tree_width, false, t, cx.entity_id()).into_any_element()
    }

    /// The row `at` of the index's tree was clicked: what's in it is read as it opens.
    pub(super) fn index_row(&mut self, at: usize, cx: &mut Context<Self>) {
        let Shown::Index { tree, .. } = &mut self.shown else {
            return;
        };
        cx.notify();
        let Some(node) = tree.toggle(at) else {
            return;
        };
        let of = tree.tree.clone();
        cx.spawn(async move |this, cx| {
            let from = of.clone();
            let kids = cx
                .background_executor()
                .spawn(async move { from.children(node) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Shown::Index { tree, .. } = &mut this.shown else {
                    return;
                };
                if !Arc::ptr_eq(&tree.tree, &of) {
                    return;
                }
                match kids {
                    Ok(kids) => tree.fill(node, kids),
                    Err(why) => this.shown = Shown::Failed(why),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferry_core::preview::archive::Packed;

    #[test]
    fn a_zip_in_one_folder_opens_with_it_open_and_folders_toggle() {
        let p = |name: &str, size| Packed {
            crc: None,
            name: name.into(),
            size,
            packed: None,
            dir: false,
            mtime: 0,
            stored: false,
        };
        let items = [p("app/a/w", 0), p("app/a/x", 3), p("app/y", 4)];
        let mut t = ZipTree::new(&items, 3, 100);
        // "app/" is open: app/, app/a/, app/y.
        assert_eq!(t.visible.len(), 3);
        assert_eq!(t.summary, "3 items · 100 B packed, 7 B unpacked");
        t.toggle("app/a/");
        assert_eq!(t.visible.len(), 5);
        t.toggle("app/");
        assert_eq!(t.visible.len(), 1);
    }

    /// ‹ and › in a file opened from the listing go to the media files before and after it, in
    /// closed folders too, past what isn't media.
    #[test]
    fn steps_go_to_the_media_files_around_one() {
        let p = |name: &str| Packed {
            crc: None,
            name: name.into(),
            size: 1,
            packed: None,
            dir: false,
            mtime: 0,
            stored: false,
        };
        let items = [
            p("a/1.jpg"),
            p("a/notes.txt"),
            p("b/2.mp4"),
            p("b/3.png"),
            p("c.txt"),
        ];
        let t = ZipTree::new(&items, 5, 5);
        let at = |name: &str| t.nodes.iter().position(|n| n.name == name).unwrap();
        let path = |name: &str| t.nodes[at(name)].path.clone();
        assert_eq!(t.media_step(&path("1.jpg"), 1), Some(at("2.mp4")));
        assert_eq!(t.media_step(&path("2.mp4"), 1), Some(at("3.png")));
        assert_eq!(t.media_step(&path("3.png"), 1), None);
        assert_eq!(t.media_step(&path("2.mp4"), -1), Some(at("1.jpg")));
        assert_eq!(t.media_step(&path("1.jpg"), -1), None);
        assert_eq!(t.media_step(&path("c.txt"), -1), Some(at("3.png")));
    }

    fn entry(path: &std::path::Path) -> Entry {
        Entry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: ferry_core::platform::app_path(path),
            dir: false,
            size: std::fs::metadata(path).unwrap().len(),
            mtime: 1,
            hidden: false,
        }
    }

    fn local() -> Arc<Device> {
        Arc::new(Device::new(Box::new(ferry_core::local::Local)))
    }

    /// The preview with the file at `path` shown.
    fn shown<'a>(
        path: &std::path::Path,
        cx: &'a mut gpui::TestAppContext,
    ) -> (gpui::Entity<Preview>, &'a mut gpui::VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        let (view, cx) = cx.add_window_view(|_, cx| Preview::new(cx));
        cx.executor().allow_parking();
        let e = entry(path);
        view.update(cx, |p, cx| {
            p.media_from("pc".into(), local());
            p.show("pc".into(), local(), Some(e), cx);
        });
        cx.run_until_parked();
        (view, cx)
    }

    /// What an archive's rows say.
    fn names(p: &Preview) -> Vec<String> {
        let Shown::Zip { tree, .. } = &p.shown else {
            return vec![];
        };
        let name = |i: &usize| tree.nodes[*i].label.clone();
        tree.visible.iter().map(name).collect()
    }

    fn click(name: &str, view: &gpui::Entity<Preview>, cx: &mut gpui::VisualTestContext) {
        view.update(cx, |p, cx| {
            let Shown::Zip { tree, .. } = &p.shown else {
                panic!("no archive is shown");
            };
            let at = tree.nodes.iter().position(|n| n.label == name).unwrap();
            p.zip_row(at, cx);
        });
        cx.run_until_parked();
    }

    /// Each row's cells are under their headings, whatever its name's length and depth.
    #[gpui::test]
    fn columns_line_up_with_their_headings(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let long = "a name long enough to be cut short in any preview there is ".repeat(9);
        // Folders "1" to "5", each in the one before with a file beside it.
        let deep = |n: i32| (1..=n).map(|i| format!("{i}/")).collect::<String>();
        let mut items: Vec<_> = (1..=5)
            .map(|n| (deep(n) + "x", vec![b'x'; 9_000]))
            .collect();
        items.push((deep(5) + "y", b"y".to_vec()));
        items.push(("a".into(), b"a".to_vec()));
        items.push((long.clone(), b"bb".to_vec()));
        let zip = ferry_zip::write(items.iter().map(|(n, b)| (n.as_str(), &b[..], true))).unwrap();
        let file = dir.path().join("b.zip");
        std::fs::write(&file, zip).unwrap();
        let list = dir.path().join("l.efu");
        let text = format!("Filename,Size\n\"/m/a\",10\n\"/m/{long}\",20\n\"/m/d/x\",5\n");
        std::fs::write(&list, text).unwrap();

        let (view, cx) = shown(&file, cx);
        let lined_up = |rows: usize, cols: &[&'static str], cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            // The columns follow the width a frame later.
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            for col in cols {
                let mut at = |name: String| {
                    let b = cx.debug_bounds(Box::leak(name.into_boxed_str()));
                    b.map(|b| (b.left(), b.right()))
                };
                let head = at(format!("head-{col}")).expect("a heading");
                for i in 0..rows {
                    assert_eq!(at(format!("row-{col}-{i}")), Some(head), "{col} {i}");
                }
            }
        };
        cx.simulate_resize(gpui::size(px(700.), px(500.)));
        for folder in ["1", "2", "3", "4", "5"] {
            click(folder, &view, cx);
        }
        lined_up(13, &["size", "packed", "date"], cx);
        cx.simulate_resize(gpui::size(px(310.), px(500.)));
        lined_up(13, &["size", "packed"], cx);

        cx.simulate_resize(gpui::size(px(700.), px(500.)));
        let e = entry(&list);
        view.update(cx, |p, cx| p.show("pc".into(), local(), Some(e), cx));
        lined_up(4, &["size", "date"], cx);
    }

    #[test]
    fn columns_go_when_theres_no_room() {
        let of = |w, packed| {
            let c = Cols::of(w, packed);
            (c.packed, c.dates)
        };
        assert_eq!(of(290., true), (false, false));
        assert_eq!(of(450., true), (true, false));
        assert_eq!(of(500., true), (true, true));
        assert_eq!(of(450., false), (false, true));
    }

    /// The text shown, if text is.
    fn text(p: &Preview) -> Option<String> {
        match &p.shown {
            Shown::Text { lines, .. } => lines.first().map(|l| l.0.to_string()),
            _ => None,
        }
    }

    #[gpui::test]
    fn a_file_in_an_archive_opens_in_the_preview_and_back(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let inner = ferry_zip::write([("deep.txt", &b"further in"[..], true)]).unwrap();
        let zip = ferry_zip::write([
            ("docs/a.txt", &b"hello from inside"[..], true),
            ("docs/b.txt", &b"beside it"[..], true),
            ("in.zip", &inner[..], false),
            ("z.txt", &b"last"[..], false),
        ])
        .unwrap();
        let file = dir.path().join("b.zip");
        std::fs::write(&file, zip).unwrap();
        let (view, cx) = shown(&file, cx);
        assert_eq!(
            view.read_with(cx, |p, _| names(p)),
            ["docs", "in.zip", "z.txt"]
        );

        click("docs", &view, cx);
        let open = ["docs", "a.txt", "b.txt", "in.zip", "z.txt"];
        assert_eq!(view.read_with(cx, |p, _| names(p)), open);
        click("a.txt", &view, cx);
        view.read_with(cx, |p, _| {
            assert_eq!(text(p).as_deref(), Some("hello from inside"));
            let c = p.context.as_ref().unwrap();
            assert_eq!((c.path.as_str(), c.back), ("docs/a.txt", true));
        });
        // The pane telling the preview of the archive again (its folder read again) leaves it.
        let e = entry(&file);
        view.update(cx, |p, cx| p.show("pc".into(), local(), Some(e), cx));
        cx.run_until_parked();
        assert!(view.read_with(cx, |p, _| text(p).is_some()));

        view.update(cx, |p, cx| p.zip_back(cx));
        view.read_with(cx, |p, _| {
            assert_eq!(names(p), open, "folders stay open");
            assert!(p.context.is_none() && p.zip_from.is_empty());
        });

        // An archive in it is a tree too, and the way back goes through it.
        click("in.zip", &view, cx);
        assert_eq!(view.read_with(cx, |p, _| names(p)), ["deep.txt"]);
        click("deep.txt", &view, cx);
        assert_eq!(
            view.read_with(cx, |p, _| text(p)).as_deref(),
            Some("further in")
        );
        view.update(cx, |p, cx| p.zip_back(cx));
        assert_eq!(view.read_with(cx, |p, _| names(p)), ["deep.txt"]);
        view.update(cx, |p, cx| p.zip_back(cx));
        assert_eq!(view.read_with(cx, |p, _| names(p)), open);
    }

    /// A Word document shown as an archive isn't a folder to the rest of Ferry: a file in it is
    /// unpacked to be shown.
    #[gpui::test]
    fn a_file_in_a_document_shown_as_an_archive_opens(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("b.docx");
        let zip = ferry_zip::write([("word/a.txt", &b"in a document"[..], true)]).unwrap();
        std::fs::write(&file, zip).unwrap();
        let (view, cx) = shown(&file, cx);
        view.update(cx, |p, cx| p.show_forced(Some(As::Zip), cx));
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |p, _| names(p)), ["word/a.txt"]);
        click("word/a.txt", &view, cx);
        assert_eq!(
            view.read_with(cx, |p, _| text(p)).as_deref(),
            Some("in a document")
        );
        view.update(cx, |p, cx| p.zip_back(cx));
        view.read_with(cx, |p, _| {
            assert_eq!(names(p), ["word/a.txt"]);
            assert_eq!(p.forced, Some(As::Zip));
        });
    }

    #[gpui::test]
    fn a_file_list_is_a_tree_that_only_opens_folders(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("list.efu");
        std::fs::write(
            &file,
            "Filename,Size,Date Modified,Date Created,Attributes\n\
             \"/m/one/a.mp3\",10,,,32\n\"/m/one/b.mp3\",20,,,32\n\"/m/c.mp3\",5,,,32\n",
        )
        .unwrap();
        let (view, cx) = shown(&file, cx);
        let rows = |p: &Preview| -> Vec<(String, usize)> {
            let Shown::Index { tree, .. } = &p.shown else {
                panic!("not shown as a tree");
            };
            tree.rows
                .iter()
                .map(|r| (r.row.name.clone(), r.depth))
                .collect()
        };
        let row = |name: &str, depth| (name.to_string(), depth);
        let first = [row("/m", 0), row("one", 1), row("c.mp3", 1)];
        assert_eq!(view.read_with(cx, |p, _| rows(p)), first);
        let press = |at, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |p, cx| p.index_row(at, cx));
            cx.run_until_parked();
        };
        press(1, cx);
        assert_eq!(
            view.read_with(cx, |p, _| rows(p)),
            [
                row("/m", 0),
                row("one", 1),
                row("a.mp3", 2),
                row("b.mp3", 2),
                row("c.mp3", 1)
            ]
        );
        // A file does nothing.
        press(2, cx);
        assert_eq!(view.read_with(cx, |p, _| rows(p)).len(), 5);
        press(1, cx);
        assert_eq!(view.read_with(cx, |p, _| rows(p)), first);
        press(0, cx);
        assert_eq!(view.read_with(cx, |p, _| rows(p)).len(), 1);
    }
}
