//! SQL scripts (docs/DB_BROWSER_PLAN.md, "SQL scripts"): `.sql` files in a folder on the
//! computer that a connection is given (`DbConn::sql_dir`; connections may share one), listed in
//! the sidebar under the connection and opened in query tabs that save back to them. Every change
//! to them is a file command, so it goes through `Device`, with its version checks and backups.

use super::*;
use crate::api::{Entry, TextFile, WriteResult};

/// The scripts are files on the computer.
const MAC: &str = "mac";

/// The script a query tab is saved in.
#[derive(Clone, PartialEq)]
pub(super) struct ScriptFile {
    pub path: String,
    /// The file's version when it was read or saved, so a save doesn't overwrite changes made
    /// elsewhere.
    pub version: String,
    /// Its text then, so the tab can tell it has changes not saved.
    pub saved: String,
}

/// A name being typed in the scripts' tree.
#[derive(Clone, PartialEq)]
enum Ask {
    /// A new script, or a folder, in `dir`.
    New {
        dir: String,
        folder: bool,
    },
    Rename {
        path: String,
    },
}

/// `name` as a script's file name: `.sql` added when it has no extension.
fn script_name(name: &str) -> String {
    if name.contains('.') {
        name.to_string()
    } else {
        format!("{name}.sql")
    }
}

/// Whether `path` is `at`, or inside the folder `at`.
fn within(path: &str, at: &str) -> bool {
    path == at || path.starts_with(&format!("{}/", at.trim_end_matches('/')))
}

/// What a typed name can't be, or None.
fn bad_name(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("Type a name.")
    } else if name.contains('/') || name.contains('\\') {
        Some("Type a name without / or \\.")
    } else {
        None
    }
}

impl Db {
    /// The connection's scripts folder: the one it has, or else a new one in the app's data,
    /// named after it, which it's then given.
    async fn sql_dir(self, conn: u32) -> Result<String, String> {
        let c = self.conn(conn).ok_or("The connection was removed.")?;
        if !c.sql_dir.is_empty() {
            return Ok(c.sql_dir);
        }
        let dir = call::<String>("db_sql_dir", json!({ "name": c.title })).await?;
        self.conns.update(|cs| {
            if let Some(c) = cs.iter_mut().find(|c| c.key == conn) {
                c.sql_dir = dir.clone();
            }
        });
        self.save();
        Ok(dir)
    }

    /// A script's tab's title: the file's name and the connection's.
    fn script_title(self, conn: u32, path: &str) -> String {
        match self.conn(conn) {
            Some(c) => format!("{} · {}", base(path), c.title),
            None => base(path),
        }
    }

    /// The query tabs, with their tab's id, connection and title, whose script is `path` or is
    /// inside the folder `path`.
    fn script_tabs(self, path: &str) -> Vec<(Tab, QueryTab)> {
        self.tabs.with_untracked(|ts| {
            ts.iter()
                .filter_map(|t| match t.what {
                    What::Query(q)
                        if q.file.with_untracked(|f| {
                            f.as_ref().is_some_and(|f| within(&f.path, path))
                        }) =>
                    {
                        Some((*t, q))
                    }
                    _ => None,
                })
                .collect()
        })
    }

    /// Shows script `path` in a tab on `conn`, reading it into a new tab, connecting first, when
    /// the connection has none open on it.
    fn open_script(self, ctx: Ctx, conn: u32, path: String) {
        let there = move |path: &str| {
            self.script_tabs(path)
                .into_iter()
                .find(|(t, q)| {
                    t.conn == conn
                        && q.file
                            .with_untracked(|f| f.as_ref().is_some_and(|f| f.path == path))
                })
                .map(|(t, _)| t.id)
        };
        if let Some(id) = there(&path) {
            self.shown.set(Some(id));
            return;
        }
        spawn_local(async move {
            // Why it can't connect is shown by the connection in the sidebar.
            if self.open_session(conn).await.is_err() {
                return;
            }
            let got = call::<TextFile>("read_text", json!({ "src": MAC, "path": path })).await;
            match got {
                Ok(f) => {
                    // Opened meanwhile, by a second click.
                    if let Some(id) = there(&path) {
                        self.shown.set(Some(id));
                        return;
                    }
                    let title = self.script_title(conn, &path);
                    let file = ScriptFile {
                        path,
                        version: f.version,
                        saved: f.text.clone(),
                    };
                    self.add_tab(conn, title, move || {
                        What::Query(QueryTab::new(f.text, Some(file)))
                    });
                }
                Err(e) => ctx.status.set((e, "error")),
            }
        });
    }

