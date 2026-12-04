//! The connection's folder of SQL scripts, in the tree after its tables: folders and `.sql` files
//! to open, make, rename and delete (ferry-core's `db::script`, every change through `Device`). A
//! script opens in the Editor, in a tab of its own beside Rows, where Run runs it (or the part
//! selected) and ⌘S saves it.

use super::tree::{note_row, section_head, tree_row};
use super::*;
use crate::editor::{Editor, EditorEvent};
use ferry_core::db::script;
use ferry_core::device::{basename, dirname, Entry};
use gpui::Focusable;

/// A name being typed in the tree.
pub(super) enum Naming {
    /// A new script, or a new folder, in this folder.
    NewScript(String),
    NewFolder(String),
    /// A new name for this script (false) or folder (true).
    Rename(String, bool),
}

/// The script open in the view's Script tab.
pub(super) struct Script {
    pub path: String,
    pub ed: Entity<Editor>,
    pub _sub: Subscription,
}

impl DbView {
    /// Lists folder `dir` of the scripts (again).
    pub(super) fn list_scripts(&mut self, dir: String, cx: &mut Context<Self>) {
        let mac = self.mac.clone();
        cx.spawn(async move |this, cx| {
            let d = dir.clone();
            let got = cx
                .background_executor()
                .spawn(async move { script::list(&mac, &d) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.script_items.insert(dir, got);
                cx.notify();
            });
        })
        .detach();
    }

    /// Lists every folder open again: after a change, or Refresh.
    pub(super) fn relist_scripts(&mut self, cx: &mut Context<Self>) {
        // The folders open (the scripts' own folder among them, unless it's closed).
        let mut dirs: Vec<String> = self.scripts_open.iter().cloned().collect();
        if !dirs.contains(&self.sql_dir) {
            dirs.push(self.sql_dir.clone());
        }
        // What was listed of a folder now closed is read again when it's opened.
        self.script_items.retain(|d, _| dirs.contains(d));
        for d in dirs {
            self.list_scripts(d, cx);
        }
    }

