//! The grid of rows: a result or a table's rows, read a page at a time as it's scrolled. Only the
//! rows in view are drawn, so a cursor with many pages read stays light to scroll.
//!
//! On a connection that allows changes, a table's rows can be changed in the value panel below
//! the grid, and rows added and deleted. The changes are only staged (`Staged`) until Save, which
//! shows the SQL first (`db_apply`'s dry run), then runs it all in one transaction.

use super::*;
use crate::api::{DbCell, DbColumn, DbEdit, DbFull, DbOpened, DbPage};
use std::collections::{BTreeMap, BTreeSet};

/// The height of a row, as in db.css.
const ROW_H: f64 = 24.0;
/// Rows drawn above and below those in view.
const OVERSCAN: usize = 20;

/// A row in the grid: one read from the cursor, or one being added (shown above them).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum At {
    Old(usize),
    New(usize),
}

/// The changes made in the grid and not yet saved.
#[derive(Clone, Default, PartialEq, Debug)]
pub(super) struct Staged {
    /// New values for rows read: row, then column; None is NULL.
    pub set: BTreeMap<usize, BTreeMap<usize, Option<String>>>,
    pub deleted: BTreeSet<usize>,
    /// Rows to add: the values given, by column. The other columns get their defaults.
    pub added: Vec<BTreeMap<usize, Option<String>>>,
}

impl Staged {
    /// How many rows change.
    pub(super) fn count(&self) -> usize {
        let set = self
            .set
            .keys()
            .filter(|r| !self.deleted.contains(r))
            .count();
        set + self.deleted.len() + self.added.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.count() == 0
    }

    /// The changes for `db_apply`: the deletes first, so an added row may take a deleted one's key.
    pub(super) fn edits(&self) -> Vec<DbEdit> {
        let mut out: Vec<DbEdit> = self
            .deleted
            .iter()
            .map(|&r| DbEdit::Delete { row: r as u64 })
            .collect();
        out.extend(
            self.set
                .iter()
                .filter(|(r, set)| !self.deleted.contains(r) && !set.is_empty())
                .map(|(&r, set)| DbEdit::Update {
                    row: r as u64,
                    set: set.iter().map(|(&c, v)| (c, v.clone())).collect(),
                }),
        );
        out.extend(self.added.iter().map(|vals| DbEdit::Insert {
            values: vals.iter().map(|(&c, v)| (c, v.clone())).collect(),
        }));
        out
    }

    /// The value staged for a cell: Some(None) for NULL; None when it's unchanged (for a new row:
    /// left to its default).
    fn value(&self, at: At, col: usize) -> Option<Option<String>> {
        match at {
            At::Old(r) => self.set.get(&r)?.get(&col).cloned(),
            At::New(i) => self.added.get(i)?.get(&col).cloned(),
        }
    }
}

/// A grid's state: kept by its tab, so it survives the tab being hidden.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Grid {
    cursor: RwSignal<Option<u32>>,
    pub columns: RwSignal<Vec<DbColumn>>,
    pub rows: RwSignal<Vec<Vec<DbCell>>>,
    pub done: RwSignal<bool>,
    pub loading: RwSignal<bool>,
    pub error: RwSignal<Option<String>>,
    /// Rows changed, for a statement that changes them.
    pub changed: RwSignal<Option<u64>>,
    pub ms: RwSignal<Option<u64>>,
    /// The picked cell: row and column.
    picked: RwSignal<Option<(At, usize)>>,
    /// Rows can be changed: a table's, on a connection that allows changes.
    pub editable: RwSignal<bool>,
    pub staged: RwSignal<Staged>,
    /// The picked cell's whole value, when the grid has only its start.
    full: RwSignal<Option<Result<DbFull, String>>>,
    /// Which open its answers belong to: answers for an older one are dropped.
    run: StoredValue<u32>,
    started: StoredValue<bool>,
    /// Where it was scrolled to, for when it's shown again.
    scroll: StoredValue<(i32, i32)>,
}

