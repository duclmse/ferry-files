//! The database's tree, shown under it in the Developer view: its schemas (when there's more than the one),
//! their tables and views, each table's columns, in the Tables section, and the SQL scripts in
//! a section after it.

use super::*;
use crate::widgets::sized_icon;
use ferry_core::db::Node;
use std::rc::Rc;

/// A table or a view, as listed.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub t: TableRef,
    pub view: bool,
}

/// A row's height in the tree, and how far each level is indented: as the sidebar's rows, which
/// it's shown among.
const ROW: f32 = 24.;
const INDENT: f32 = 16.;

/// The tables and views, schema by schema.
pub(super) fn tables(s: &dyn Session) -> Result<Vec<Listed>, String> {
    let mut out = vec![];
    for n in s.tree(&[])? {
        match n.kind.as_str() {
            "schema" => {
                for t in s.tree(std::slice::from_ref(&n.name))? {
                    if t.kind == "table" || t.kind == "view" {
                        out.push(Listed {
                            view: t.kind == "view",
                            t: TableRef {
                                schema: n.name.clone(),
                                name: t.name,
                            },
                        });
                    }
                }
            }
            "table" | "view" => out.push(Listed {
                view: n.kind == "view",
                t: TableRef {
                    schema: String::new(),
                    name: n.name,
                },
            }),
            _ => {}
        }
    }
    Ok(out)
}

/// The schemas in the order first listed, each with its tables and its views, by
/// their places in `list`. A schema is shown
/// as a branch of its own only when there's more than one, or it isn't SQLite's "main".
pub(super) fn grouped(list: &[Listed]) -> Vec<(String, Vec<usize>, Vec<usize>)> {
    let mut out: Vec<(String, Vec<usize>, Vec<usize>)> = vec![];
    for (n, l) in list.iter().enumerate() {
        let i = match out.iter().position(|(s, ..)| *s == l.t.schema) {
            Some(i) => i,
            None => {
                out.push((l.t.schema.clone(), vec![], vec![]));
                out.len() - 1
            }
        };
        if l.view {
            out[i].2.push(n);
        } else {
            out[i].1.push(n);
        }
    }
    out
}

/// A row of the tree: indented by its depth, a twisty when it opens (`open`), its icon and name.
pub(super) fn tree_row(
    id: impl Into<gpui::ElementId>,
    depth: usize,
    open: Option<bool>,
    i: Icon,
    icon_c: gpui::Rgba,
    label: impl IntoElement,
    t: crate::theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(ROW))
        .flex_none()
        .mx_1()
        .pl(px(4. + depth as f32 * INDENT))
        .pr_1()
        .rounded(crate::theme::size::r8())
        .hover(|s| s.bg(t.hover))
        .cursor_pointer()
        .child(
            div()
                .size(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .children(
                    open.map(|o| {
                        sized_icon(if o { Icon::Down } else { Icon::Right }, 11., t.muted)
                    }),
                ),
        )
        .child(sized_icon(i, 14., icon_c).flex_none())
        .child(div().flex_1().min_w_0().truncate().child(label))
}

/// The arrow of a row `depth` deep, over the one drawn, for a click of its own.
pub(super) fn over_twisty(id: usize, depth: usize) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("db-twisty", id))
        .absolute()
        .left(px(4. + depth as f32 * INDENT))
        .top_0()
        .w(px(16.))
        .h(px(ROW))
}

/// The key a schema is open by.
fn schema_key(schema: &str) -> String {
    format!("s\n{schema}")
}

/// The key a schema's Tables or Views are open by.
fn kind_key(schema: &str, view: bool) -> String {
    format!("k\n{schema}\n{view}")
}

/// A row of the tree, and how deep it is.
pub type TreeRow = (usize, gpui::AnyElement);

/// What a row of the database section is, for the rows in view alone to be drawn. Tables are by
/// their places in `DbView::tables`, columns by theirs in the table.
#[derive(Debug, PartialEq)]
enum SideRow {
    Schema {
        name: String,
        open: bool,
    },
    /// The tables or the views of a schema, `count` of them; `joined`: with it, on one row.
    Kind {
        schema: String,
        view: bool,
        joined: bool,
        count: usize,
        open: bool,
    },
    Table(usize),
    Column(usize, usize),
    /// Reading, nothing there, or what went wrong.
    Note(SharedString),
}

