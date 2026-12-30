//! The connection's folder of SQL scripts, in the tree after its tables: folders and `.sql` files
//! to open, make, rename and delete (ferry-core's `db::script`, every change through `Device`). A
//! script opens in the Editor, in a tab of its own beside Rows, where Run runs it (or the part
//! selected) and ⌘S saves it.

use super::tree::{TreeRow, note_row, tree_row};
use super::*;
use crate::editor::{Chosen, Pieces, Runs};
use crate::file_editor::{FileEditor, FileEvent};
use crate::widgets::{menu_box, menu_item, separator};
use ferry_core::db::script;
use ferry_core::device::{Entry, basename, dirname};
use gpui::Focusable;

/// A name being typed in the tree.
pub(super) enum Naming {
    /// A new script, or a new folder, in this folder.
    NewScript(String),
    NewFolder(String),
    /// A new name for this script (false) or folder (true).
    Rename(String, bool),
}

/// The scripts tree's menu, where it was asked for: on their folder (None), or on an item (its
/// path, and whether it's a folder).
pub(super) type ScriptMenu = (gpui::Point<gpui::Pixels>, Option<(String, bool)>);

/// What one of that menu's items does.
type MenuAction = Box<dyn Fn(&mut DbView, &mut Window, &mut Context<DbView>)>;

/// The script open in the view's Script tab.
pub(super) struct Script {
    pub path: String,
    pub ed: Entity<FileEditor>,
    pub _sub: Subscription,
}

impl DbView {
    /// Lists folder `dir` of the scripts (again).
    pub(super) fn list_scripts(&mut self, dir: String, cx: &mut Context<Self>) {
        self.read_scripts(dir, false, cx);
    }