impl Grid {
    pub(super) fn new() -> Self {
        Grid {
            cursor: RwSignal::new(None),
            columns: RwSignal::new(vec![]),
            rows: RwSignal::new(vec![]),
            done: RwSignal::new(true),
            loading: RwSignal::new(false),
            error: RwSignal::new(None),
            changed: RwSignal::new(None),
            ms: RwSignal::new(None),
            picked: RwSignal::new(None),
            editable: RwSignal::new(false),
            staged: RwSignal::new(Staged::default()),
            full: RwSignal::new(None),
            run: StoredValue::new(0),
            started: StoredValue::new(false),
            scroll: StoredValue::new((0, 0)),
        }
    }

    pub(super) fn started(self) -> bool {
        self.started.get_value()
    }

    /// Runs `query` (a `db_open` query) in the background.
    pub(super) fn start(self, session: u32, query: serde_json::Value) {
        spawn_local(async move {
            let _ = self.open(session, query).await;
        });
    }

    /// Runs `query`, showing what it gives; the error, if any, is also returned.
    pub(super) async fn open(self, session: u32, query: serde_json::Value) -> Result<(), String> {
        self.close(session);
        let run = self.run.get_value() + 1;
        self.run.set_value(run);
        self.started.set_value(true);
        self.scroll.set_value((0, 0));
        self.loading.set(true);
        self.error.set(None);
        self.picked.set(None);
        self.full.set(None);
        self.staged.set(Staged::default());
        let got = call::<DbOpened>(
            "db_open",
            json!({ "id": session, "query": query, "rows": PAGE }),
        )
        .await;
        if self.run.try_get_value() != Some(run) {
            // Closed or run again meanwhile: its cursor isn't wanted.
            if let Ok(DbOpened {
                cursor: Some(c), ..
            }) = got
            {
                close_cursor(session, c);
            }
            return Ok(());
        }
        self.loading.set(false);
        match got {
            Ok(o) => {
                self.cursor.set(o.cursor);
                self.columns.set(o.columns);
                self.done.set(o.page.done);
                self.rows.set(o.page.rows);
                self.changed.set(o.changed);
                self.ms.set(Some(o.ms));
                Ok(())
            }
            Err(e) => {
                self.columns.set(vec![]);
                self.rows.set(vec![]);
                self.done.set(true);
                self.changed.set(None);
                self.ms.set(None);
                self.error.set(Some(e.clone()));
                Err(e)
            }
        }
    }

    /// Reads the next page, unless one is being read or there's none.
    fn more(self, session: u32) {
        let Some(cursor) = self.cursor.get_untracked() else {
            return;
        };
        if self.done.get_untracked() || self.loading.get_untracked() {
            return;
        }
        let run = self.run.get_value();
        self.loading.set(true);
        spawn_local(async move {
            let got = call::<DbPage>(
                "db_fetch",
                json!({ "id": session, "cursor": cursor, "rows": PAGE }),
            )
            .await;
            if self.run.try_get_value() != Some(run) {
                return;
            }
            self.loading.set(false);
            match got {
                Ok(p) => {
                    self.done.set(p.done);
                    self.rows.update(|r| r.extend(p.rows));
                }
                Err(e) => {
                    self.done.set(true);
                    self.error.set(Some(e));
                }
            }
        });
    }

    /// The backend's cursor for the rows shown.
    pub(super) fn cursor(self) -> Option<u32> {
        self.cursor.get_untracked()
    }

    /// Adds an empty row to fill in, and picks its first cell.
    pub(super) fn add_row(self) {
        let mut i = 0;
        self.staged.update(|s| {
            s.added.push(BTreeMap::new());
            i = s.added.len() - 1;
        });
        self.picked.set(Some((At::New(i), 0)));
        self.full.set(None);
    }

    /// Marks the picked cell's row to be deleted, or not; a row being added is taken away.
    pub(super) fn delete_picked(self) {
        let Some((at, _)) = self.picked.get_untracked() else {
            return;
        };
        match at {
            At::Old(r) => self.staged.update(|s| {
                if !s.deleted.remove(&r) {
                    s.deleted.insert(r);
                }
            }),
            At::New(i) => {
                self.staged.update(|s| {
                    if i < s.added.len() {
                        s.added.remove(i);
                    }
                });
                self.picked.set(None);
            }
        }
    }

    /// Drops the changes not saved.
    pub(super) fn discard(self) {
        if matches!(self.picked.get_untracked(), Some((At::New(_), _))) {
            self.picked.set(None);
        }
        self.staged.set(Staged::default());
    }