    /// Saves query tab `q` to its script; one not saved asks for a name (Save as…).
    pub(super) fn save_script(self, ctx: Ctx, q: QueryTab) {
        let Some(f) = q.file.get_untracked() else {
            q.naming.set(true);
            return;
        };
        let text = q.text.get_untracked();
        spawn_local(async move {
            let got = call::<WriteResult>(
                "write_text",
                json!({
                    "src": MAC,
                    "path": f.path,
                    "text": text,
                    "base_version": f.version,
                    "create": false,
                }),
            )
            .await;
            match got {
                Ok(w) => {
                    let file = ScriptFile {
                        path: f.path.clone(),
                        version: w.version,
                        saved: text,
                    };
                    let _ = q.file.try_set(Some(file.clone()));
                    let _ = q.stale.try_set(false);
                    self.saved_elsewhere(q, file);
                    ctx.status.set((format!("Saved {}", base(&f.path)), ""));
                }
                Err(e) => {
                    // Changed since it was read (by another tab, or another app): Reload, or
                    // Save as… to keep both.
                    if e.contains("changed") {
                        let _ = q.stale.try_set(true);
                    }
                    ctx.status.set((e, "error"));
                }
            }
        });
    }

    /// The other tabs on script `file` (on other connections) show what `q` saved, unless they
    /// have changes of their own, which then save only after Reload or as another script.
    fn saved_elsewhere(self, q: QueryTab, file: ScriptFile) {
        for (_, o) in self.script_tabs(&file.path) {
            let same = o
                .file
                .with_untracked(|f| f.as_ref().is_some_and(|f| f.path == file.path));
            if o.text == q.text || !same || o.dirty_untracked() {
                continue;
            }
            o.text.set(file.saved.clone());
            o.file.set(Some(file.clone()));
            o.stale.set(false);
        }
    }

    /// Saves query tab `q` as a new script called `name` in the connection's scripts folder, which
    /// is made when it has none. The tab is then that script's, and `title` names it.
    pub(super) fn save_script_as(
        self,
        ctx: Ctx,
        conn: u32,
        q: QueryTab,
        title: RwSignal<String>,
        name: String,
    ) {
        let name = name.trim().to_string();
        if let Some(why) = bad_name(&name) {
            ctx.status.set((why.into(), "error"));
            return;
        }
        let text = q.text.get_untracked();
        spawn_local(async move {
            let dir = match self.sql_dir(conn).await {
                Ok(d) => d,
                Err(e) => return ctx.status.set((e, "error")),
            };
            let path = join(&dir, &script_name(&name));
            let got = call::<WriteResult>(
                "write_text",
                json!({
                    "src": MAC,
                    "path": path,
                    "text": text,
                    "base_version": null,
                    "create": true,
                }),
            )
            .await;
            match got {
                Ok(w) => {
                    let _ = q.file.try_set(Some(ScriptFile {
                        path: path.clone(),
                        version: w.version,
                        saved: text,
                    }));
                    let _ = q.stale.try_set(false);
                    let _ = q.naming.try_set(false);
                    let _ = title.try_set(self.script_title(conn, &path));
                    self.scripts_changed();
                    ctx.status.set((format!("Saved {}", base(&path)), ""));
                }
                Err(e) => ctx.status.set((e, "error")),
            }
        });
    }