impl DbView {
    /// Folds or unfolds a section (they start open).
    pub(super) fn toggle_branch(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.closed.remove(&key) {
            self.closed.insert(key);
        }
        cx.notify();
    }

    /// Opens or closes a folder of the tree (they start closed).
    fn toggle_open(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.opened.remove(&key) {
            self.opened.insert(key);
        }
        cx.notify();
    }

    /// Shows or hides a table's columns, reading them the first time.
    pub(super) fn toggle_columns(&mut self, t: TableRef, cx: &mut Context<Self>) {
        if self.cols.remove(&t).is_some() {
            cx.notify();
            return;
        }
        let Some(s) = self.session.clone() else {
            return;
        };
        self.cols.insert(t.clone(), None);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let at = [t.schema.clone(), t.name.clone()];
            let got = cx
                .background_executor()
                .spawn(async move {
                    s.tree(&at).map(|nodes| {
                        nodes
                            .into_iter()
                            .filter(|n| n.kind == "column")
                            .collect::<Vec<Node>>()
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Still open: closed meanwhile, it stays closed.
                if let Some(slot) = this.cols.get_mut(&t) {
                    *slot = Some(got);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The tree of database `view`, for the Developer view to show under its connection in the
    /// scrolling column `held`: its folders of tables and views (closed at first), then its SQL
    /// scripts. There can be thousands of tables, so only the rows of those in view are built.
    pub fn side_tree(
        view: &Entity<Self>,
        held: &crate::sticky::Held,
        cx: &mut gpui::App,
    ) -> Vec<gpui::AnyElement> {
        let rows = Rc::new(view.read(cx).table_rows());
        let (depths, of) = (rows.clone(), view.clone());
        let tables = crate::sticky::rows(
            "db-tables",
            rows.len(),
            px(ROW),
            held,
            move |i| depths[i].0,
            move |i, _, cx| of.update(cx, |v, cx| v.side_row(i, &rows[i], cx)),
        );
        let scripts = view.update(cx, |v, cx| v.scripts_rows(0, cx));
        let mut out = vec![tables.into_any_element()];
        out.extend(crate::sticky::nest(scripts, held));
        out
    }

    /// The database section's rows, each with its depth: a branch for each schema when there's
    /// more than the one, then a folder of its tables (each with its columns when shown) and one
    /// of its views.
    fn table_rows(&self) -> Vec<(usize, SideRow)> {
        let mut rows = vec![];
        let groups = grouped(&self.tables);
        let branches = groups.len() > 1
            || groups
                .first()
                .is_some_and(|(s, ..)| !s.is_empty() && s != "main");
        for (schema, tables, views) in groups {
            let mut depth = 0;
            // A schema of tables alone, or views alone, is on one row with them.
            let joined = branches && (tables.is_empty() || views.is_empty());
            if branches && !joined {
                let open = self.opened.contains(&schema_key(&schema));
                let name = schema.clone();
                rows.push((depth, SideRow::Schema { name, open }));
                if !open {
                    continue;
                }
                depth += 1;
            }
            for (view, list) in [(false, tables), (true, views)] {
                if list.is_empty() {
                    continue;
                }
                let open = self.opened.contains(&kind_key(&schema, view));
                rows.push((
                    depth,
                    SideRow::Kind {
                        schema: schema.clone(),
                        view,
                        joined,
                        count: list.len(),
                        open,
                    },
                ));
                if !open {
                    continue;
                }
                for n in list {
                    rows.push((depth + 1, SideRow::Table(n)));
                    let note = match self.cols.get(&self.tables[n].t) {
                        None => continue,
                        Some(None) => "Reading…".into(),
                        Some(Some(Err(e))) => e.into(),
                        Some(Some(Ok(cols))) if cols.is_empty() => "No columns.".into(),
                        Some(Some(Ok(cols))) => {
                            let cols = (0..cols.len()).map(|c| (depth + 2, SideRow::Column(n, c)));
                            rows.extend(cols);
                            continue;
                        }
                    };
                    rows.push((depth + 2, SideRow::Note(note)));
                }
            }
        }
        if self.tables.is_empty() && self.busy {
            rows.push((0, SideRow::Note("Reading…".into())));
        }
        if self.tables.is_empty() && self.session.is_some() && !self.busy {
            rows.push((0, SideRow::Note("No tables.".into())));
        }
        rows
    }

    /// Row `n` of the database section drawn.
    fn side_row(
        &self,
        n: usize,
        (depth, row): &(usize, SideRow),
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let depth = *depth;
        let id = ("db-tree", n);
        match row {
            SideRow::Schema { name, open } => {
                let key = schema_key(name);
                tree_row(
                    id,
                    depth,
                    Some(*open),
                    Icon::Database,
                    t.muted,
                    name.clone(),
                    t,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_open(key.clone(), cx)))
                .into_any_element()
            }
            SideRow::Kind {
                schema,
                view,
                joined,
                count,
                open,
            } => {
                let key = kind_key(schema, *view);
                let label = div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .when(*joined, |d| {
                        d.child(div().text_color(t.text).child(schema.clone()))
                            .child("/")
                    })
                    .child(if *view { "Views" } else { "Tables" })
                    .child(div().text_color(t.subtle).child(count.to_string()));
                tree_row(
                    id,
                    depth,
                    Some(*open),
                    if *joined {
                        Icon::Database
                    } else {
                        Icon::Folder
                    },
                    if *joined { t.muted } else { t.accent },
                    label,
                    t,
                )
                .debug_selector(move || format!("db-tree-{n}"))
                .text_color(t.muted)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_open(key.clone(), cx)))
                .into_any_element()
            }
            SideRow::Table(i) => {
                let Some(l) = self.tables.get(*i) else {
                    return gpui::Empty.into_any_element();
                };
                let on = self.table.as_ref() == Some(&l.t);
                let (open_t, show_t) = (l.t.clone(), l.t.clone());
                let twisty = over_twisty(n, depth)
                    .debug_selector(move || format!("db-twisty-{n}"))
                    .tooltip(|_, cx| crate::widgets::Tip::view("Columns".into(), cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_columns(show_t.clone(), cx)
                    }));
                tree_row(
                    id,
                    depth,
                    Some(self.cols.contains_key(&l.t)),
                    if l.view { Icon::Eye } else { Icon::Grid },
                    t.muted,
                    l.t.name.clone(),
                    t,
                )
                .debug_selector(move || format!("db-tree-{n}"))
                .relative()
                .when(on, |d| d.bg(t.selected))
                .child(twisty)
                .on_click(cx.listener(move |this, _, _, cx| this.open_table(open_t.clone(), cx)))
                .into_any_element()
            }
            SideRow::Column(i, c) => {
                let cols = self.tables.get(*i).and_then(|l| self.cols.get(&l.t));
                let Some(c) = cols
                    .and_then(|c| c.as_ref()?.as_ref().ok())
                    .and_then(|v| v.get(*c))
                else {
                    return gpui::Empty.into_any_element();
                };
                let label = div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(c.name.clone())
                    .child(div().text_color(t.subtle).child(c.detail.clone()));
                tree_row(id, depth, None, Icon::List, t.subtle, label, t)
                    .debug_selector(move || format!("db-tree-{n}"))
                    .cursor_default()
                    .text_sm()
                    .into_any_element()
            }
            // On one line, as every row is as high: a long error is whole in its tooltip.
            SideRow::Note(text) => {
                let tip = text.clone();
                div()
                    .id(id)
                    .h(px(ROW))
                    .flex()
                    .items_center()
                    .pl(note_indent(depth))
                    .pr_2()
                    .text_sm()
                    .text_color(t.subtle)
                    .child(div().min_w_0().truncate().child(text.clone()))
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                    .into_any_element()
            }
        }
    }
}

/// Where a note's words start: under the names of the rows as deep.
fn note_indent(depth: usize) -> gpui::Pixels {
    px(8. + depth as f32 * INDENT + 22.)
}

/// A quiet line in the tree: reading, nothing there, or what went wrong.
pub(super) fn note_row(
    text: impl Into<SharedString>,
    depth: usize,
    t: crate::theme::Theme,
) -> gpui::AnyElement {
    div()
        .flex_none()
        .min_h(px(ROW))
        .flex()
        .items_center()
        .pl(note_indent(depth))
        .pr_2()
        .text_sm()
        .text_color(t.subtle)
        .child(text.into())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(schema: &str, name: &str, view: bool) -> Listed {
        Listed {
            t: TableRef {
                schema: schema.into(),
                name: name.into(),
            },
            view,
        }
    }

    #[test]
    fn tables_and_views_are_grouped_by_schema() {
        let list = [
            l("public", "a", false),
            l("public", "v", true),
            l("sales", "b", false),
            l("public", "c", false),
        ];
        let g = grouped(&list);
        let names = |v: &Vec<usize>| {
            v.iter()
                .map(|&n| list[n].t.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].0, "public");
        assert_eq!(names(&g[0].1), ["a", "c"]);
        assert_eq!(names(&g[0].2), ["v"]);
        assert_eq!(g[1].0, "sales");
        assert!(g[1].2.is_empty());
    }

    /// The Developer view's column, with a tree in it.
    struct Column(Entity<DbView>, crate::sticky::Held);

    impl Render for Column {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.1.begin();
            div()
                .id("column")
                .size_full()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&self.1.scroll)
                .children(DbView::side_tree(&self.0, &self.1, cx))
        }
    }

