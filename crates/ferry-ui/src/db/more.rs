//! The database view beyond the rows: a table's structure, the diagram of the tables and their
//! foreign keys, exporting what's shown (CSV, JSON or SQL, into Downloads), and changing rows where
//! changes are allowed (a cell, a new row, deleting one).

use super::*;
use crate::scrollbar::WheelOnAxis;
use crate::split::{self, From, Part};
use ferry_core::db::{Diagram, Edit, Structure, export::Format};

/// The Structure tab's Name and Type columns.
const NAME: Part = column("db-structure-name");
const TYPE: Part = column("db-structure-type");

const NEW_IN_LIST: &str = "INSERT INTO files (Filename, Size, \"Date Modified\", \"Date Created\", Attributes) VALUES ('', NULL, NULL, NULL, 32)";

const fn column(key: &'static str) -> Part {
    Part {
        key,
        from: From::Column { max: COL_MAX },
        min: COL_MIN,
        rest: 0.,
    }
}

/// What the view shows of the database.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum Tab {
    #[default]
    Rows,
    Structure,
    Diagram,
    /// The SQL script open.
    Script,
}

impl DbView {
    pub(super) fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        match tab {
            Tab::Structure => self.load_structure(cx),
            Tab::Diagram => self.load_diagram(cx),
            Tab::Rows | Tab::Script => {}
        }
        cx.notify();
    }

    pub(super) fn load_structure(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(t)) = (self.session.clone(), self.table.clone()) else {
            self.structure = Some(Err("Pick a table first.".into()));
            return;
        };
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { s.structure(&t) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.structure = Some(got);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn load_diagram(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.session.clone() else {
            return;
        };
        let schema = self
            .table
            .as_ref()
            .or(self.tables.first().map(|l| &l.t))
            .map(|t| t.schema.clone())
            .unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { db::diagram(&*s, &schema) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.diagram = Some(got);
                cx.notify();
            });
        })
        .detach();
    }

    /// Counts every row of the table shown, which reads the whole table.
    pub(super) fn count_rows(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(t)) = (self.session.clone(), self.table.clone()) else {
            return;
        };
        if self.counting {
            return;
        }
        self.counting = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let t2 = t.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    s.count(&t2)
                        .map_err(|e| format!("Couldn't count the rows: {e}"))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.table.as_ref() == Some(&t) {
                    this.counting = false;
                    this.counted = Some(got);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// What's shown (the table, or the SQL last run) as a file in Downloads.
    pub(super) fn export(&mut self, f: Format, cx: &mut Context<Self>) {
        let Some(s) = self.session.clone() else {
            return;
        };
        let (query, stem) = match (&self.table, &self.last_sql) {
            (Some(t), _) => (
                Query::Table {
                    table: t.clone(),
                    sort: None,
                    filter: None,
                },
                t.name.clone(),
            ),
            (None, Some(sql)) => (
                Query::Sql {
                    sql: sql.clone(),
                    confirmed: false,
                },
                "query".to_string(),
            ),
            (None, None) => return,
        };
        let dir = dirs::download_dir().unwrap_or_else(std::env::temp_dir);
        let mut to = dir.join(format!("{stem}.{}", f.ext()));
        let mut n = 2;
        while to.exists() {
            to = dir.join(format!("{stem} ({n}).{}", f.ext()));
            n += 1;
        }
        self.note = Some(("Exporting…".into(), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let t2 = to.clone();
            let got = cx
                .background_executor()
                .spawn(async move { s.export(query, f, &t2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match got {
                    Ok(rows) => (
                        format!(
                            "Exported {rows} rows to {}.",
                            ferry_core::platform::shown_native(&to)
                        ),
                        false,
                    ),
                    Err(e) => (e, true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether rows can be changed here: changes allowed, and a table's rows shown.
    pub(super) fn can_edit(&self) -> bool {
        self.allow && self.table.is_some() && self.cursor.is_some()
    }

    /// Starts changing cell (`row`, `col`).
    pub(super) fn edit_cell(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit() {
            return;
        }
        let now = self
            .rows
            .get(row)
            .and_then(|r| r.get(col))
            .map(|v| v.to_string())
            .unwrap_or_default();
        let now = if now == "NULL" { String::new() } else { now };
        let f = cx.new(|cx| {
            let mut f = TextField::new(&now, 0..now.len(), cx);
            f.set_in_row();
            f
        });
        let sub = cx.subscribe(&f, move |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(v) => {
                this.editing = None;
                let v = v.clone();
                this.apply(
                    vec![Edit::Update {
                        row: row as u64,
                        set: vec![(col, Some(v))],
                    }],
                    cx,
                )
            }
            FieldEvent::Cancel => {
                this.editing = None;
                cx.notify();
            }
            FieldEvent::Changed(_) => {}
        });
        window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
        self.editing = Some((row, col, f, sub));
        cx.notify();
    }

    /// Makes the cell being changed NULL.
    pub(super) fn set_null(&mut self, cx: &mut Context<Self>) {
        if let Some((row, col, _, _)) = self.editing.take() {
            self.apply(
                vec![Edit::Update {
                    row: row as u64,
                    set: vec![(col, None)],
                }],
                cx,
            )
        }
    }

    /// Deletes row `row`, once asked in the ask dialog.
    pub(super) fn delete_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            format!("Delete row {}?", row + 1),
            "It's deleted from the table.",
            "Delete",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.apply(vec![Edit::Delete { row: row as u64 }], cx)
                });
            },
        )
        .icon(Icon::Trash)
        .danger()
        .show(cx);
    }

    /// A new row, with the columns' defaults. A file list's needs a name, so the statement that
    /// adds one is put in the query box to fill in.
    pub(super) fn add_row(&mut self, cx: &mut Context<Self>) {
        if self.driver == "efu" {
            self.sql.update(cx, |f, cx| f.set_text(NEW_IN_LIST, cx));
            self.note = Some((
                "Fill in the new row's values in the query box, then run it.".into(),
                false,
            ));
            cx.notify();
            return;
        }
        self.apply(vec![Edit::Insert { values: vec![] }], cx)
    }

    fn apply(&mut self, edits: Vec<Edit>, cx: &mut Context<Self>) {
        let (Some(s), Some(c), Some(t)) = (self.session.clone(), self.cursor, self.table.clone())
        else {
            return;
        };
        if self.busy {
            // Rows are being read: the row numbers may not be the rows shown.
            self.note = Some((
                "Wait until the rows have loaded, then try again.".into(),
                true,
            ));
            cx.notify();
            return;
        }
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { s.apply(c, edits, false) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match got {
                    Ok(a) => {
                        let mut w = format!(
                            "Changed {} row{}: {}",
                            a.changed,
                            if a.changed == 1 { "" } else { "s" },
                            a.sql.join("; ")
                        );
                        if a.backup.is_some() {
                            w += &format!(
                                " The file was backed up first, on {}.",
                                ferry_core::platform::COMPUTER
                            );
                        }
                        // Shown again, unless another table was opened meanwhile.
                        if this.table.as_ref() == Some(&t) {
                            this.open_table(t, cx);
                        }
                        this.note = Some((w, false));
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn structure_view(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let s: &Structure = match &self.structure {
            None => {
                return div()
                    .p_4()
                    .text_color(t.muted)
                    .child("Reading…")
                    .into_any_element();
            }
            Some(Err(e)) => {
                return div()
                    .p_4()
                    .text_color(t.danger)
                    .child(e.clone())
                    .into_any_element();
            }
            Some(Ok(s)) => s,
        };
        let head = |w: &'static str| div().pt_3().text_xs().text_color(t.muted).child(w);
        div()
            .id("db-structure")
            .size_full()
            .overflow_y_scroll()
            .wheel_on_axis()
            .p_4()
            .flex()
            .flex_col()
            .gap_1()
            .on_drop(split::done)
            .child(head("Columns"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .text_xs()
                    .text_color(t.muted)
                    .border_b_1()
                    .border_color(t.line)
                    .child(split::heading(NAME, 200., t.line, "Name", cx))
                    .child(split::heading(TYPE, 140., t.line, "Type", cx))
                    .child("Details"),
            )
            .children(s.columns.iter().map(|c| {
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .child(
                        div()
                            .flex_none()
                            .w(px(split::size(NAME.key, 200., cx)))
                            .truncate()
                            .child(c.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(split::size(TYPE.key, 140., cx)))
                            .truncate()
                            .text_color(t.muted)
                            .child(c.decl.clone()),
                    )
                    .child(
                        div().text_xs().text_color(t.muted).child(
                            [
                                (c.pk > 0).then(|| format!("key {}", c.pk)),
                                c.not_null.then(|| "not null".to_string()),
                                c.default.clone().map(|d| format!("default {d}")),
                            ]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(", "),
                        ),
                    )
            }))
            .when(!s.foreign.is_empty(), |d| {
                d.child(head("Foreign keys"))
                    .children(s.foreign.iter().map(|f| {
                        div().child(format!(
                            "{} → {}({})",
                            f.from.join(", "),
                            f.table,
                            f.to.join(", ")
                        ))
                    }))
            })
            .when(!s.create.is_empty(), |d| {
                d.child(head("Made with")).children(
                    s.create
                        .iter()
                        .map(|c| div().font_family(MONO).text_xs().child(c.clone())),
                )
            })
            .scrollbars()
            .into_any_element()
    }

    pub(super) fn diagram_view(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let d: &Diagram = match &self.diagram {
            None => {
                return div()
                    .p_4()
                    .text_color(t.muted)
                    .child("Reading…")
                    .into_any_element();
            }
            Some(Err(e)) => {
                return div()
                    .p_4()
                    .text_color(t.danger)
                    .child(e.clone())
                    .into_any_element();
            }
            Some(Ok(d)) => d,
        };
        div()
            .id("db-diagram")
            .size_full()
            .overflow_y_scroll()
            .wheel_on_axis()
            .p_4()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_4()
            .items_start()
            .children(d.tables.iter().map(|tb| {
                div()
                    .w(px(240.))
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(t.line)
                    .rounded(crate::theme::size::r6())
                    .bg(t.side)
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .border_b_1()
                            .border_color(t.line)
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(tb.name.clone()),
                    )
                    .children(tb.columns.iter().map(|c| {
                        let fk = tb
                            .foreign
                            .iter()
                            .find(|f| f.from.contains(&c.name))
                            .map(|f| format!("→ {}", f.table));
                        div()
                            .px_2()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .when(c.pk > 0, |d| d.text_color(t.accent))
                                    .child(c.name.clone()),
                            )
                            .when_some(fk, |d, f| {
                                d.child(div().text_xs().text_color(t.ok).child(f))
                            })
                    }))
            }))
            .when(d.left_out > 0, |dv| {
                dv.child(
                    div()
                        .text_color(t.muted)
                        .child(format!("{} more tables left out.", d.left_out)),
                )
            })
            .scrollbars()
            .into_any_element()
    }
}