    /// Reads query tab `q`'s script again, dropping its changes: after a save found the file
    /// changed since.
    pub(super) fn reload_script(self, ctx: Ctx, q: QueryTab) {
        let Some(f) = q.file.get_untracked() else {
            return;
        };
        spawn_local(async move {
            match call::<TextFile>("read_text", json!({ "src": MAC, "path": f.path })).await {
                Ok(t) => {
                    let _ = q.text.try_set(t.text.clone());
                    let _ = q.file.try_set(Some(ScriptFile {
                        path: f.path,
                        version: t.version,
                        saved: t.text,
                    }));
                    let _ = q.stale.try_set(false);
                }
                Err(e) => ctx.status.set((e, "error")),
            }
        });
    }

    /// The scripts' trees list their folders again.
    fn scripts_changed(self) {
        self.scripts_gen.update(|n| *n += 1);
    }
}

/// The connection's SQL scripts, under it in the sidebar: a folder that folds open, with buttons
/// for a new script or folder, showing it in the files, and listing it again.
#[component]
pub(super) fn ScriptsNode(conn: u32) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let db = ctx.db;
    let dir = Memo::new(move |_| {
        db.conns.with(|cs| {
            cs.iter()
                .find(|c| c.key == conn)
                .map(|c| c.sql_dir.clone())
                .unwrap_or_default()
        })
    });
    let open = RwSignal::new(false);
    let ask = RwSignal::new(None::<Ask>);
    let shared = Memo::new(move |_| {
        let d = dir.get();
        db.conns.with(|cs| {
            cs.iter()
                .filter(|c| c.key != conn && !d.is_empty() && c.sql_dir == d)
                .map(|c| c.title.clone())
                .collect::<Vec<_>>()
        })
    });
    let tip = move || {
        let d = dir.get();
        if d.is_empty() {
            return "No scripts folder yet: + makes one".to_string();
        }
        let with = shared.get();
        if with.is_empty() {
            d
        } else {
            format!("{d}, shared with {}", with.join(", "))
        }
    };
    // Something new: the folder is made first when there's none, and shown open.
    let new = move |folder: bool| {
        spawn_local(async move {
            match db.sql_dir(conn).await {
                Ok(d) => {
                    open.set(true);
                    ask.set(Some(Ask::New { dir: d, folder }));
                }
                Err(e) => ctx.status.set((e, "error")),
            }
        });
    };
    let show = move |_| {
        let d = dir.get_untracked();
        if d.is_empty() {
            return;
        }
        ctx.view.set(View::Files);
        ctx.navigate_select(ctx.act(), Src::Mac, d, None);
    };
    let toggle = move |_| open.update(|o| *o = !*o);
    view! {
        <div class="tree-row db-scripts" style="--depth: 1">
            <button
                class="twisty"
                title=move || if open.get() { "Hide the scripts" } else { "Show the scripts" }
                aria-label="Show or hide the scripts"
                aria-expanded=move || open.get().to_string()
                on:click=toggle
            >
                {chev(open.into())}
            </button>
            <button class="item" title=tip on:click=toggle>
                {ico(Icon::Folder)}
                <span>"SQL scripts"</span>
            </button>
            <button
                class="row-btn"
                title="New script"
                aria-label="New script"
                on:click=move |_| new(false)
            >
                {ico(Icon::Plus)}
            </button>
            <button
                class="row-btn"
                title="New folder of scripts"
                aria-label="New folder"
                on:click=move |_| new(true)
            >
                {ico(Icon::FolderPlus)}
            </button>
            {move || {
                (!dir.get().is_empty())
                    .then(|| {
                        view! {
                            <button
                                class="row-btn"
                                title="Show the folder in the files"
                                aria-label="Show in the files"
                                on:click=show
                            >
                                {ico(Icon::Up)}
                            </button>
                            <button
                                class="row-btn"
                                title="List the scripts again"
                                aria-label="Refresh"
                                on:click=move |_| db.scripts_changed()
                            >
                                {ico(Icon::Refresh)}
                            </button>
                        }
                    })
            }}
        </div>
        {move || {
            let d = dir.get();
            (open.get())
                .then(|| {
                    if d.is_empty() {
                        view! {
                            <div class="tree-row" style="--depth: 2">
                                <span class="twisty none"></span>
                                <span class="item off">"No scripts yet"</span>
                            </div>
                        }
                            .into_any()
                    } else {
                        view! { <ScriptDir conn dir=d ask depth=2 /> }.into_any()
                    }
                })
        }}
    }
}