    /// Whether the picked row is marked to be deleted.
    pub(super) fn picked_deleted(self) -> bool {
        match self.picked.get() {
            Some((At::Old(r), _)) => self.staged.with(|s| s.deleted.contains(&r)),
            _ => false,
        }
    }

    pub(super) fn has_pick(self) -> bool {
        self.picked.with(Option::is_some)
    }

    /// Lets go of its cursor in the backend.
    pub(super) fn close(self, session: u32) {
        if let Some(c) = self.cursor.try_update(Option::take).flatten() {
            close_cursor(session, c);
        }
        // Answers on their way are for nothing now.
        if let Some(n) = self.run.try_get_value() {
            self.run.set_value(n + 1);
        }
        let _ = self.loading.try_set(false);
    }

    /// The cell's text for copying: its whole value, read if the grid has only its start.
    async fn cell_text(self, session: u32, at: At, col: usize) -> Option<String> {
        if let Some(v) = self.staged.with_untracked(|s| s.value(at, col)) {
            return Some(v.unwrap_or_default());
        }
        let At::Old(row) = at else {
            return Some(String::new());
        };
        let cell = self
            .rows
            .with_untracked(|r| r.get(row)?.get(col).cloned())?;
        match cell {
            DbCell::Text { len: Some(_), .. } | DbCell::Bytes { .. } => {
                let cursor = self.cursor.get_untracked()?;
                let full = call::<DbFull>(
                    "db_cell",
                    json!({ "id": session, "cursor": cursor, "row": row, "col": col }),
                )
                .await
                .ok()?;
                full.text.or_else(|| full.base64.map(|_| String::new()))
            }
            c => Some(plain(&c)),
        }
    }
}

fn close_cursor(session: u32, cursor: u32) {
    spawn_local(async move {
        let _ = call::<()>("db_close", json!({ "id": session, "cursor": cursor })).await;
    });
}

/// A value as copied: NULL as nothing, numbers and text as they are.
fn plain(c: &DbCell) -> String {
    match c {
        DbCell::Null => String::new(),
        DbCell::Int { v } | DbCell::Float { v } | DbCell::Text { v, .. } => v.clone(),
        DbCell::Bytes { len, .. } => format!("{len} bytes"),
    }
}

/// How wide a column starts, in characters: its name, or its first values if longer.
fn width_of(name: &str, rows: &[Vec<DbCell>], col: usize) -> usize {
    let longest = rows
        .iter()
        .take(50)
        .filter_map(|r| r.get(col))
        .map(|c| match c {
            DbCell::Null => 4,
            DbCell::Int { v } | DbCell::Float { v } => v.len(),
            DbCell::Text { v, .. } => v.chars().take(60).count(),
            DbCell::Bytes { .. } => 12,
        })
        .max()
        .unwrap_or(0);
    longest.max(name.chars().count() + 2).clamp(4, 40)
}