    fn toggle_script_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        if !self.scripts_open.remove(&dir) {
            self.scripts_open.insert(dir.clone());
            self.list_scripts(dir, cx);
        }
        cx.notify();
    }

    /// A field in the tree for a name: a new script's or folder's, or a new one for an item.
    pub(super) fn start_naming(
        &mut self,
        naming: Naming,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (text, chosen) = match &naming {
            Naming::Rename(path, dir) => {
                let name = basename(path).to_string();
                let stem = match name.rfind('.') {
                    Some(i) if i > 0 && !dir => i,
                    _ => name.len(),
                };
                (name, 0..stem)
            }
            _ => (String::new(), 0..0),
        };
        // A new item's folder is opened, to show it there.
        if let Naming::NewScript(d) | Naming::NewFolder(d) = &naming {
            if *d != self.sql_dir && self.scripts_open.insert(d.clone()) {
                self.list_scripts(d.clone(), cx);
            }
            self.closed.remove("scripts");
        }
        let field = cx.new(|cx| {
            let mut f = TextField::new(&text, chosen, cx);
            f.set_hint(match &naming {
                Naming::NewScript(_) => "Script name, then Enter",
                Naming::NewFolder(_) => "Folder name, then Enter",
                Naming::Rename(..) => "New name, then Enter",
            });
            f
        });
        let sub = cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(name) => this.finish_naming(name.clone(), cx),
            FieldEvent::Cancel => {
                this.naming = None;
                cx.notify();
            }
            FieldEvent::Changed(_) => {}
        });
        window.focus(&field.focus_handle(cx));
        self.naming = Some((naming, field, sub));
        self.script_deleting = None;
        cx.notify();
    }

    fn finish_naming(&mut self, typed: String, cx: &mut Context<Self>) {
        let Some((naming, ..)) = self.naming.take() else {
            return;
        };
        if typed.trim().is_empty() {
            cx.notify();
            return;
        }
        // A script open with changes not saved isn't moved from under them.
        if let Naming::Rename(path, _) = &naming {
            if let Some(s) = self.script.as_ref().filter(|s| within(&s.path, path)) {
                if s.ed.read(cx).is_dirty() {
                    self.note = Some((format!("Save or close {} first.", basename(&s.path)), true));
                    cx.notify();
                    return;
                }
            }
        }
        let mac = self.mac.clone();
        cx.spawn(async move |this, cx| {
            let job = match &naming {
                Naming::NewScript(d) => (d.clone(), true, None),
                Naming::NewFolder(d) => (d.clone(), false, None),
                Naming::Rename(p, dir) => (dirname(p), false, Some((p.clone(), *dir))),
            };
            let got = cx
                .background_executor()
                .spawn(async move {
                    match job {
                        (_, _, Some((p, dir))) => script::rename(&mac, &p, dir, &typed),
                        (d, true, None) => script::new_script(&mac, &d, &typed),
                        (d, false, None) => script::new_folder(&mac, &d, &typed),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match got {
                    Ok(path) => {
                        this.note = None;
                        match naming {
                            Naming::NewScript(_) => this.open_script(path, cx),
                            Naming::NewFolder(_) => {
                                this.scripts_open.insert(path.clone());
                            }
                            Naming::Rename(old, _) => this.renamed(&old, &path, cx),
                        }
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                this.relist_scripts(cx);
            });
        })
        .detach();
    }

    /// After `old` was renamed `new`: its open folders and its open script go with it.
    fn renamed(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        let moved = |p: &str| -> String {
            if p == old {
                new.to_string()
            } else {
                format!("{new}{}", &p[old.len()..])
            }
        };
        self.scripts_open = self
            .scripts_open
            .drain()
            .map(|d| if within(&d, old) { moved(&d) } else { d })
            .collect();
        self.script_items.retain(|d, _| !within(d, old));
        if let Some(path) = self
            .script
            .as_ref()
            .filter(|s| within(&s.path, old))
            .map(|s| moved(&s.path))
        {
            self.open_script(path, cx);
        }
    }

    /// Deletes a script (backed up) or an empty folder, once asked twice.
    fn delete_script(&mut self, path: String, cx: &mut Context<Self>) {
        if self.script_deleting.as_deref() != Some(path.as_str()) {
            self.script_deleting = Some(path);
            cx.notify();
            return;
        }
        self.script_deleting = None;
        if let Some(s) = self.script.as_ref().filter(|s| within(&s.path, &path)) {
            if s.ed.read(cx).is_dirty() {
                self.note = Some((format!("Save or close {} first.", basename(&s.path)), true));
                cx.notify();
                return;
            }
            self.close_script(cx);
        }
        let mac = self.mac.clone();
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let got = cx
                .background_executor()
                .spawn(async move { script::delete(&mac, &p) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match got {
                    Ok(()) => (format!("Deleted {}.", basename(&path)), false),
                    Err(e) => (e, true),
                });
                this.scripts_open.remove(&path);
                this.relist_scripts(cx);
            });
        })
        .detach();
    }

    /// Opens a script in the Script tab, in place of the one there (which must be saved).
    pub(super) fn open_script(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(s) = &self.script {
            if s.path == path {
                self.set_tab(Tab::Script, cx);
                return;
            }
            if s.ed.read(cx).is_dirty() {
                self.note = Some((format!("Save or close {} first.", basename(&s.path)), true));
                cx.notify();
                return;
            }
        }
        let mac = self.mac.clone();
        cx.spawn(async move |this, cx| {
            let (m, p) = (mac.clone(), path.clone());
            let got = cx
                .background_executor()
                .spawn(async move { Editor::read(&m, &p) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match got {
                    Ok((text, version)) => {
                        let ed = cx.new(|cx| Editor::new(mac, path.clone(), text, version, cx));
                        let sub = cx.subscribe(&ed, |this, _, ev: &EditorEvent, cx| match ev {
                            EditorEvent::Closed => this.close_script(cx),
                            EditorEvent::Saved => this.relist_scripts(cx),
                        });
                        this.script = Some(Script {
                            path,
                            ed,
                            _sub: sub,
                        });
                        this.focus_script = true;
                        this.note = None;
                        this.tab = Tab::Script;
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The script open has changes not saved.
    pub fn unsaved(&self, cx: &gpui::App) -> bool {
        self.script
            .as_ref()
            .is_some_and(|s| s.ed.read(cx).is_dirty())
    }

    /// Shows the script, when it has changes not saved.
    pub fn show_unsaved(&mut self, cx: &mut Context<Self>) {
        if self.unsaved(cx) {
            self.tab = Tab::Script;
            cx.notify();
        }
    }

    pub(super) fn close_script(&mut self, cx: &mut Context<Self>) {
        self.script = None;
        if self.tab == Tab::Script {
            self.tab = Tab::Rows;
        }
        cx.notify();
    }

    /// Runs the open script, or the part of it selected.
    pub(super) fn run_script(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.script else {
            return;
        };
        let sql = s.ed.read(cx).run_text().trim().to_string();
        if sql.is_empty() {
            self.note = Some(("The script is empty.".into(), true));
            cx.notify();
            return;
        }
        self.run_sql(sql, false, cx);
    }

    /// Format: lays out the selected SQL, or all of the script, a clause a line, in the
    /// connection's dialect. One undo step.
    pub(super) fn format_script(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.script else {
            return;
        };
        let driver = self.driver.clone();
        let changed = s.ed.update(cx, |ed, cx| {
            ed.rewrite_run_text(|sql| script::format(sql, &driver), cx)
        });
        if !changed {
            self.note = Some(("The SQL is laid out already.".into(), false));
        }
        self.focus_script = true;
        cx.notify();
    }

    /// The scripts' rows in the tree: the section's heading, then its folders and scripts.
    pub(super) fn scripts_rows(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme(cx);
        let open = !self.closed.contains("scripts");
        let root = self.sql_dir.clone();
        let (r1, r2) = (root.clone(), root.clone());
        let mut rows = vec![
            section_head("db-scripts", "SQL scripts", None, open, false, t)
                .group("db-scripts")
                .on_click(cx.listener(|this, _, _, cx| this.toggle_branch("scripts".into(), cx)))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .invisible()
                        .group_hover("db-scripts", |s| s.visible())
                        .child(icon_button(
                            "db-script-new",
                            Icon::FilePlus,
                            "New SQL script",
                            true,
                            t,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.start_naming(Naming::NewScript(r1.clone()), window, cx)
                            }),
                        ))
                        .child(icon_button(
                            "db-script-folder",
                            Icon::FolderPlus,
                            "New folder",
                            true,
                            t,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.start_naming(Naming::NewFolder(r2.clone()), window, cx)
                            }),
                        ))
                        .child(icon_button(
                            "db-script-refresh",
                            Icon::Refresh,
                            "List the scripts again",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.relist_scripts(cx)
                            }),
                        )),
                )
                .into_any_element(),
        ];
        if open {
            let mut n = 0;
            self.script_dir_rows(&root, 0, &mut n, &mut rows, cx);
        }
        rows
    }

    /// The rows of scripts folder `dir`, at `depth`, and of its folders that are open.
    fn script_dir_rows(
        &self,
        dir: &str,
        depth: usize,
        n: &mut usize,
        rows: &mut Vec<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let t = theme(cx);
        // A name being typed for something new here comes first.
        if let Some((Naming::NewScript(d) | Naming::NewFolder(d), field, _)) = &self.naming {
            if d == dir {
                let i = match &self.naming {
                    Some((Naming::NewFolder(_), ..)) => Icon::Folder,
                    _ => Icon::FileText,
                };
                rows.push(
                    tree_row("db-naming", depth, None, i, t.accent, field.clone(), t)
                        .bg(t.selected)
                        .into_any_element(),
                );
            }
        }
        let items: &[Entry] = match self.script_items.get(dir) {
            None => {
                rows.push(note_row("Reading…", depth, t));
                return;
            }
            Some(Err(e)) => {
                rows.push(note_row(e.clone(), depth, t));
                return;
            }
            Some(Ok(items)) => items,
        };
        let naming_here = matches!(
            &self.naming,
            Some((Naming::NewScript(d) | Naming::NewFolder(d), ..)) if d == dir
        );
        if items.is_empty() && !naming_here {
            rows.push(note_row(
                if depth == 1 {
                    "No scripts yet."
                } else {
                    "Empty."
                },
                depth,
                t,
            ));
        }
        for e in items {
            *n += 1;
            let id = *n;
            let path = e.path.clone();
            let renaming = match &self.naming {
                Some((Naming::Rename(p, _), f, _)) if *p == e.path => Some(f.clone()),
                _ => None,
            };
            let open = e.dir.then(|| self.scripts_open.contains(&e.path));
            let shown = self.script.as_ref().is_some_and(|s| s.path == e.path);
            let group: SharedString = format!("db-script-row-{id}").into();
            let label: gpui::AnyElement = match renaming {
                Some(f) => f.into_any_element(),
                None => e.name.clone().into_any_element(),
            };
            let armed = self.script_deleting.as_deref() == Some(e.path.as_str());
            let (p1, p2, p3, p4) = (path.clone(), path.clone(), path.clone(), path.clone());
            let dir_ = e.dir;
            // Over the row's right end, on its hover, so they take no room from the name.
            let mut buttons = div()
                .absolute()
                .right_0()
                .top_0()
                .h_full()
                .pl_1()
                .flex()
                .flex_row()
                .items_center()
                .bg(t.hover)
                .when(!armed, |d| {
                    d.invisible().group_hover(group.clone(), |s| s.visible())
                });
            if e.dir {
                let (q1, q2) = (path.clone(), path.clone());
                buttons = buttons
                    .child(icon_button(
                        ("db-script-new-in", id),
                        Icon::FilePlus,
                        "New SQL script in this folder",
                        true,
                        t,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.start_naming(Naming::NewScript(q1.clone()), window, cx)
                        }),
                    ))
                    .child(icon_button(
                        ("db-script-folder-in", id),
                        Icon::FolderPlus,
                        "New folder in this folder",
                        true,
                        t,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.start_naming(Naming::NewFolder(q2.clone()), window, cx)
                        }),
                    ));
            }
            buttons = buttons.child(icon_button(
                ("db-script-rename", id),
                Icon::Rename,
                if e.dir {
                    "Rename this folder"
                } else {
                    "Rename this script"
                },
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.start_naming(Naming::Rename(p1.clone(), dir_), window, cx)
                }),
            ));
            buttons = if armed {
                buttons.child(word_button(
                    ("db-script-delete-sure", id),
                    None,
                    "Delete",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.delete_script(p2.clone(), cx)
                    }),
                ))
            } else {
                buttons.child(icon_button(
                    ("db-script-delete", id),
                    Icon::Trash,
                    if e.dir {
                        "Delete this folder (only when it's empty)"
                    } else {
                        "Delete this script (a backup is kept)"
                    },
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.delete_script(p2.clone(), cx)
                    }),
                ))
            };
            rows.push(
                tree_row(
                    ("db-script", id),
                    depth,
                    open,
                    if e.dir { Icon::Folder } else { Icon::FileText },
                    if e.dir { t.accent } else { t.muted },
                    label,
                    t,
                )
                .group(group)
                .relative()
                .when(shown, |d| d.bg(t.selected))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.script_deleting = None;
                    if dir_ {
                        this.toggle_script_dir(p3.clone(), cx)
                    } else {
                        this.open_script(p4.clone(), cx)
                    }
                }))
                .child(buttons)
                .into_any_element(),
            );
            if open == Some(true) {
                self.script_dir_rows(&e.path, depth + 1, n, rows, cx);
            }
        }
    }
}

/// `path` is `dir` or inside it.
fn within(path: &str, dir: &str) -> bool {
    path == dir || path.starts_with(&format!("{}/", dir.trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    #[test]
    fn inside_a_folder_is_by_whole_names() {
        assert!(super::within("/a/b/c.sql", "/a/b"));
        assert!(super::within("/a/b", "/a/b"));
        assert!(!super::within("/a/bc.sql", "/a/b"));
    }
}