/// One folder of scripts, listed when it's shown: its folders, then its `.sql` files.
#[component]
fn ScriptDir(conn: u32, dir: String, ask: RwSignal<Option<Ask>>, depth: usize) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let db = ctx.db;
    let entries = RwSignal::new(None::<Result<Vec<Entry>, String>>);
    let dir = StoredValue::new(dir);
    Effect::new(move |_| {
        db.scripts_gen.track();
        let path = dir.get_value();
        spawn_local(async move {
            let got = call::<Vec<Entry>>(
                "list",
                json!({ "src": MAC, "path": path, "current": false }),
            )
            .await
            .map(|es| {
                let mut es: Vec<Entry> = es
                    .into_iter()
                    .filter(|e| !e.hidden && !e.name.starts_with('.'))
                    .filter(|e| e.dir || ext(&e.name) == "sql")
                    .collect();
                es.sort_by_key(|e| (!e.dir, e.name.to_lowercase()));
                es
            });
            let _ = entries.try_set(Some(got));
        });
    });
    let asking = move || {
        ask.with(|a| match a {
            Some(Ask::New { dir: d, folder }) if dir.with_value(|x| x == d) => Some(*folder),
            _ => None,
        })
    };
    let note = move |text: &'static str| {
        view! {
            <div class="tree-row" style=format!("--depth: {depth}")>
                <span class="twisty none"></span>
                <span class="item off">{text}</span>
            </div>
        }
        .into_any()
    };
    view! {
        {move || {
            asking()
                .map(|folder| {
                    let done = Callback::new(move |name: Option<String>| {
                        ask.set(None);
                        if let Some(name) = name {
                            create(ctx, conn, dir.get_value(), name, folder);
                        }
                    });
                    view! {
                        <div class="tree-row" style=format!("--depth: {depth}")>
                            <span class="twisty none"></span>
                            {ico(if folder { Icon::Folder } else { Icon::FileText })}
                            <NameInput value=String::new() done />
                        </div>
                    }
                })
        }}
        {move || match entries.get() {
            None => note("Reading…"),
            Some(Err(e)) => {
                view! {
                    <p class="db-err" style=format!("--depth: {depth}")>
                        {e}
                    </p>
                }
                    .into_any()
            }
            Some(Ok(es)) if es.is_empty() && asking().is_none() => note("No scripts yet"),
            Some(Ok(es)) => {
                es.into_iter()
                    .map(|e| view! { <ScriptRow conn entry=e ask depth /> })
                    .collect_view()
                    .into_any()
            }
        }}
    }
}