    #[gpui::test]
    fn a_database_of_many_tables_builds_the_rows_in_view(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        let mac = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let view = cx.update(|cx| {
            cx.new(|cx| {
                let mut v = DbView::blank(mac.clone(), mac, "/t.db".into(), None, cx);
                v.tables = (0..5000)
                    .map(|i| l("main", &format!("t{i}"), i >= 4000))
                    .collect();
                v
            })
        });
        let held = crate::sticky::Held::default();
        let column = Column(view.clone(), held.clone());
        let (c, cx) = cx.add_window_view(|_, _| column);
        cx.simulate_resize(gpui::size(px(300.), px(480.)));
        let click = |at: &'static str, cx: &mut gpui::VisualTestContext| {
            let at = cx.debug_bounds(at).unwrap().center();
            cx.simulate_click(at, gpui::Modifiers::default());
            c.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        };
        // Tables and Views, closed; opened, the tables come between them.
        assert_eq!(view.read_with(cx, |v, _| v.table_rows().len()), 2);
        click("db-tree-0", cx);
        assert_eq!(view.read_with(cx, |v, _| v.table_rows().len()), 4002);
        assert!(cx.debug_bounds("db-tree-19").is_some());
        assert!(cx.debug_bounds("db-tree-21").is_none());
        // A table's columns, one with an error: a row each, the error's as high as the others.
        view.update(cx, |v, _| {
            let col = |n: &str| Node::new(n, "column", "int", true);
            let cols = Ok(vec![col("a"), col("b")]);
            v.cols.insert(v.tables[2000].t.clone(), Some(cols));
            let e = Err("a long error. ".repeat(40));
            v.cols.insert(v.tables[2001].t.clone(), Some(e));
        });
        held.scroll
            .set_offset(gpui::point(px(0.), px(-ROW * 1999.)));
        c.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            let rows = v.table_rows();
            assert_eq!(rows[2001], (1, SideRow::Table(2000)));
            assert_eq!(rows[2003], (2, SideRow::Column(2000, 1)));
            assert!(matches!(&rows[2005], (2, SideRow::Note(e)) if e.len() > 500));
            assert_eq!(rows[2006], (1, SideRow::Table(2002)));
        });
        let top = |at: &'static str, cx: &mut gpui::VisualTestContext| {
            cx.debug_bounds(at).map(|b| b.top())
        };
        // The folder stays at the top, over the table.
        assert_eq!(top("db-tree-0", cx), Some(px(0.)));
        assert_eq!(top("db-tree-2001", cx), Some(px(ROW * 2.)));
        assert_eq!(top("db-tree-2006", cx), Some(px(ROW * 7.)));
        // The arrow folds the columns away.
        click("db-twisty-2001", cx);
        view.read_with(cx, |v, _| {
            assert_eq!(v.table_rows()[2002], (1, SideRow::Table(2001)));
        });
        // Closed from the top, the tree is at its folder.
        click("db-tree-0", cx);
        assert_eq!(view.read_with(cx, |v, _| v.table_rows().len()), 2);
        assert_eq!(held.scroll.offset().y, px(0.));
    }
}
