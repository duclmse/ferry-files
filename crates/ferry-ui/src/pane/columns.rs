//! The list's columns: the header, their order, widths and cells.

use super::*;
use crate::widgets::Named as _;

/// The list's columns besides Name, as the header's menu lists them.
pub(super) const LIST_COLS: [(&str, &str); 3] =
    [("kind", "Kind"), ("date", "Modified"), ("size", "Size")];
/// A script's column, after those (`ScriptCol`).
pub(super) const SCRIPT_COL: &str = "script";
/// A search's results' column before those: the folder each is in, under the folder searched.
pub(super) const FOLDER_COL: &str = "folder";

/// A group's heading in the list (row `ix`), with how many are in it: a click opens or closes
/// the group, ⌥ (Alt elsewhere) every group.
pub(super) fn head_row(
    ix: usize,
    name: String,
    count: usize,
    open: bool,
    cx: &mut Context<Pane>,
) -> gpui::AnyElement {
    let t = theme(cx);
    let group = name.clone();
    div()
        .w_full()
        .h(px(row_h()))
        .px(px(ROW_INSET))
        .child(
            div()
                .id(("group", ix))
                .fold_named(
                    format!(
                        "{name}, {count} {}",
                        if count == 1 { "item" } else { "items" }
                    ),
                    open,
                )
                .size_full()
                // Its arrow 4 in from the highlight's edge, left of the items' icons.
                .pl_1()
                .pr_1p5()
                .flex()
                .flex_row()
                .items_end()
                .pb_1()
                .text_xs()
                .rounded(crate::theme::size::r8())
                .cursor_pointer()
                .hover(|s| s.bg(t.hover))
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
                        .child(div().text_color(t.subtle).child(grouped(count as u64))),
                )
                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                    // The end of a rectangle drawn from here, not a click.
                    if this.banding() {
                        return;
                    }
                    this.toggle_group(group.clone(), ev.modifiers().alt, cx)
                })),
        )
        .into_any_element()
}

/// The narrowest and widest a column is dragged to.
pub(super) const COL_MIN: f32 = 50.0;
pub(super) const COL_MAX: f32 = 400.0;

/// The list's columns' widths before any is dragged, measured in the font shown from sample
/// values (`measure_list`): each as wide as the widest sample or its header, with its padding.
/// Name is the least room the names keep: in a narrow pane the columns after it are cut off
/// rather than the names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ListWidths {
    pub(super) name: f32,
    pub(super) kind: f32,
    pub(super) date: f32,
    pub(super) size: f32,
    pub(super) folder: f32,
    /// The text size and rem they were measured at, to measure again when those change.
    at: (f32, f32),
}

impl gpui::Global for ListWidths {}

impl Default for ListWidths {
    /// Before anything is measured (and in tests).
    fn default() -> Self {
        ListWidths {
            name: 100.,
            kind: 110.,
            date: 140.,
            size: 80.,
            folder: 180.,
            at: (0., 0.),
        }
    }
}

impl ListWidths {
    /// Column `key`'s width before it's dragged.
    pub(super) fn of(&self, key: &str) -> f32 {
        match key {
            "kind" => self.kind,
            "date" => self.date,
            "size" => self.size,
            "folder" => self.folder,
            super::tags::TAGS_COL => self.kind.max(110.),
            _ => self.kind,
        }
    }

    /// The narrowest column `key` is dragged to: a size ("341.8 KB") is no use cut, so the Size
    /// column keeps the room it starts with.
    pub(super) fn min(&self, key: &str) -> f32 {
        if key == "size" {
            self.size.min(COL_MAX)
        } else {
            COL_MIN
        }
    }
}

/// The widths `measure_list` found, or the usual ones before it has.
pub(super) fn list_widths(cx: &App) -> ListWidths {
    cx.try_global::<ListWidths>().copied().unwrap_or_default()
}