/// A script, which opens in a tab on the connection, or a folder of them, which folds open.
#[component]
fn ScriptRow(conn: u32, entry: Entry, ask: RwSignal<Option<Ask>>, depth: usize) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let db = ctx.db;
    let open = RwSignal::new(false);
    let is_dir = entry.dir;
    let path = StoredValue::new(entry.path.clone());
    let name = entry.name.clone();
    let renaming = move || {
        ask.with(|a| matches!(a, Some(Ask::Rename { path: p }) if path.with_value(|x| x == p)))
    };
    let activate = move |_| {
        if is_dir {
            open.update(|o| *o = !*o);
        } else {
            db.open_script(ctx, conn, path.get_value());
        }
    };
    let delete = move |_| remove(ctx, path.get_value(), is_dir);
    let show = move |_| {
        let p = path.get_value();
        ctx.view.set(View::Files);
        ctx.navigate_select(ctx.act(), Src::Mac, parent(&p), Some(p));
    };
    let fold_tip = move || {
        if open.get() {
            "Hide what's in it"
        } else {
            "Show what's in it"
        }
    };
    let label = name.clone();
    view! {
        <div class="tree-row db-script" style=format!("--depth: {depth}")>
            <button
                class="twisty"
                class:none=!is_dir
                title=fold_tip
                aria-label=fold_tip
                aria-expanded=move || open.get().to_string()
                on:click=move |_| open.update(|o| *o = !*o)
            >
                {chev(open.into())}
            </button>
            {move || {
                if renaming() {
                    let done = Callback::new(move |new: Option<String>| {
                        ask.set(None);
                        if let Some(new) = new {
                            rename(ctx, path.get_value(), new, is_dir);
                        }
                    });
                    view! {
                        {ico(if is_dir { Icon::Folder } else { Icon::FileText })}
                        <NameInput value=label.clone() done />
                    }
                        .into_any()
                } else {
                    view! {
                        <button class="item" title=path.get_value() on:click=activate>
                            {ico(if is_dir { Icon::Folder } else { Icon::FileText })}
                            <span>{label.clone()}</span>
                        </button>
                    }
                        .into_any()
                }
            }}
            {is_dir
                .then(|| {
                    view! {
                        <button
                            class="row-btn"
                            title="New script in this folder"
                            aria-label="New script"
                            on:click=move |_| {
                                open.set(true);
                                ask.set(
                                    Some(Ask::New {
                                        dir: path.get_value(),
                                        folder: false,
                                    }),
                                );
                            }
                        >
                            {ico(Icon::Plus)}
                        </button>
                    }
                })}
            <button
                class="row-btn"
                title="Rename"
                aria-label="Rename"
                on:click=move |_| {
                    ask.set(
                        Some(Ask::Rename {
                            path: path.get_value(),
                        }),
                    )
                }
            >
                {ico(Icon::Rename)}
            </button>
            <button
                class="row-btn"
                title="Show in the files"
                aria-label="Show in the files"
                on:click=show
            >
                {ico(Icon::Up)}
            </button>
            <button
                class="row-btn"
                title="Delete (a backup is kept)"
                aria-label="Delete"
                on:click=delete
            >
                {ico(Icon::Trash)}
            </button>
        </div>
        {move || {
            (is_dir && open.get())
                .then(|| view! { <ScriptDir conn dir=path.get_value() ask depth=depth + 1 /> })
        }}
    }
}

/// A name typed in the tree: Enter keeps it, Esc drops it, and leaving the box keeps it.
#[component]
fn NameInput(value: String, done: Callback<Option<String>>) -> impl IntoView {
    let input = NodeRef::<html::Input>::new();
    let finished = StoredValue::new(false);
    let finish = move |keep: bool| {
        if finished.get_value() {
            return;
        }
        finished.set_value(true);
        let v = input.get_untracked().map(|el| el.value());
        done.run(v.filter(|_| keep));
    };
    let chosen = value.clone();
    input.on_load(move |el| {
        request_animation_frame(move || {
            let _ = el.focus();
            // The name without its extension, as the files do.
            let end = match chosen.rfind('.') {
                Some(i) if i > 0 => chosen[..i].encode_utf16().count(),
                _ => chosen.encode_utf16().count(),
            };
            let _ = el.set_selection_range(0, end as u32);
        });
    });
    view! {
        <input
            class="item rename"
            node_ref=input
            value=value
            spellcheck="false"
            autocomplete="off"
            aria-label="Name"
            on:keydown=move |ev| match ev.key().as_str() {
                "Enter" => {
                    ev.prevent_default();
                    finish(true)
                }
                "Escape" => {
                    ev.prevent_default();
                    ev.stop_propagation();
                    finish(false)
                }
                _ => {}
            }
            on:blur=move |_| finish(true)
        />
    }
}

