//! The diagram of a schema's foreign keys: its tables as boxes of columns, and a line from each
//! foreign key to the table it refers to. Tables that are referred to stand to the left of those
//! that refer to them; tables with no keys either way come last.

use super::*;
use crate::api::{DbDiagram, DbDiagramTable};

const HEAD: f64 = 26.0;
const ROW: f64 = 18.0;
const PAD: f64 = 10.0;
/// About how wide a character of the diagram's 12px text is.
const CHAR: f64 = 7.0;
const GAP_X: f64 = 90.0;
const GAP_Y: f64 = 24.0;
const MARGIN: f64 = 16.0;
const MIN_W: f64 = 140.0;
const MAX_W: f64 = 340.0;
/// Columns listed in a box; the rest are counted.
const MAX_ROWS: usize = 40;

/// A diagram's tab.
#[derive(Clone, Copy)]
pub(super) struct DiagramTab {
    pub schema: StoredValue<String>,
    data: RwSignal<Option<Result<DbDiagram, String>>>,
}

impl DiagramTab {
    pub(super) fn new(schema: String) -> Self {
        DiagramTab {
            schema: StoredValue::new(schema),
            data: RwSignal::new(None),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Placed {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// A foreign key's line: from a table's row (None: its name) to another's.
#[derive(Clone, Debug, PartialEq)]
struct Edge {
    from: usize,
    from_row: Option<usize>,
    to: usize,
    to_row: Option<usize>,
}

#[derive(Debug)]
struct Layout {
    boxes: Vec<Placed>,
    edges: Vec<Edge>,
    width: f64,
    height: f64,
    /// Keys to tables not in the diagram (another schema's): table, and the one referred to.
    outside: Vec<(String, String)>,
}

/// The table a foreign key names: "name", or "schema.name" as Postgres writes one outside the
/// search path, perhaps in quotes.
fn target(schema: &str, name: &str, tables: &[DbDiagramTable]) -> Option<usize> {
    let n = name.replace('"', "");
    tables
        .iter()
        .position(|t| t.name == n || format!("{schema}.{}", t.name) == n)
}

fn rows_shown(t: &DbDiagramTable) -> usize {
    if t.columns.len() > MAX_ROWS {
        MAX_ROWS + 1
    } else {
        t.columns.len()
    }
}

/// A column's line in its box.
fn column_text(c: &crate::api::DbColumnInfo) -> String {
    if c.decl.is_empty() {
        c.name.clone()
    } else {
        format!("{}  {}", c.name, c.decl)
    }
}

/// Where a column is drawn: None when it's past MAX_ROWS (the line goes to the table's name).
fn row_of(t: &DbDiagramTable, column: Option<&String>) -> Option<usize> {
    let i = t.columns.iter().position(|c| Some(&c.name) == column)?;
    (i < MAX_ROWS).then_some(i)
}

fn layout(schema: &str, d: &DbDiagram) -> Layout {
    let ts = &d.tables;
    let n = ts.len();
    let mut edges = Vec::new();
    let mut outside = Vec::new();
    for (i, t) in ts.iter().enumerate() {
        for f in &t.foreign {
            match target(schema, &f.table, ts) {
                Some(j) => {
                    // Without columns named, a key refers to the primary key.
                    let to_col = f.to.first().cloned().or_else(|| {
                        ts[j]
                            .columns
                            .iter()
                            .find(|c| c.pk == 1)
                            .map(|c| c.name.clone())
                    });
                    edges.push(Edge {
                        from: i,
                        from_row: row_of(t, f.from.first()),
                        to: j,
                        to_row: row_of(&ts[j], to_col.as_ref()),
                    })
                }
                None => outside.push((t.name.clone(), f.table.clone())),
            }
        }
    }
    // A table stands one step right of the tables it refers to. A cycle stops growing at n.
    let mut level = vec![0usize; n];
    for _ in 0..n {
        let mut moved = false;
        for e in edges.iter().filter(|e| e.from != e.to) {
            let want = (level[e.to] + 1).min(n);
            if level[e.from] < want {
                level[e.from] = want;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let linked: Vec<bool> = (0..n)
        .map(|i| edges.iter().any(|e| e.from == i || e.to == i))
        .collect();
    let size = |t: &DbDiagramTable| {
        let chars = t
            .columns
            .iter()
            .take(MAX_ROWS)
            .map(|c| column_text(c).chars().count() + 3)
            .chain([t.name.chars().count()])
            .max()
            .unwrap_or(0);
        let w = (chars as f64 * CHAR + 2.0 * PAD).clamp(MIN_W, MAX_W);
        (w, HEAD + rows_shown(t) as f64 * ROW + PAD / 2.0)
    };
    let mut boxes = vec![
        Placed {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0
        };
        n
    ];
    let mut x = MARGIN;
    let mut tallest: f64 = 0.0;
    let top = level
        .iter()
        .zip(&linked)
        .filter(|(_, l)| **l)
        .map(|(v, _)| *v)
        .max();
    if let Some(top) = top {
        for lv in 0..=top {
            let mut y = MARGIN;
            let mut widest: f64 = 0.0;
            for i in (0..n).filter(|&i| linked[i] && level[i] == lv) {
                let (w, h) = size(&ts[i]);
                boxes[i] = Placed { x, y, w, h };
                y += h + GAP_Y;
                widest = widest.max(w);
            }
            if widest > 0.0 {
                x += widest + GAP_X;
            }
            tallest = tallest.max(y);
        }
    }
    // The rest in columns no taller than the linked ones (or 600 px).
    let limit = tallest.max(600.0);
    let (mut y, mut widest): (f64, f64) = (MARGIN, 0.0);
    for i in (0..n).filter(|&i| !linked[i]) {
        let (w, h) = size(&ts[i]);
        if y > MARGIN && y + h > limit {
            x += widest + GAP_Y;
            (y, widest) = (MARGIN, 0.0);
        }
        boxes[i] = Placed { x, y, w, h };
        y += h + GAP_Y;
        widest = widest.max(w);
        tallest = tallest.max(y);
    }
    let width = boxes.iter().map(|b| b.x + b.w).fold(0.0, f64::max) + MARGIN;
    let height = boxes.iter().map(|b| b.y + b.h).fold(0.0, f64::max) + MARGIN;
    Layout {
        boxes,
        edges,
        width,
        height,
        outside,
    }
}

/// Where a line meets a box, at a row or at the name.
fn row_y(b: &Placed, row: Option<usize>) -> f64 {
    match row {
        Some(r) => b.y + HEAD + r as f64 * ROW + ROW / 2.0,
        None => b.y + HEAD / 2.0,
    }
}

/// The line's path, and its arrowhead's, at the table referred to.
fn edge_paths(e: &Edge, boxes: &[Placed]) -> (String, String) {
    let (s, t) = (&boxes[e.from], &boxes[e.to]);
    let (y1, y2) = (row_y(s, e.from_row), row_y(t, e.to_row));
    let head = |x: f64, y: f64, dir: f64| {
        format!(
            "M{x} {y}L{} {}L{} {}Z",
            x + 7.0 * dir,
            y - 4.0,
            x + 7.0 * dir,
            y + 4.0
        )
    };
    if e.from == e.to {
        let x = s.x + s.w;
        let out = x + 36.0;
        (
            format!("M{x} {y1}C{out} {y1} {out} {y2} {x} {y2}"),
            head(x, y2, 1.0),
        )
    } else if t.x + t.w <= s.x {
        let (x1, x2) = (s.x, t.x + t.w);
        let dx = ((x1 - x2) / 2.0).max(30.0);
        (
            format!("M{x1} {y1}C{} {y1} {} {y2} {x2} {y2}", x1 - dx, x2 + dx),
            head(x2, y2, 1.0),
        )
    } else {
        // Same column, or a cycle that points right: round by the left.
        let (x1, x2) = (s.x, t.x);
        let out = x1.min(x2) - 40.0;
        (
            format!("M{x1} {y1}C{out} {y1} {out} {y2} {x2} {y2}"),
            head(x2, y2, -1.0),
        )
    }
}

/// `s` cut to about `px` wide, with "…" when it's cut.
fn fit(s: &str, px: f64) -> String {
    let max = ((px / CHAR) as usize).max(4);
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max - 1).collect();
        t.push('…');
        t
    }
}

#[component]
pub(super) fn DiagramView(tab: DiagramTab, conn: u32, session: u32) -> impl IntoView {
    let db = expect_context::<Ctx>().db;
    let DiagramTab { schema, data } = tab;
    if data.with_untracked(Option::is_none) {
        spawn_local(async move {
            let got = call::<DbDiagram>(
                "db_diagram",
                json!({ "id": session, "schema": schema.get_value() }),
            )
            .await;
            let _ = data.try_set(Some(got));
        });
    }
    move || match data.get() {
        None => view! { <p class="db-note db-diagram-note">"Reading the tables…"</p> }.into_any(),
        Some(Err(e)) => view! { <p class="db-err">{e}</p> }.into_any(),
        Some(Ok(d)) if d.tables.is_empty() => {
            view! { <p class="db-note db-diagram-note">"There are no tables here."</p> }.into_any()
        }
        Some(Ok(d)) => {
            let s = schema.get_value();
            let l = layout(&s, &d);
            let keys = l.edges.len();
            let mut said = format!(
                "{} {}, {} {}. Click a table to see its rows.",
                d.tables.len(),
                if d.tables.len() == 1 {
                    "table"
                } else {
                    "tables"
                },
                keys,
                if keys == 1 {
                    "foreign key"
                } else {
                    "foreign keys"
                },
            );
            if d.left_out > 0 {
                said.push_str(&format!(
                    " {} more tables are left out, so the diagram stays readable.",
                    d.left_out
                ));
            }
            if !l.outside.is_empty() {
                let names: Vec<String> = l
                    .outside
                    .iter()
                    .map(|(from, to)| format!("{from} → {to}"))
                    .collect();
                said.push_str(&format!(" Keys to other schemas: {}.", names.join(", ")));
            }
            let edges = l
                .edges
                .iter()
                .map(|e| {
                    let (line, head) = edge_paths(e, &l.boxes);
                    view! {
                        <path class="db-edge" d=line />
                        <path class="db-arrow" d=head />
                    }
                })
                .collect_view();
            let boxes = d
                .tables
                .into_iter()
                .zip(l.boxes)
                .map(|(t, b)| {
                    let fks: Vec<String> = t
                        .foreign
                        .iter()
                        .flat_map(|f| f.from.iter().cloned())
                        .collect();
                    let more = t.columns.len().saturating_sub(MAX_ROWS);
                    let rows = t
                        .columns
                        .iter()
                        .take(MAX_ROWS)
                        .enumerate()
                        .map(|(i, c)| {
                            let y = b.y + HEAD + i as f64 * ROW + ROW / 2.0 + 4.0;
                            let mark = if c.pk > 0 {
                                "PK"
                            } else if fks.contains(&c.name) {
                                "FK"
                            } else {
                                ""
                            };
                            let pk = c.pk > 0;
                            view! {
                                <text class="db-col-mark" x=b.x + PAD y=y>
                                    {mark}
                                </text>
                                <text class="db-col" class:pk=pk x=b.x + PAD + 22.0 y=y>
                                    {fit(&column_text(c), b.w - 2.0 * PAD - 22.0)}
                                </text>
                            }
                        })
                        .collect_view();
                    let more = (more > 0).then(|| {
                        let y = b.y + HEAD + MAX_ROWS as f64 * ROW + ROW / 2.0 + 4.0;
                        view! {
                            <text class="db-col more" x=b.x + PAD + 22.0 y=y>
                                {format!("and {more} more")}
                            </text>
                        }
                    });
                    let name = t.name.clone();
                    let table = TableRef {
                        schema: s.clone(),
                        name: t.name.clone(),
                    };
                    view! {
                        <g
                            class="db-box"
                            role="button"
                            tabindex="0"
                            aria-label=format!("Open {name}")
                            on:click=move |_| db.open_table(conn, table.clone(), false, Mode::Rows)
                        >
                            <title>{format!("{name}: click to see its rows")}</title>
                            <rect class="body" x=b.x y=b.y width=b.w height=b.h rx="6" />
                            <rect class="head" x=b.x y=b.y width=b.w height=HEAD rx="6" />
                            <path class="rule" d=format!("M{} {}h{}", b.x, b.y + HEAD, b.w) />
                            <text class="db-box-name" x=b.x + PAD y=b.y + HEAD / 2.0 + 4.5>
                                {fit(&name, b.w - 2.0 * PAD)}
                            </text>
                            {rows}
                            {more}
                        </g>
                    }
                })
                .collect_view();
            view! {
                <div class="db-diagram">
                    <p class="db-note db-diagram-note">{said}</p>
                    <svg
                        class="db-diagram-svg"
                        width=l.width
                        height=l.height
                        viewBox=format!("0 0 {} {}", l.width, l.height)
                    >
                        {edges}
                        {boxes}
                    </svg>
                </div>
            }
            .into_any()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{DbColumnInfo, DbForeign};

    fn col(name: &str, pk: u32) -> DbColumnInfo {
        DbColumnInfo {
            name: name.into(),
            decl: "INTEGER".into(),
            not_null: false,
            default: None,
            pk,
        }
    }

    fn table(name: &str, refs: &[(&str, &str)]) -> DbDiagramTable {
        let mut columns = vec![col("id", 1)];
        columns.extend(refs.iter().map(|(c, _)| col(c, 0)));
        DbDiagramTable {
            name: name.into(),
            columns,
            foreign: refs
                .iter()
                .map(|(c, t)| DbForeign {
                    from: vec![c.to_string()],
                    table: t.to_string(),
                    to: vec![],
                })
                .collect(),
        }
    }

    #[test]
    fn referred_to_tables_stand_left() {
        let d = DbDiagram {
            tables: vec![
                table(
                    "lines",
                    &[("order_id", "orders"), ("item_id", "public.items")],
                ),
                table("orders", &[("customer_id", "\"customers\"")]),
                table("customers", &[]),
                table("items", &[]),
                table("notes", &[]),
                table("audit", &[("x", "other.log")]),
            ],
            left_out: 0,
        };
        let l = layout("public", &d);
        let x = |i: usize| l.boxes[i].x;
        assert!(x(2) < x(1) && x(1) < x(0), "customers, orders, lines");
        assert_eq!(x(3), x(2), "items with customers");
        assert!(x(4) > x(0), "unlinked last");
        assert_eq!(l.edges.len(), 3);
        // Keys without columns named go to the primary key's row.
        assert!(l.edges.iter().all(|e| e.to_row == Some(0)));
        assert_eq!(l.outside, [("audit".to_string(), "other.log".to_string())]);
        assert!(l.width > x(4) && l.height > 0.0);
    }

    #[test]
    fn cycles_and_self_keys_end() {
        let d = DbDiagram {
            tables: vec![
                table("a", &[("b_id", "b")]),
                table("b", &[("a_id", "a")]),
                table("tree", &[("parent", "tree")]),
            ],
            left_out: 0,
        };
        let l = layout("main", &d);
        assert_eq!(l.edges.len(), 3);
        for e in &l.edges {
            let (line, head) = edge_paths(e, &l.boxes);
            assert!(line.starts_with('M') && head.ends_with('Z'));
        }
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(fit("short", 100.0), "short");
        let cut = fit(&"x".repeat(100), 70.0);
        assert_eq!(cut.chars().count(), 10);
        assert!(cut.ends_with('…'));
    }
}