/// Sample values for each column, as the list writes them.
fn samples() -> [(&'static str, Vec<String>); 5] {
    let kinds = [
        "Folder", "File", "JPG", "JPEG", "HEIC", "PNG", "MP4", "MOV", "PDF", "DOCX", "XLSX",
        "PPTX", "ZIP", "EPUB",
    ];
    // Late in a month and a day, with the widest digits a date and time can have.
    let dates = [1798480680, 1754640480, 1761853500, 1735689540];
    let sizes = [
        1023,
        1_048_000,
        1_048_000_000,
        4_831_838_208,
        999_999_999_999,
    ];
    [
        (
            "name",
            ["Holiday photos", "Document.pdf", "IMG_2024.jpg"]
                .map(String::from)
                .to_vec(),
        ),
        ("kind", kinds.map(String::from).to_vec()),
        (
            "folder",
            ["Documents/Projects/2024", "Pictures/Holidays"]
                .map(String::from)
                .to_vec(),
        ),
        ("date", dates.iter().map(|&t| folder::date(t)).collect()),
        (
            "size",
            sizes.iter().map(|&n| folder::human_size(n)).collect(),
        ),
    ]
}

/// Measures the list's columns' widths (`ListWidths`) in the font shown, once, and again when
/// the text size changes.
pub(super) fn measure_list(window: &mut Window, cx: &mut App) {
    let style = window.text_style();
    let rem = window.rem_size();
    let font = style.font_size.to_pixels(rem);
    let at = (f32::from(font), f32::from(rem));
    if cx.try_global::<ListWidths>().is_some_and(|w| w.at == at) {
        return;
    }
    // The header is in `text_xs`.
    let head = rem * 0.75;
    let width = |text: &str, size: gpui::Pixels| -> f32 {
        let runs = [style.to_run(text.len())];
        f32::from(
            window
                .text_system()
                .shape_line(SharedString::from(text.to_string()), size, &runs, None)
                .width,
        )
    };
    // A header, and the room for the sort chevron beside it (`SORT_MARK`); the Folder
    // column isn't sorted by.
    let header = |key: &str| match key {
        "name" => ("Name", SORT_MARK),
        "kind" => ("Kind", SORT_MARK),
        "folder" => ("Folder", 0.),
        "date" => ("Modified", SORT_MARK),
        _ => ("Size", SORT_MARK),
    };
    // A cell's padding (`px_2` each side) and a little to spare.
    const PAD: f32 = 16. + 8.;
    let mut w = ListWidths {
        at,
        ..ListWidths::default()
    };
    for (key, values) in samples() {
        let cells = values.iter().map(|v| width(v, font)).fold(0f32, f32::max);
        let (label, mark) = header(key);
        let heads = width(label, head) + mark;
        let fit = (cells.max(heads) + PAD).ceil();
        match key {
            // Its icon and the gap after it (the header's `pl(32)`) come before the name.
            "name" => w.name = fit + 32.,
            "kind" => w.kind = fit.clamp(COL_MIN, COL_MAX),
            "folder" => w.folder = fit.clamp(COL_MIN, COL_MAX),
            "date" => w.date = fit.clamp(COL_MIN, COL_MAX),
            _ => w.size = fit.clamp(COL_MIN, COL_MAX),
        }
    }
    cx.set_global(w);
}

/// The columns in the order dragged to (`stored`), then any it doesn't name.
pub(super) fn list_order(stored: &[String]) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = vec![];
    for k in stored {
        if let Some(c) = LIST_COLS.iter().find(|c| c.0 == k)
            && !v.contains(&c.0)
        {
            v.push(c.0);
        }
    }
    v.extend(
        LIST_COLS
            .iter()
            .map(|c| c.0)
            .filter(|k| !v.contains(k))
            .collect::<Vec<_>>(),
    );
    v
}

/// Column `key`'s width: as dragged in the tab (`stored`), or as measured.
pub(super) fn col_w(
    stored: &std::collections::BTreeMap<String, f32>,
    d: ListWidths,
    key: &str,
) -> f32 {
    stored
        .get(key)
        .copied()
        .unwrap_or(d.of(key))
        .clamp(d.min(key), COL_MAX)
}

/// A column header being dragged to another place: its key and label.
#[derive(Clone)]
pub(super) struct DraggedCol(pub(super) &'static str, pub(super) &'static str);

impl Render for DraggedCol {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px_2()
            .py_0p5()
            .rounded(crate::theme::size::r4())
            .bg(t.overlay)
            .shadow(t.floating())
            .text_xs()
            .text_color(t.text)
            .child(self.1)
    }
}

/// A column's left edge being dragged (`Pane::resizing` says which).
pub(super) struct ColResize;

/// Shows a hidden column or hides a shown one.
pub(super) fn toggle_col(hidden: &mut BTreeSet<String>, key: &str) {
    if !hidden.remove(key) {
        hidden.insert(key.to_string());
    }
}

/// A search result's Folder cell: in the accent colour under the pointer, and clicked, the
/// folder opened in a new tab with item `path` picked. Pressed, it isn't the row's press (no
/// picking or dragging the row).
pub(super) fn link_cell(
    i: usize,
    text: String,
    path: String,
    w: f32,
    hot: bool,
    t: Theme,
    cx: &mut Context<Pane>,
) -> impl IntoElement {
    let id = gpui::ElementId::from(("found-folder", i));
    div()
        .w(px(w))
        .flex_none()
        .px_2()
        .flex()
        .text_color(t.muted)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id(id.clone())
                .named(gpui::Role::Button, format!("Open {text}"))
                .reached()
                .min_w_0()
                .flex()
                .cursor_pointer()
                .when(hot, |d| d.text_color(t.accent))
                .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                    if this.hot.follow(id.clone(), *on) {
                        cx.notify()
                    }
                }))
                .tooltip(|_, cx| crate::widgets::Tip::view("Open the folder it's in".into(), cx))
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(PaneEvent::OpenLocation(path.clone()))),
                )
                // As wide as its text: the link around it has no width of its own to fill.
                .child(crate::fitted::fitted(text, 0).hug()),
        )
}