/// Makes script or folder `name` in `dir`, and opens a new script on the connection.
fn create(ctx: Ctx, conn: u32, dir: String, name: String, folder: bool) {
    let db = ctx.db;
    let name = name.trim().to_string();
    if name.is_empty() {
        return;
    }
    if let Some(why) = bad_name(&name) {
        ctx.status.set((why.into(), "error"));
        return;
    }
    let path = if folder {
        join(&dir, &name)
    } else {
        join(&dir, &script_name(&name))
    };
    spawn_local(async move {
        let made = if folder {
            call::<()>("mkdir", json!({ "src": MAC, "path": path })).await
        } else {
            call::<WriteResult>(
                "write_text",
                json!({ "src": MAC, "path": path, "text": "", "base_version": null, "create": true }),
            )
            .await
            .map(|_| ())
        };
        match made {
            Ok(()) => {
                db.scripts_changed();
                if !folder {
                    db.open_script(ctx, conn, path);
                }
            }
            Err(e) => ctx.status.set((e, "error")),
        }
    });
}

/// Renames a script or folder; its tabs follow it.
fn rename(ctx: Ctx, path: String, name: String, folder: bool) {
    let db = ctx.db;
    let name = name.trim().to_string();
    let name = if folder { name } else { script_name(&name) };
    if name == base(&path) || name.is_empty() {
        return;
    }
    if let Some(why) = bad_name(&name) {
        ctx.status.set((why.into(), "error"));
        return;
    }
    spawn_local(async move {
        let got = call::<String>("rename", json!({ "src": MAC, "path": path, "name": name })).await;
        match got {
            Ok(new) => {
                for (t, q) in db.script_tabs(&path) {
                    let moved = q.file.with_untracked(|f| {
                        f.as_ref()
                            .map(|f| format!("{new}{}", &f.path[path.len()..]))
                    });
                    if let Some(moved) = moved {
                        q.file.update(|f| {
                            if let Some(f) = f {
                                f.path = moved.clone();
                            }
                        });
                        t.title.set(db.script_title(t.conn, &moved));
                    }
                }
                db.scripts_changed();
            }
            Err(e) => ctx.status.set((e, "error")),
        }
    });
}

/// Deletes a script or folder, kept as a backup; its tabs close, unless one has changes not
/// saved, which stops it.
fn remove(ctx: Ctx, path: String, folder: bool) {
    let db = ctx.db;
    let tabs = db.script_tabs(&path);
    if tabs.iter().any(|(_, q)| q.dirty_untracked()) {
        ctx.status.set((
            format!(
                "{} is open with changes not saved. Save or close its tab first.",
                base(&path)
            ),
            "error",
        ));
        return;
    }
    spawn_local(async move {
        match call::<Option<String>>("remove", json!({ "src": MAC, "path": path })).await {
            Ok(backup) => {
                for (t, _) in tabs {
                    db.close_tab(t.id);
                }
                db.scripts_changed();
                let what = if folder { "the folder " } else { "" };
                let note = if backup.is_some() {
                    " A backup is kept: Backups puts it back."
                } else {
                    ""
                };
                ctx.status
                    .set((format!("Deleted {what}{}.{note}", base(&path)), ""));
            }
            Err(e) => ctx.status.set((e, "error")),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_named_sql() {
        assert_eq!(script_name("report"), "report.sql");
        assert_eq!(script_name("report.sql"), "report.sql");
        assert_eq!(script_name("notes.txt"), "notes.txt");
    }

    #[test]
    fn a_folder_holds_what_is_inside_it() {
        assert!(within("/a/b/c.sql", "/a/b"));
        assert!(within("/a/b", "/a/b"));
        assert!(!within("/a/bc.sql", "/a/b"));
    }
}
