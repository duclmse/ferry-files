//! The database's tree, shown under it in the Developer view: its schemas (when there's more than the one),
//! their tables and views, each table's columns, in the Tables section, and the SQL scripts in
//! a section after it.

use super::*;
use crate::widgets::sized_icon;
use ferry_core::db::Node;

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

/// The schemas in the order first listed, each with its tables and its views. A schema is shown
/// as a branch of its own only when there's more than one, or it isn't SQLite's "main".
pub(super) fn grouped(list: &[Listed]) -> Vec<(String, Vec<&Listed>, Vec<&Listed>)> {
    let mut out: Vec<(String, Vec<&Listed>, Vec<&Listed>)> = vec![];
    for l in list {
        let i = match out.iter().position(|(s, ..)| *s == l.t.schema) {
            Some(i) => i,
            None => {
                out.push((l.t.schema.clone(), vec![], vec![]));
                out.len() - 1
            }
        };
        if l.view {
            out[i].2.push(l);
        } else {
            out[i].1.push(l);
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

/// The key a schema's Tables or Views are open by.
fn kind_key(schema: &str, view: bool) -> String {
    format!("k\n{schema}\n{view}")
}

/// A row of the tree, and how deep it is.
pub type TreeRow = (usize, gpui::AnyElement);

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

    /// The database's tree, for the Developer view to show under its connection, `base` deep:
    /// its folders of tables and views (closed at first), then its SQL scripts.
    pub fn side_rows(&self, base: usize, cx: &mut Context<Self>) -> Vec<TreeRow> {
        let mut rows: Vec<TreeRow> = vec![];
        self.table_rows(base, &mut rows, cx);
        rows.extend(self.scripts_rows(base, cx));
        rows
    }

    /// The database section's rows: a branch for each schema when there's more than the one,
    /// then a folder of its tables (each with its columns when shown) and one of its views.
    fn table_rows(&self, base: usize, rows: &mut Vec<TreeRow>, cx: &mut Context<Self>) {
        let t = theme(cx);
        let groups = grouped(&self.tables);
        let branches = groups.len() > 1
            || groups
                .first()
                .is_some_and(|(s, ..)| !s.is_empty() && s != "main");
        let mut n = 0usize;
        let mut next = || {
            n += 1;
            n
        };
        for (schema, tables, views) in &groups {
            let mut depth = base;
            // A schema of tables alone, or views alone, is on one row with them.
            let joined = branches && (tables.is_empty() || views.is_empty());
            if branches && !joined {
                let key = format!("s\n{schema}");
                let open = self.opened.contains(&key);
                rows.push((
                    base,
                    tree_row(
                        ("db-tree", next()),
                        base,
                        Some(open),
                        Icon::Database,
                        t.muted,
                        schema.clone(),
                        t,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_open(key.clone(), cx)))
                    .into_any_element(),
                ));
                if !open {
                    continue;
                }
                depth = base + 1;
            }
            for (view, list) in [(false, tables), (true, views)] {
                if list.is_empty() {
                    continue;
                }
                let mut depth = depth;
                {
                    let key = kind_key(schema, view);
                    let open = self.opened.contains(&key);
                    let label = div()
                        .flex()
                        .flex_row()
                        .gap_1()
                        .when(joined, |d| {
                            d.child(div().text_color(t.text).child(schema.clone()))
                                .child("/")
                        })
                        .child(if view { "Views" } else { "Tables" })
                        .child(div().text_color(t.subtle).child(list.len().to_string()));
                    rows.push((
                        depth,
                        tree_row(
                            ("db-tree", next()),
                            depth,
                            Some(open),
                            if joined { Icon::Database } else { Icon::Folder },
                            if joined { t.muted } else { t.accent },
                            label,
                            t,
                        )
                        .text_color(t.muted)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.toggle_open(key.clone(), cx)),
                        )
                        .into_any_element(),
                    ));
                    if !open {
                        continue;
                    }
                    depth += 1;
                }
                for l in list {
                    let on = self.table.as_ref() == Some(&l.t);
                    let cols = self.cols.get(&l.t);
                    let (open_t, show_t) = (l.t.clone(), l.t.clone());
                    let id = next();
                    let twisty = over_twisty(id, depth)
                        .tooltip(|_, cx| crate::widgets::Tip::view("Columns".into(), cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_columns(show_t.clone(), cx)
                        }));
                    rows.push((
                        depth,
                        tree_row(
                            ("db-tree", id),
                            depth,
                            Some(cols.is_some()),
                            if l.view { Icon::Eye } else { Icon::Grid },
                            t.muted,
                            l.t.name.clone(),
                            t,
                        )
                        .relative()
                        .when(on, |d| d.bg(t.selected))
                        .child(twisty)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.open_table(open_t.clone(), cx)),
                        )
                        .into_any_element(),
                    ));
                    match cols {
                        None => {}
                        Some(None) => rows.push((depth + 1, note_row("Reading…", depth + 1, t))),
                        Some(Some(Err(e))) => rows.push((depth + 1, note_row(e, depth + 1, t))),
                        Some(Some(Ok(cols))) => {
                            if cols.is_empty() {
                                rows.push((depth + 1, note_row("No columns.", depth + 1, t)));
                            }
                            for c in cols {
                                rows.push((
                                    depth + 1,
                                    tree_row(
                                        ("db-tree", next()),
                                        depth + 1,
                                        None,
                                        Icon::List,
                                        t.subtle,
                                        div()
                                            .flex()
                                            .flex_row()
                                            .gap_2()
                                            .child(c.name.clone())
                                            .child(
                                                div().text_color(t.subtle).child(c.detail.clone()),
                                            ),
                                        t,
                                    )
                                    .cursor_default()
                                    .text_sm()
                                    .into_any_element(),
                                ));
                            }
                        }
                    }
                }
            }
        }
        if self.tables.is_empty() && self.busy {
            rows.push((base, note_row("Reading…", base, t)));
        }
        if self.tables.is_empty() && self.session.is_some() && !self.busy {
            rows.push((base, note_row("No tables.", base, t)));
        }
    }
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
        .pl(px(8. + depth as f32 * INDENT + 22.))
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
        let names = |v: &Vec<&Listed>| v.iter().map(|l| l.t.name.clone()).collect::<Vec<_>>();
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].0, "public");
        assert_eq!(names(&g[0].1), ["a", "c"]);
        assert_eq!(names(&g[0].2), ["v"]);
        assert_eq!(g[1].0, "sales");
        assert!(g[1].2.is_empty());
    }
}
