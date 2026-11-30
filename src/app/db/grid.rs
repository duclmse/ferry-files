//! The grid of rows: a result or a table's rows, read a page at a time as it's scrolled. Only the
//! rows in view are drawn, so a cursor with many pages read stays light to scroll.

use super::*;
use crate::api::{DbCell, DbColumn, DbFull, DbOpened, DbPage};

/// The height of a row, as in db.css.
const ROW_H: f64 = 24.0;
/// Rows drawn above and below those in view.
const OVERSCAN: usize = 20;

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
    picked: RwSignal<Option<(usize, usize)>>,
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
    async fn cell_text(self, session: u32, row: usize, col: usize) -> Option<String> {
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

/// The grid of rows, with the picked cell's value below it.
#[component]
pub(super) fn GridView(
    grid: Grid,
    session: u32,
    /// The sort, for a table: a column's header sorts by it.
    sort: Option<RwSignal<Option<(String, bool)>>>,
    on_sort: Option<Callback<String>>,
) -> impl IntoView {
    let scroller = NodeRef::<html::Div>::new();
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
    let window = Memo::new(move |_| {
        let n = grid.rows.with(Vec::len);
        let first = ((top.get() / ROW_H) as usize)
            .saturating_sub(OVERSCAN)
            .min(n);
        let last = (((top.get() + high.get()) / ROW_H) as usize + OVERSCAN).min(n);
        (first, last, n)
    });
    let pick = move |row: usize, col: usize| {
        grid.picked.set(Some((row, col)));
        grid.full.set(None);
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
                && grid.picked.get_untracked() == Some((row, col))
            {
                grid.full.set(Some(got));
            }
        });
    };
    // The picked cell kept in view.
    let reveal = move |row: usize| {
        let Some(el) = scroller.get_untracked() else {
            return;
        };
        let y = row as f64 * ROW_H;
        let head = ROW_H;
        let st = el.scroll_top() as f64;
        let h = el.client_height() as f64;
        if y < st {
            el.set_scroll_top(y as i32);
        } else if y + ROW_H + head > st + h {
            el.set_scroll_top((y + ROW_H + head - h) as i32);
        }
    };
    let keys = move |ev: web_sys::KeyboardEvent| {
        let Some((r, c)) = grid.picked.get_untracked() else {
            return;
        };
        let rows = grid.rows.with_untracked(Vec::len);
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
                    if let Some(t) = grid.cell_text(session, r, c).await {
                        let _ = call::<()>("copy_text", json!({ "text": t })).await;
                    }
                });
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
            pick(to.0, to.1);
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
        let rows = grid
            .rows
            .with(|rs| rs.get(first..last).map(|s| s.to_vec()).unwrap_or_default());
        rows.into_iter()
            .enumerate()
            .map(|(k, row)| {
                let r = first + k;
                view! {
                    <tr>
                        <td class="db-rn">{r + 1}</td>
                        {row
                            .into_iter()
                            .enumerate()
                            .map(|(c, cell)| {
                                view! {
                                    <td
                                        class=cell_class(&cell)
                                        class:picked=move || grid.picked.get() == Some((r, c))
                                        on:mousedown=move |_| pick(r, c)
                                    >
                                        {cell_view(&cell)}
                                    </td>
                                }
                            })
                            .collect_view()}
                    </tr>
                }
            })
            .collect_view()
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
                    grid.ms
                        .get()
                        .map(|ms| view! { <span class="db-ms">{format!("{ms} ms")}</span> })
                }}
                {move || grid.loading.get().then(|| view! { <span class="spin"></span> })}
            </div>
            {move || {
                grid.picked
                    .get()
                    .and_then(|(r, c)| {
                        let cell = grid.rows.with(|rs| rs.get(r)?.get(c).cloned())?;
                        let name = grid.columns.with(|cs| cs.get(c).map(|c| c.name.clone()))?;
                        Some(view! { <ValuePanel grid session row=r name cell /> })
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
            let line: String = v
                .chars()
                .take(200)
                .map(|c| if c == '\n' || c == '\r' { '↵' } else { c })
                .collect();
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

/// The picked cell's whole value: text, a picture, or how big its bytes are.
#[component]
fn ValuePanel(grid: Grid, session: u32, row: usize, name: String, cell: DbCell) -> impl IntoView {
    let col = grid.picked.get_untracked().map_or(0, |p| p.1);
    let copy = move |_| {
        spawn_local(async move {
            if let Some(t) = grid.cell_text(session, row, col).await {
                let _ = call::<()>("copy_text", json!({ "text": t })).await;
            }
        });
    };
    let cut = matches!(
        cell,
        DbCell::Text { len: Some(_), .. } | DbCell::Bytes { .. }
    );
    let body = move || {
        if !cut {
            return match &cell {
                DbCell::Null => view! { <p class="db-note">"No value (NULL)"</p> }.into_any(),
                c => view! { <pre class="db-value">{plain(c)}</pre> }.into_any(),
            };
        }
        match grid.full.get() {
            None => view! { <p class="db-note">"Reading the whole value…"</p> }.into_any(),
            Some(Err(e)) => view! { <p class="db-err">{e}</p> }.into_any(),
            Some(Ok(f)) => {
                let note = f.cut.then(|| {
                    view! {
                        <p class="db-note">
                            {format!(
                                "Only the first part is shown: it's {} in all.",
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
        <div class="db-panel">
            <div class="db-panel-head">
                <span class="db-panel-name">{format!("{name}, row {}", row + 1)}</span>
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