    /// Lists folder `dir`; with `down`, the folders joined with it too, which open.
    fn read_scripts(&mut self, dir: String, down: bool, cx: &mut Context<Self>) {
        let mac = self.mac.clone();
        cx.spawn(async move |this, cx| {
            let d = dir.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let read = |p: &str| script::list(&mac, p);
                    if down {
                        crate::folder::read_down(&d, read)
                    } else {
                        read(&d).map(|es| vec![(d, es)])
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match got {
                    Ok(read) => {
                        let open = this.scripts_open.contains(&dir);
                        for (d, es) in read {
                            // Not when `dir` was closed meanwhile.
                            if open && d != dir {
                                this.scripts_open.insert(d.clone());
                            }
                            this.script_items.insert(d, Ok(es));
                        }
                    }
                    Err(e) => {
                        this.script_items.insert(dir, Err(e));
                    }
                }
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
            self.read_scripts(dir, true, cx);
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
            f.set_in_row();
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
        window.focus(&field.focus_handle(cx), cx);
        self.naming = Some((naming, field, sub));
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
        if let Naming::Rename(path, _) = &naming
            && let Some(s) = self.script.as_ref().filter(|s| within(&s.path, path))
            && s.ed.read(cx).is_dirty(cx)
        {
            self.note = Some((format!("Save or close {} first.", basename(&s.path)), true));
            cx.notify();
            return;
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

    /// Deletes a script (backed up) or an empty folder, once asked in the ask dialog.
    fn delete_script(&mut self, path: String, dir: bool, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let name = basename(&path).to_string();
        crate::ask::Ask::new(
            format!("Delete “{name}”?"),
            if dir {
                "The folder is deleted only when it's empty."
            } else {
                "A backup of the script is kept."
            },
            "Delete",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.delete_script_now(path.clone(), cx));
            },
        )
        .icon(Icon::Trash)
        .show(cx);
    }

    fn delete_script_now(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(s) = self.script.as_ref().filter(|s| within(&s.path, &path)) {
            if s.ed.read(cx).is_dirty(cx) {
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

    /// Opens a script picked in the tree, and has the database's pane brought forward: the tree
    /// may be the sidebar's, with another tab in front.
    fn open_script_shown(&mut self, path: String, cx: &mut Context<Self>) {
        self.open_script(path, cx);
        cx.emit(DbEvent::Reveal);
    }

    /// Opens a script in the Script tab, in place of the one there (which must be saved).
    pub(super) fn open_script(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(s) = &self.script {
            if s.path == path {
                self.set_tab(Tab::Script, cx);
                return;
            }
            if s.ed.read(cx).is_dirty(cx) {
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
                .spawn(async move { FileEditor::read(&m, &p) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match got {
                    Ok((text, version)) => {
                        let ed = cx.new(|cx| FileEditor::new(mac, path.clone(), text, version, cx));
                        this.offer_statements(&ed, cx);
                        let sub = cx.subscribe(&ed, |this, _, ev: &FileEvent, cx| match ev {
                            FileEvent::Closed => this.close_script(cx),
                            FileEvent::Saved => this.relist_scripts(cx),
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
            .is_some_and(|s| s.ed.read(cx).is_dirty(cx))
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

    /// Runs a statement of script `text`, or all of it, asking first as any SQL run here does.
    fn statement_runner(
        text: &Entity<crate::editor::Editor>,
        cx: &mut Context<Self>,
    ) -> crate::editor::Run {
        let me = cx.entity().downgrade();
        let from = text.downgrade();
        std::rc::Rc::new(move |chosen: Chosen, cx| {
            let Ok(sql) = from.read_with(cx, |ed, _| {
                let all = ed.all_text();
                chosen.map_or(all.trim().to_string(), |r| all[r].to_string())
            }) else {
                return;
            };
            let _ = me.update(cx, |this, cx| this.run_sql(sql, false, cx));
        })
    }

    /// Makes script `ed` this connection's: laid out in its dialect, with a button in the gutter
    /// beside each statement, which runs that one alone.
    pub(super) fn offer_statements(&mut self, ed: &Entity<FileEditor>, cx: &mut Context<Self>) {
        let text = ed.read(cx).text.clone();
        let driver = self.driver.clone();
        let runs = Runs {
            noun: "statement",
            tip: "Run this statement",
            find: std::sync::Arc::new({
                let driver = driver.clone();
                move |text: &str| {
                    let at = script::statements(text, &driver);
                    Ok(at.into_iter().map(|r| (r.start, r)).collect())
                }
            }),
            run: Self::statement_runner(&text, cx),
        };
        text.update(cx, |e, cx| {
            e.driver = Some(driver);
            e.set_runs(Some(runs), cx);
        });
    }

    /// Runs the part of the open script selected, or its one statement; of several, the one at
    /// the cursor is marked first, to be run or another chosen.
    pub(super) fn run_script(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.script else {
            return;
        };
        let text = s.ed.read(cx).text.clone();
        if text.update(cx, |ed, cx| ed.run_chosen(cx)) {
            return;
        }
        if text.read(cx).selected_range().is_empty() {
            let at = script::statements(&text.read(cx).all_text(), &self.driver);
            if at.len() > 1 {
                let pieces = Pieces {
                    at,
                    noun: "statement",
                    all: script::runs_several(&self.driver).then_some(false),
                    run: Self::statement_runner(&text, cx),
                };
                text.update(cx, |ed, cx| ed.choose(pieces, cx));
                // Its keys are the editor's, and Run may have been clicked.
                self.focus_script = true;
                cx.notify();
                return;
            }
        }
        let sql = text.read(cx).run_text().trim().to_string();
        if sql.is_empty() {
            self.note = Some(("The script is empty.".into(), true));
            cx.notify();
            return;
        }
        self.run_sql(sql, false, cx);
    }

    /// Format: lays out the selected SQL, or all of the script, a clause a line, in the
    /// connection's dialect (the editor's `driver`). One undo step.
    pub(super) fn format_script(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.script else {
            return;
        };
        let text = s.ed.read(cx).text.clone();
        text.update(cx, |ed, cx| ed.format(cx));
        self.focus_script = true;
        cx.notify();
    }

    /// The scripts' rows in the tree, `base` deep: their folder (open at first), with its
    /// buttons on its hover, then its folders and scripts.
    pub(super) fn scripts_rows(&self, base: usize, cx: &mut Context<Self>) -> Vec<TreeRow> {
        let t = theme(cx);
        let open = !self.closed.contains("scripts");
        let root = self.sql_dir.clone();
        let (r1, r2) = (root.clone(), root.clone());
        let mut rows = vec![(
            base,
            tree_row(
                "db-scripts",
                base,
                Some(open),
                Icon::Folder,
                t.accent,
                "SQL scripts",
                t,
            )
            .text_color(t.muted)
            .group("db-scripts")
            .relative()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_branch("scripts".into(), cx)))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.script_menu = Some((ev.position, None));
                    cx.notify();
                }),
            )
            .child(crate::widgets::hover_over(
                "db-scripts",
                t.side,
                Some(t.hover),
                div()
                    .flex()
                    .flex_row()
                    .items_center()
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
            ))
            .into_any_element(),
        )];
        if open {
            let mut n = 0;
            self.script_dir_rows(&root, base + 1, &mut n, &mut rows, cx);
        }
        rows
    }

    /// The scripts tree's menu, when it's open, for the Developer view to draw beside its list
    /// (not in it, which scrolls).
    pub fn side_menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.script_menu_view(cx).map(IntoElement::into_any_element)
    }

    /// The scripts tree's menu (a right-click): on their folder, what its buttons do and
    /// changing the folder; on an item, what its buttons do.
    fn script_menu_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, on) = self.script_menu.clone()?;
        let t = theme(cx);
        let item = |id: &'static str,
                    i: Icon,
                    label: SharedString,
                    f: MenuAction,
                    cx: &mut Context<Self>| {
            menu_item(
                id,
                i,
                label,
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.script_menu = None;
                    f(this, window, cx);
                    cx.notify();
                }),
            )
        };
        let (dir, path) = match &on {
            None => (Some(self.sql_dir.clone()), self.sql_dir.clone()),
            Some((p, true)) => (Some(p.clone()), p.clone()),
            Some((p, false)) => (None, p.clone()),
        };
        let mut m = menu_box(t)
            .id("db-script-menu")
            .role(gpui::Role::Menu)
            .occlude();
        if let Some((p, false)) = &on {
            let p = p.clone();
            m = m.child(item(
                "db-script-m-open",
                Icon::FileText,
                "Open".into(),
                Box::new(move |this, _, cx| this.open_script_shown(p.clone(), cx)),
                cx,
            ));
        }
        if let Some(d) = dir {
            let (d1, d2) = (d.clone(), d);
            let inside = on.is_some();
            m = m
                .child(item(
                    "db-script-m-new",
                    Icon::FilePlus,
                    if inside {
                        "New SQL script in this folder"
                    } else {
                        "New SQL script"
                    }
                    .into(),
                    Box::new(move |this, window, cx| {
                        this.start_naming(Naming::NewScript(d1.clone()), window, cx)
                    }),
                    cx,
                ))
                .child(item(
                    "db-script-m-folder",
                    Icon::FolderPlus,
                    if inside {
                        "New folder in this folder"
                    } else {
                        "New folder"
                    }
                    .into(),
                    Box::new(move |this, window, cx| {
                        this.start_naming(Naming::NewFolder(d2.clone()), window, cx)
                    }),
                    cx,
                ));
        }
        m = m.child(item(
            "db-script-m-reveal",
            Icon::OpenOut,
            "Show in Ferry".into(),
            Box::new(move |_, _, cx| cx.emit(super::DbEvent::Show(path.clone()))),
            cx,
        ));
        m = m.child(separator(t));
        match &on {
            None => {
                m = m
                    .child(item(
                        "db-script-m-move",
                        Icon::Folder,
                        "Change the folder…".into(),
                        Box::new(|this, _, cx| this.choose_sql_dir(cx)),
                        cx,
                    ))
                    .child(item(
                        "db-script-m-relist",
                        Icon::Refresh,
                        "List the scripts again".into(),
                        Box::new(|this, _, cx| this.relist_scripts(cx)),
                        cx,
                    ));
            }
            Some((p, is_dir)) => {
                let (p1, is_dir) = (p.clone(), *is_dir);
                m = m.child(item(
                    "db-script-m-rename",
                    Icon::Rename,
                    "Rename".into(),
                    Box::new(move |this, window, cx| {
                        this.start_naming(Naming::Rename(p1.clone(), is_dir), window, cx)
                    }),
                    cx,
                ));
            }
        }
        if let Some((p, is_dir)) = &on {
            let (p, is_dir) = (p.clone(), *is_dir);
            m = m
                .child(separator(t))
                .child(crate::widgets::danger_menu_item(
                    "db-script-m-delete",
                    Icon::Trash,
                    if is_dir {
                        "Delete the folder…"
                    } else {
                        "Delete the script…"
                    },
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.script_menu = None;
                        this.delete_script(p.clone(), is_dir, cx);
                        cx.notify();
                    }),
                ));
        }
        let m = m.on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.script_menu = None;
            cx.notify();
        }));
        Some(
            gpui::deferred(gpui::anchored().position(at).snap_to_window().child(m))
                .with_priority(1),
        )
    }