/// The grid of rows, with the picked cell's value below it. `export`, when given, is called with
/// "csv", "json" or "sql" to write every row to a file.
#[component]
pub(super) fn GridView(
    grid: Grid,
    session: u32,
    /// The sort, for a table: a column's header sorts by it.
    sort: Option<RwSignal<Option<(String, bool)>>>,
    on_sort: Option<Callback<String>>,
    export: Option<Callback<&'static str>>,
) -> impl IntoView {
    let scroller = NodeRef::<html::Div>::new();
    let area = NodeRef::<html::Textarea>::new();
    let top = RwSignal::new(0.0f64);
    let high = RwSignal::new(600.0f64);
    let widths = Memo::new(move |_| {
        grid.columns.with(|cs| {
            grid.rows.with_untracked(|rs| {
                cs.iter()
                    .enumerate()
                    .map(|(i, c)| width_of(&c.name, rs, i))
                    .collect::<Vec<_>>()
            })
        })
    });
    let added = Memo::new(move |_| grid.staged.with(|s| s.added.len()));
    let measure = move || {
        if let Some(el) = scroller.get_untracked() {
            top.set(el.scroll_top() as f64);
            high.set(el.client_height().max(100) as f64);
            grid.scroll.set_value((el.scroll_top(), el.scroll_left()));
            let left =
                el.scroll_height() as f64 - el.scroll_top() as f64 - el.client_height() as f64;
            if left < 2.0 * el.client_height() as f64 {
                grid.more(session);
            }
        }
    };
    scroller.on_load(move |el| {
        let (t, l) = grid.scroll.get_value();
        request_animation_frame(move || {
            el.set_scroll_top(t);
            el.set_scroll_left(l);
            measure();
        });
    });
    // A short first page may not fill the view: the next is read at once.
    Effect::new(move |_| {
        grid.rows.with(|_| ());
        request_animation_frame(measure);
    });
    // Rows being added come first, then those read: one list, by place.
    let place = move |at: At| match at {
        At::New(i) => i,
        At::Old(r) => added.get_untracked() + r,
    };
    let at_place = move |k: usize| {
        let n = added.get_untracked();
        if k < n {
            At::New(k)
        } else {
            At::Old(k - n)
        }
    };
    let window = Memo::new(move |_| {
        let n = grid.rows.with(Vec::len) + added.get();
        let first = ((top.get() / ROW_H) as usize)
            .saturating_sub(OVERSCAN)
            .min(n);
        let last = (((top.get() + high.get()) / ROW_H) as usize + OVERSCAN).min(n);
        (first, last, n)
    });
    let pick = move |at: At, col: usize| {
        grid.picked.set(Some((at, col)));
        grid.full.set(None);
        let At::Old(row) = at else {
            return;
        };
        let cut = grid.rows.with_untracked(|r| {
            matches!(
                r.get(row).and_then(|r| r.get(col)),
                Some(DbCell::Text { len: Some(_), .. } | DbCell::Bytes { .. })
            )
        });
        let Some(cursor) = grid.cursor.get_untracked().filter(|_| cut) else {
            return;
        };
        let run = grid.run.get_value();
        spawn_local(async move {
            let got = call::<DbFull>(
                "db_cell",
                json!({ "id": session, "cursor": cursor, "row": row, "col": col }),
            )
            .await;
            if grid.run.try_get_value() == Some(run)
                && grid.picked.get_untracked() == Some((at, col))
            {
                grid.full.set(Some(got));
            }
        });
    };
    // The value panel's box, to type the picked cell's new value in.
    let edit = move || {
        if grid.editable.get_untracked() {
            request_animation_frame(move || {
                if let Some(a) = area.get_untracked() {
                    let _ = a.focus();
                    a.select();
                }
            });
        }
    };
    // The picked cell kept in view.
    let reveal = move |k: usize| {
        let Some(el) = scroller.get_untracked() else {
            return;
        };
        let y = k as f64 * ROW_H;
        let head = ROW_H;
        let st = el.scroll_top() as f64;
        let h = el.client_height() as f64;
        if y < st {
            el.set_scroll_top(y as i32);
        } else if y + ROW_H + head > st + h {
            el.set_scroll_top((y + ROW_H + head - h) as i32);
        }
    };
    // A row added is shown at the top, picked.
    Effect::new(move |was: Option<usize>| {
        let n = added.get();
        if was.is_some_and(|w| n > w) {
            reveal(n - 1);
        }
        n
    });
    let keys = move |ev: web_sys::KeyboardEvent| {
        let Some((at, c)) = grid.picked.get_untracked() else {
            return;
        };
        let r = place(at);
        let rows = grid.rows.with_untracked(Vec::len) + added.get_untracked();
        let cols = grid.columns.with_untracked(Vec::len);
        if rows == 0 || cols == 0 {
            return;
        }
        let page = ((high.get_untracked() / ROW_H) as usize).max(2) - 1;
        let to = match ev.key().as_str() {
            "ArrowUp" => (r.saturating_sub(1), c),
            "ArrowDown" => ((r + 1).min(rows - 1), c),
            "ArrowLeft" => (r, c.saturating_sub(1)),
            "ArrowRight" | "Tab" => (r, (c + 1).min(cols - 1)),
            "PageUp" => (r.saturating_sub(page), c),
            "PageDown" => ((r + page).min(rows - 1), c),
            "Home" if ev.meta_key() || ev.ctrl_key() => (0, c),
            "End" if ev.meta_key() || ev.ctrl_key() => (rows - 1, c),
            "Home" => (r, 0),
            "End" => (r, cols - 1),
            "c" if ev.meta_key() || ev.ctrl_key() => {
                ev.prevent_default();
                spawn_local(async move {
                    if let Some(t) = grid.cell_text(session, at, c).await {
                        let _ = call::<()>("copy_text", json!({ "text": t })).await;
                    }
                });
                return;
            }
            "Enter" | "F2" => {
                ev.prevent_default();
                edit();
                return;
            }
            "Escape" => {
                grid.picked.set(None);
                return;
            }
            _ => return,
        };
        ev.prevent_default();
        if to != (r, c) {
            pick(at_place(to.0), to.1);
            reveal(to.0);
        }
    };
    let head = move || {
        let cols = grid.columns.get();
        let ws = widths.get();
        cols.into_iter()
            .enumerate()
            .map(|(i, c)| {
                let name = c.name.clone();
                let tip = match &c.decl {
                    Some(d) if !d.is_empty() => format!("{} ({d})", c.name),
                    _ => c.name.clone(),
                };
                let arrow = {
                    let name = name.clone();
                    move || match sort.and_then(|s| s.get()) {
                        Some((col, desc)) if col == name => {
                            if desc { " ↓" } else { " ↑" }
                        }
                        _ => "",
                    }
                };
                let w = ws.get(i).copied().unwrap_or(10);
                let click = {
                    let name = name.clone();
                    move |_| {
                        if let Some(f) = on_sort {
                            f.run(name.clone());
                        }
                    }
                };
                view! {
                    <th
                        style=format!("width: calc({w}ch + 16px)")
                        class:sorts=on_sort.is_some()
                        title=if on_sort.is_some() {
                            format!(
                                "{tip}. Click to sort by it; again to turn it round, a third time to stop.",
                            )
                        } else {
                            tip
                        }
                        on:click=click
                    >
                        {c.name}
                        {arrow}
                    </th>
                }
            })
            .collect_view()
    };
    let body = move || {
        let (first, last, _) = window.get();
        let staged = grid.staged.get();
        let cols = grid.columns.with(Vec::len);
        let n = staged.added.len();
        let read = grid.rows.with(|rs| {
            rs.get(first.saturating_sub(n).min(rs.len())..last.saturating_sub(n).min(rs.len()))
                .map(|s| s.to_vec())
                .unwrap_or_default()
        });
        let mut out = Vec::new();
        for k in first..last.min(n) {
            let at = At::New(k);
            let cells = (0..cols)
                .map(|c| {
                    let (text, class) = match staged.value(at, c) {
                        None => ("default".to_string(), "default"),
                        Some(None) => ("∅".to_string(), "null"),
                        Some(Some(v)) => (one_line(&v), ""),
                    };
                    view! {
                        <td
                            class=class
                            class:picked=move || grid.picked.get() == Some((at, c))
                            on:mousedown=move |_| pick(at, c)
                            on:dblclick=move |_| edit()
                        >
                            {text}
                        </td>
                    }
                })
                .collect_view();
            out.push(
                view! {
                    <tr class="added">
                        <td class="db-rn" title="A new row, added when you save">
                            "+"
                        </td>
                        {cells}
                    </tr>
                }
                .into_any(),
            );
        }
        let start = first.max(n) - n;
        for (k, row) in read.into_iter().enumerate() {
            let r = start + k;
            let at = At::Old(r);
            let deleted = staged.deleted.contains(&r);
            let cells = row
                .into_iter()
                .enumerate()
                .map(|(c, cell)| {
                    let (text, class, edited) = match staged.value(at, c) {
                        Some(None) => ("∅".to_string(), "null", true),
                        Some(Some(v)) => (one_line(&v), "", true),
                        None => (cell_view(&cell), cell_class(&cell), false),
                    };
                    view! {
                        <td
                            class=class
                            class:edited=edited
                            class:picked=move || grid.picked.get() == Some((at, c))
                            on:mousedown=move |_| pick(at, c)
                            on:dblclick=move |_| edit()
                        >
                            {text}
                        </td>
                    }
                })
                .collect_view();
            out.push(
                view! {
                    <tr class:deleted=deleted>
                        <td class="db-rn">{r + 1}</td>
                        {cells}
                    </tr>
                }
                .into_any(),
            );
        }
        out
    };
    let export_buttons = move || {
        let f = export?;
        grid.columns.with(|c| !c.is_empty()).then(|| {
            view! {
                <span class="db-export" role="group" aria-label="Export every row">
                    {ico(Icon::Export)}
                    {[("csv", "CSV"), ("json", "JSON"), ("sql", "SQL")]
                        .into_iter()
                        .map(|(format, label)| {
                            let tip = format!("Export every row as {label}, to a file you choose");
                            view! {
                                <button
                                    class="btn small"
                                    title=tip.clone()
                                    aria-label=tip
                                    on:click=move |_| f.run(format)
                                >
                                    {label}
                                </button>
                            }
                        })
                        .collect_view()}
                </span>
            }
        })
    };
    view! {
        <div class="db-grid-wrap">
            {move || { grid.error.get().map(|e| view! { <p class="db-err db-grid-err">{e}</p> }) }}
            <div
                class="db-grid"
                node_ref=scroller
                tabindex="0"
                on:scroll=move |_| measure()
                on:keydown=keys
            >
                <table style=move || {
                    let w: usize = widths.with(|ws| ws.iter().sum());
                    format!("width: calc({}ch + {}px)", w + 6, 16 * (widths.with(Vec::len) + 1))
                }>
                    <colgroup>
                        <col style="width: 6ch" />
                    </colgroup>
                    <thead>
                        <tr>
                            <th class="db-rn"></th>
                            {head}
                        </tr>
                    </thead>
                    <tbody>
                        <tr
                            class="db-gap"
                            style=move || format!("height: {}px", window.get().0 as f64 * ROW_H)
                        ></tr>
                        {body}
                        <tr
                            class="db-gap"
                            style=move || {
                                let (_, last, n) = window.get();
                                format!("height: {}px", (n - last) as f64 * ROW_H)
                            }
                        ></tr>
                    </tbody>
                </table>
            </div> <div class="db-foot">
                <span>
                    {move || {
                        let n = grid.rows.with(Vec::len) as u64;
                        let cols = grid.columns.with(Vec::is_empty);
                        match (grid.changed.get(), cols) {
                            (Some(c), true) => {
                                format!(
                                    "{} {} changed",
                                    thousands(c),
                                    if c == 1 { "row" } else { "rows" },
                                )
                            }
                            _ if grid.done.get() => {
                                format!("{} {}", thousands(n), if n == 1 { "row" } else { "rows" })
                            }
                            _ => format!("{} rows so far: scroll for more", thousands(n)),
                        }
                    }}
                </span>
                {move || {
                    let n = grid.staged.with(Staged::count);
                    (n > 0)
                        .then(|| {
                            view! {
                                <span class="db-unsaved">
                                    {format!(
                                        "{} {} changed, not saved yet",
                                        thousands(n as u64),
                                        if n == 1 { "row" } else { "rows" },
                                    )}
                                </span>
                            }
                        })
                }}
                {move || {
                    grid.ms
                        .get()
                        .map(|ms| view! { <span class="db-ms">{format!("{ms} ms")}</span> })
                }}
                {move || grid.loading.get().then(|| view! { <span class="spin"></span> })}
                <span class="db-grow"></span>
                {export_buttons}
            </div>
            {move || {
                grid.picked
                    .get()
                    .map(|(at, col)| {
                        view! { <ValuePanel grid session at col area grid_el=scroller /> }
                    })
            }}
        </div>
    }
}