/// Whether column `key` is against its right edge, heading and cells: sizes and dates are.
pub(super) fn on_right(key: &str) -> bool {
    matches!(key, "date" | "size")
}

/// Row `i`'s cell in column `key`.
pub(super) fn cell(
    i: usize,
    key: &'static str,
    text: String,
    w: f32,
    t: Theme,
) -> impl IntoElement {
    // Cut with an ellipsis at the width it's drawn at (`truncate` clips a letter instead).
    let text = crate::fitted::fitted(text, 0);
    let cell = div().w(px(w)).flex_none().px_2().flex().text_color(t.muted);
    if !on_right(key) {
        return cell.child(text);
    }
    cell.justify_end().child(
        div()
            .debug_selector(move || format!("cell-{key}-{i}"))
            .min_w_0()
            .flex()
            .child(text.hug()),
    )
}

/// The sort chevron beside a header's name, and the gap between them (`header` in `view/bars.rs`).
pub(in crate::pane) const SORT_MARK: f32 = 4. + 10.;

/// The items a script's column is worked out for at once: those listed, up to this many.
const SCRIPT_COL_ITEMS: usize = 2000;

/// A script's column: its values by path, for the folder they were worked out in.
pub(super) struct ScriptCol {
    pub(super) path: String,
    pub(super) root: String,
    pub(super) name: String,
    pub(super) values: std::collections::HashMap<String, String>,
    /// Where it was worked out, and whether it's being worked out now.
    for_dir: Option<String>,
    busy: bool,
    pub(super) error: Option<String>,
}

impl Pane {
    /// Shows script `s`'s column (None: none).
    pub(super) fn set_script_col(
        &mut self,
        s: Option<&ferry_core::scripts::ScriptInfo>,
        cx: &mut Context<Self>,
    ) {
        self.script_col = s.and_then(|s| {
            s.column.as_ref().map(|name| ScriptCol {
                path: s.path.clone(),
                root: s.root.clone(),
                name: name.clone(),
                values: Default::default(),
                for_dir: None,
                busy: false,
                error: None,
            })
        });
        cx.notify();
    }

    /// The script column's value of the item at `path`.
    pub(super) fn script_value(&self, path: &str) -> String {
        self.script_col
            .as_ref()
            .and_then(|c| c.values.get(path).cloned())
            .unwrap_or_default()
    }

    /// Works the script's column out for the items listed, off the UI thread, when it hasn't
    /// been for this folder, or items came that it has no value for.
    pub(super) fn fill_script_col(&mut self, cx: &mut Context<Self>) {
        let Some(c) = &self.script_col else {
            return;
        };
        if c.busy || c.error.is_some() || self.view == View::Columns {
            return;
        }
        let same_dir = c.for_dir.as_deref() == Some(self.path.as_str());
        let missing: Vec<Entry> = self
            .entries
            .iter()
            .filter(|e| !c.values.contains_key(&e.path))
            .take(SCRIPT_COL_ITEMS)
            .cloned()
            .collect();
        if same_dir && missing.is_empty() {
            return;
        }
        let (script, root, dev, dir) = (
            c.path.clone(),
            c.root.clone(),
            self.dev.clone(),
            self.path.clone(),
        );
        if let Some(c) = &mut self.script_col {
            c.busy = true;
            if !same_dir {
                c.values.clear();
            }
            c.for_dir = Some(dir.clone());
        }
        if missing.is_empty() {
            if let Some(c) = &mut self.script_col {
                c.busy = false;
            }
            return;
        }
        cx.spawn(async move |this, cx| {
            let paths: Vec<String> = missing.iter().map(|e| e.path.clone()).collect();
            let got = cx
                .background_executor()
                .spawn(async move {
                    ferry_core::scripts::rules::column(&script, &root, dev, &dir, missing)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(c) = &mut this.script_col else {
                    return;
                };
                c.busy = false;
                match got {
                    Ok(v) => c.values.extend(paths.into_iter().zip(v)),
                    Err(e) => {
                        c.error = Some(e.clone());
                        let words = format!("{}'s column: {e}", c.name);
                        this.tell(words, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