    /// Asks for another folder for the scripts, and lists that one in the tree.
    fn choose_sql_dir(&mut self, cx: &mut Context<Self>) {
        let picked = crate::browse::paths(
            cx,
            gpui::PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Use".into()),
            },
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(got))) = picked.await else {
                return;
            };
            let Some(dir) = got.first().map(|p| ferry_core::platform::app_path(p)) else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.set_sql_dir(dir, cx));
        })
        .detach();
    }

    /// Lists the scripts in folder `dir` from now on, for the kept connection to keep too.
    fn set_sql_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        if dir == self.sql_dir {
            return;
        }
        self.sql_dir = dir.clone();
        self.script_items.clear();
        self.scripts_open = HashSet::from([dir.clone()]);
        self.naming = None;
        self.closed.remove("scripts");
        self.note = Some((
            format!(
                "The SQL scripts are in {} now.",
                ferry_core::platform::shown(&dir)
            ),
            false,
        ));
        self.relist_scripts(cx);
        cx.emit(DbEvent::SqlDir(dir));
        cx.notify();
    }

    /// The item whose row shows `e`: while that's an open folder with only a folder in it, that;
    /// and the folders passed on the way. A folder something new is being named in keeps its row.
    fn join_scripts<'a>(&'a self, mut e: &'a Entry) -> (&'a Entry, Vec<Entry>) {
        let mut over = vec![];
        while self.scripts_open.contains(&e.path)
            && !matches!(
                &self.naming,
                Some((Naming::NewScript(d) | Naming::NewFolder(d), ..)) if *d == e.path
            )
            && let Some(Ok(items)) = self.script_items.get(&e.path)
            && let Some(one) = crate::folder::only(items)
        {
            over.push(e.clone());
            e = one;
        }
        (e, over)
    }

    /// The rows of scripts folder `dir`, at `depth`, and of its folders that are open.
    fn script_dir_rows(
        &self,
        dir: &str,
        depth: usize,
        n: &mut usize,
        rows: &mut Vec<TreeRow>,
        cx: &mut Context<Self>,
    ) {
        let t = theme(cx);
        // A name being typed for something new here comes first.
        if let Some((Naming::NewScript(d) | Naming::NewFolder(d), field, _)) = &self.naming
            && d == dir
        {
            let i = match &self.naming {
                Some((Naming::NewFolder(_), ..)) => Icon::Folder,
                _ => Icon::FileText,
            };
            rows.push((
                depth,
                tree_row("db-naming", depth, None, i, t.accent, field.clone(), t)
                    .bg(t.selected)
                    .into_any_element(),
            ));
        }
        let items: &[Entry] = match self.script_items.get(dir) {
            None => {
                rows.push((depth, note_row("Reading…", depth, t)));
                return;
            }
            Some(Err(e)) => {
                rows.push((depth, note_row(e.clone(), depth, t)));
                return;
            }
            Some(Ok(items)) => items,
        };
        let naming_here = matches!(
            &self.naming,
            Some((Naming::NewScript(d) | Naming::NewFolder(d), ..)) if d == dir
        );
        if items.is_empty() && !naming_here {
            let none = if dir == self.sql_dir {
                "No scripts yet."
            } else {
                "Empty."
            };
            rows.push((depth, note_row(none, depth, t)));
        }
        for e in items {
            *n += 1;
            let id = *n;
            let (e, over) = self.join_scripts(e);
            let head = over.first().map(|o| o.path.clone());
            let path = e.path.clone();
            let renaming = match &self.naming {
                Some((Naming::Rename(p, _), f, _)) => {
                    crate::folder::around(&over, e, p).map(|around| (around, f.clone()))
                }
                _ => None,
            };
            let open = e.dir.then(|| self.scripts_open.contains(&e.path));
            // Once it's open, the row closes the folders joined with it too.
            let closes = head.filter(|_| open == Some(true));
            let shown = self.script.as_ref().is_some_and(|s| s.path == e.path);
            let group: SharedString = format!("db-script-row-{id}").into();
            let label: gpui::AnyElement = match renaming {
                Some((around, f)) => {
                    crate::text_field::in_row_between(around, f).into_any_element()
                }
                None if over.is_empty() => e.name.clone().into_any_element(),
                None => {
                    let whole = crate::folder::over_names(&over) + &e.name;
                    let me = cx.entity().downgrade();
                    let names = over.iter().map(|o| o.name.clone()).collect();
                    let name = div().flex_1().min_w_0().truncate().child(whole);
                    crate::widgets::joined_name(name, names, None, t, move |k, ev, _, cx| {
                        let folder = (over[k].path.clone(), true);
                        let _ = me.update(cx, |this, cx| {
                            this.script_menu = Some((ev.position, Some(folder)));
                            cx.notify();
                        });
                    })
                    .into_any_element()
                }
            };
            let (p1, p2, p3, p4) = (path.clone(), path.clone(), path.clone(), path.clone());
            let p3 = closes.unwrap_or(p3);
            let dir_ = e.dir;
            // Over the row's right end, on its hover, so they take no room from the name.
            let mut buttons = div().flex().flex_row().items_center();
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
            buttons = buttons.child(crate::widgets::danger_icon_button(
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
                    this.delete_script(p2.clone(), dir_, cx)
                }),
            ));
            rows.push((
                depth,
                tree_row(
                    ("db-script", id),
                    depth,
                    open,
                    if e.dir { Icon::Folder } else { Icon::FileText },
                    if e.dir { t.accent } else { t.muted },
                    label,
                    t,
                )
                .group(group.clone())
                .relative()
                .when(shown, |d| d.bg(t.selected))
                .on_mouse_down(gpui::MouseButton::Right, {
                    let p = path.clone();
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.script_menu = Some((ev.position, Some((p.clone(), dir_))));
                        cx.notify();
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if dir_ {
                        this.toggle_script_dir(p3.clone(), cx)
                    } else {
                        this.open_script_shown(p4.clone(), cx)
                    }
                }))
                .child(crate::widgets::hover_over(
                    group.clone(),
                    t.side,
                    Some(t.hover),
                    buttons,
                ))
                .into_any_element(),
            ));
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