fn cell_class(c: &DbCell) -> &'static str {
    match c {
        DbCell::Null => "null",
        DbCell::Int { .. } | DbCell::Float { .. } => "num",
        DbCell::Text { .. } => "",
        DbCell::Bytes { .. } => "bytes",
    }
}

fn cell_view(c: &DbCell) -> String {
    match c {
        // Not the word NULL, which a text value could be.
        DbCell::Null => "∅".into(),
        DbCell::Int { v } | DbCell::Float { v } => v.clone(),
        DbCell::Text { v, len } => {
            let line = one_line(v);
            if len.is_some() {
                line + "…"
            } else {
                line
            }
        }
        DbCell::Bytes { len, mime } => match mime {
            Some(m) => format!("{m}, {}", human_size(*len as u64)),
            None => format!("{} of bytes", human_size(*len as u64)),
        },
    }
}

/// A value on one line, as a cell shows it.
fn one_line(v: &str) -> String {
    v.chars()
        .take(200)
        .map(|c| if c == '\n' || c == '\r' { '↵' } else { c })
        .collect()
}

/// The picked cell's whole value: text, a picture, or how big its bytes are. Where rows can be
/// changed, its text is typed in a box here.
#[component]
fn ValuePanel(
    grid: Grid,
    session: u32,
    at: At,
    col: usize,
    area: NodeRef<html::Textarea>,
    grid_el: NodeRef<html::Div>,
) -> impl IntoView {
    let name = grid
        .columns
        .with_untracked(|cs| cs.get(col).map(|c| c.name.clone()))
        .unwrap_or_default();
    let cell = match at {
        At::Old(r) => grid.rows.with_untracked(|rs| rs.get(r)?.get(col).cloned()),
        At::New(_) => None,
    };
    let copy = move |_| {
        spawn_local(async move {
            if let Some(t) = grid.cell_text(session, at, col).await {
                let _ = call::<()>("copy_text", json!({ "text": t })).await;
            }
        });
    };
    let bytes = matches!(cell, Some(DbCell::Bytes { .. }));
    // The value before any change, Some(None) for NULL. None for bytes (not changed here), a new
    // row's (its default), and text cut short until the whole of it is read.
    let original = {
        let cell = cell.clone();
        Memo::new(move |_| match &cell {
            None | Some(DbCell::Bytes { .. }) => None,
            Some(DbCell::Null) => Some(None),
            Some(DbCell::Text { len: Some(_), .. }) => match grid.full.get() {
                Some(Ok(f)) if !f.cut => f.text.map(Some),
                _ => None,
            },
            Some(c) => Some(Some(plain(c))),
        })
    };
    let staged = Memo::new(move |_| grid.staged.with(|s| s.value(at, col)));
    let deleted = Memo::new(move |_| match at {
        At::Old(r) => grid.staged.with(|s| s.deleted.contains(&r)),
        At::New(_) => false,
    });
    let can_edit = Memo::new(move |_| {
        grid.editable.get()
            && !deleted.get()
            && !bytes
            && (matches!(at, At::New(_)) || original.with(Option::is_some))
    });
    // None: a new row's default.
    let current = Memo::new(move |_| staged.get().or_else(|| original.get()));
    let put = move |v: Option<String>| {
        let was = original.get_untracked();
        grid.staged.update(|s| match at {
            At::Old(r) => {
                let row = s.set.entry(r).or_default();
                if was.as_ref() == Some(&v) {
                    row.remove(&col);
                } else {
                    row.insert(col, v);
                }
                if row.is_empty() {
                    s.set.remove(&r);
                }
            }
            At::New(i) => {
                if let Some(row) = s.added.get_mut(i) {
                    row.insert(col, v);
                }
            }
        });
    };
    let undo = move |_| {
        grid.staged.update(|s| match at {
            At::Old(r) => {
                if let Some(row) = s.set.get_mut(&r) {
                    row.remove(&col);
                    if row.is_empty() {
                        s.set.remove(&r);
                    }
                }
            }
            At::New(i) => {
                if let Some(row) = s.added.get_mut(i) {
                    row.remove(&col);
                }
            }
        })
    };
    let back_to_grid = move || {
        if let Some(g) = grid_el.get_untracked() {
            let _ = g.focus();
        }
    };
    let state = move || {
        if deleted.get() {
            "deleted when you save"
        } else {
            match (at, staged.with(Option::is_some)) {
                (At::Old(_), true) => "changed",
                (At::New(_), false) => "its default",
                _ => "",
            }
        }
    };
    let cut = matches!(
        cell,
        Some(DbCell::Text { len: Some(_), .. } | DbCell::Bytes { .. })
    );
    let shown_cell = cell.clone().unwrap_or(DbCell::Null);
    let read_only = move || {
        let note = (grid.editable.get() && bytes)
            .then(|| view! { <p class="db-note">"Bytes can't be changed here."</p> });
        let value = if !cut {
            match &shown_cell {
                DbCell::Null => view! { <p class="db-note">"No value (NULL)"</p> }.into_any(),
                c => view! { <pre class="db-value">{plain(c)}</pre> }.into_any(),
            }
        } else {
            match grid.full.get() {
                None => view! { <p class="db-note">"Reading the whole value…"</p> }.into_any(),
                Some(Err(e)) => view! { <p class="db-err">{e}</p> }.into_any(),
                Some(Ok(f)) => {
                    let note = f.cut.then(|| {
                        let more = if grid.editable.get() {
                            " It's too long to change here."
                        } else {
                            ""
                        };
                        view! {
                            <p class="db-note">
                                {format!(
                                    "Only the first part is shown: it's {} in all.{more}",
                                    human_size(f.len as u64),
                                )}
                            </p>
                        }
                    });
                    let shown = match (f.text, f.base64, f.mime) {
                        (Some(t), _, _) => view! { <pre class="db-value">{t}</pre> }.into_any(),
                        (None, Some(b), Some(m)) if m.starts_with("image/") => {
                            view! { <img class="db-image" src=format!("data:{m};base64,{b}") alt="" /> }
                                .into_any()
                        }
                        (None, _, m) => view! {
                            <p class="db-note">
                                {format!(
                                    "{} of bytes{}",
                                    human_size(f.len as u64),
                                    m.map(|m| format!(", {m}")).unwrap_or_default(),
                                )}
                            </p>
                        }
                        .into_any(),
                    };
                    view! {
                        {note}
                        {shown}
                    }
                    .into_any()
                }
            }
        };
        view! {
            {note}
            {value}
        }
        .into_any()
    };
    let label = format!("New value of {name}");
    let body = move || {
        if !can_edit.get() {
            return read_only();
        }
        view! {
            <textarea
                class="db-edit"
                node_ref=area
                spellcheck="false"
                autocomplete="off"
                autocapitalize="off"
                aria-label=label.clone()
                placeholder=move || match current.get() {
                    None => "Its default",
                    Some(None) => "NULL",
                    Some(Some(_)) => "",
                }
                prop:value=move || current.get().flatten().unwrap_or_default()
                on:input=move |e| put(Some(event_target_value(&e)))
                on:keydown=move |e| {
                    if e.key() == "Escape" || (e.key() == "Enter" && (e.meta_key() || e.ctrl_key()))
                    {
                        e.prevent_default();
                        back_to_grid();
                    }
                }
            ></textarea>
        }
        .into_any()
    };
    let title = match at {
        At::Old(r) => format!("{}, row {}", name, r + 1),
        At::New(i) => format!("{}, new row {}", name, i + 1),
    };
    view! {
        <div class="db-panel">
            <div class="db-panel-head">
                <span class="db-panel-name">{title}</span>
                <span class="db-panel-state">{state}</span>
                {move || {
                    can_edit
                        .get()
                        .then(|| {
                            view! {
                                <button
                                    class="btn small icon-only"
                                    title="Set it to NULL: no value"
                                    aria-label="Set to NULL"
                                    disabled=move || current.get() == Some(None)
                                    on:click=move |_| put(None)
                                >
                                    {ico(Icon::Null)}
                                </button>
                            }
                        })
                }}
                {move || {
                    staged
                        .with(Option::is_some)
                        .then(|| {
                            view! {
                                <button
                                    class="btn small icon-only"
                                    title="Undo the change to this value"
                                    aria-label="Undo the change"
                                    on:click=undo
                                >
                                    {ico(Icon::Restore)}
                                </button>
                            }
                        })
                }}
                <button
                    class="btn small icon-only"
                    title=crate::os::keys("Copy the value (⌘C)")
                    aria-label="Copy the value"
                    on:click=copy
                >
                    {ico(Icon::Copy)}
                </button>
                <button
                    class="btn small icon-only"
                    title="Close (Esc)"
                    aria-label="Close"
                    on:click=move |_| grid.picked.set(None)
                >
                    {ico(Icon::Close)}
                </button>
            </div>
            <div class="db-panel-body">{body}</div>
        </div>
    }
}
