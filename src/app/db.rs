//! The Databases view (docs/DB_BROWSER_PLAN.md): a sidebar of connections, each with a tree of
//! what's in it, and tabs of tables and queries. The backend is src-tauri/src/db.rs. A connection
//! is read-only until changes are allowed on it (the padlock by it); then a table's rows can be
//! changed in the grid (`grid.rs`) and saved together. SQLite files are opened from the files or
//! with +; database servers are added in a dialog (`conn.rs`).

use super::*;
use crate::api::{DbApplied, DbConnected, DbDriver, DbExported, DbNode, DbStructure};
use serde::{Deserialize, Serialize};

mod conn;
mod diagram;
mod drivers;
mod grid;
mod manage;
mod query;
mod scripts;
mod split;

use diagram::{DiagramTab, DiagramView};
pub(super) use drivers::DriverSettings;
use grid::{Grid, GridView};
use manage::ManageDialog;
use query::{QueryTab, QueryView};
use scripts::{ScriptFile, ScriptsNode};

/// The connections kept across launches.
const CONNS_KEY: &str = "ferry-files.db.conns";
/// Rows asked for at a time.
pub(super) const PAGE: usize = 500;
/// The file kinds opened as SQLite databases.
pub(super) const DB_EXTS: &[&str] = &["sqlite", "sqlite3", "db", "db3"];

/// A connection in the sidebar. Saved ones come back at the next launch; one opened from the file
/// browser is kept for the session only, unless it's pinned.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct DbConn {
    pub key: u32,
    pub driver: String,
    pub title: String,
    pub fields: HashMap<String, String>,
    /// Where a file field's file is: "mac", or a connected device's id (it's copied first).
    pub src: String,
    pub saved: bool,
    /// Its password is in the keychain, as `conn::secret_id(key)`.
    #[serde(default)]
    pub secret: bool,
    /// Ferry may change it. Never for a copy from a phone or server.
    #[serde(default)]
    pub allow_changes: bool,
    /// A server reached through an SSH tunnel: the SFTP connection's id (Settings >
    /// Connections). Empty: connected to directly.
    #[serde(default)]
    pub ssh: String,
    /// The folder of its SQL scripts, on the computer (an app path). Connections can share one.
    /// Empty: none.
    #[serde(default)]
    pub sql_dir: String,
}

/// What a database choice in the command palette does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum DbCmd {
    Connect(u32),
    /// A new query tab, connecting first if need be.
    Query(u32),
    /// Shows a tab, by its id.
    Tab(u32),
    /// The dialog that manages the connections.
    Manage,
}

/// A table or view, as the backend names it.
#[derive(Clone, PartialEq, Serialize)]
pub(super) struct TableRef {
    pub schema: String,
    pub name: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Rows,
    Structure,
}

/// A table's tab: its rows, filtered and sorted, or its structure.
#[derive(Clone, Copy)]
pub(super) struct TableTab {
    table: StoredValue<TableRef>,
    /// A view's rows can't be changed.
    view: bool,
    mode: RwSignal<Mode>,
    sort: RwSignal<Option<(String, bool)>>,
    filter: RwSignal<String>,
    grid: Grid,
    count: RwSignal<Option<Result<u64, String>>>,
    counting: RwSignal<bool>,
    structure: RwSignal<Option<Result<DbStructure, String>>>,
}

#[derive(Clone, Copy)]
enum What {
    Table(TableTab),
    Query(QueryTab),
    Diagram(DiagramTab),
}

/// A tab in the main area, on one open session.
#[derive(Clone, Copy)]
pub(super) struct Tab {
    id: u32,
    /// The connection's key, and the backend's session id.
    conn: u32,
    session: u32,
    /// A script's tab is renamed when it's saved under another name.
    title: RwSignal<String>,
    what: What,
    /// What its signals belong to: let go of when the tab closes.
    owner: StoredValue<Owner>,
}

impl PartialEq for Tab {
    fn eq(&self, other: &Tab) -> bool {
        self.id == other.id
    }
}

#[derive(Clone, Copy)]
pub(super) struct Db {
    conns: RwSignal<Vec<DbConn>>,
    /// Open sessions, by connection key.
    live: RwSignal<HashMap<u32, DbConnected>>,
    opening: RwSignal<HashSet<u32>>,
    /// Why a connection couldn't open, by key.
    errors: RwSignal<HashMap<u32, String>>,
    tabs: RwSignal<Vec<Tab>>,
    /// The tab shown, by id.
    shown: RwSignal<Option<u32>>,
    next: StoredValue<u32>,
    /// The app's owner: tabs are made in event handlers, which have none.
    owner: StoredValue<Owner>,
    /// The connection being added (key 0) or changed in the dialog.
    editing: RwSignal<Option<DbConn>>,
    /// Whether the dialog that manages the connections is shown.
    managing: RwSignal<bool>,
    /// The drivers and the fields each asks for, once read.
    drivers: RwSignal<Option<Result<Vec<DbDriver>, String>>>,
    /// Counts changes to the SQL scripts, so their trees list again.
    scripts_gen: RwSignal<u32>,
}

impl Db {
    pub(super) fn new() -> Self {
        let conns: Vec<DbConn> = stored(CONNS_KEY)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let next = conns.iter().map(|c| c.key).max().unwrap_or(0) + 1;
        Db {
            conns: RwSignal::new(conns),
            live: RwSignal::new(HashMap::new()),
            opening: RwSignal::new(HashSet::new()),
            errors: RwSignal::new(HashMap::new()),
            tabs: RwSignal::new(vec![]),
            shown: RwSignal::new(None),
            next: StoredValue::new(next),
            owner: StoredValue::new(Owner::current().unwrap_or_default()),
            editing: RwSignal::new(None),
            managing: RwSignal::new(false),
            drivers: RwSignal::new(None),
            scripts_gen: RwSignal::new(0),
        }
    }

    fn next_id(self) -> u32 {
        let n = self.next.get_value();
        self.next.set_value(n + 1);
        n
    }

    fn save(self) {
        let kept: Vec<DbConn> = self
            .conns
            .with_untracked(|cs| cs.iter().filter(|c| c.saved).cloned().collect());
        store(CONNS_KEY, &serde_json::to_string(&kept).unwrap_or_default());
    }

    fn conn(self, key: u32) -> Option<DbConn> {
        self.conns
            .with_untracked(|cs| cs.iter().find(|c| c.key == key).cloned())
    }

    /// Adds a connection to an SQLite file, or finds the one there is, and opens it.
    pub(super) fn add_sqlite(self, src: String, path: String, title: String, saved: bool) {
        let found = self.conns.with_untracked(|cs| {
            cs.iter()
                .find(|c| c.src == src && c.fields.get("path") == Some(&path))
                .map(|c| c.key)
        });
        let key = found.unwrap_or_else(|| {
            let key = self.next_id();
            self.conns.update(|cs| {
                cs.push(DbConn {
                    key,
                    driver: "sqlite".into(),
                    title,
                    fields: HashMap::from([("path".to_string(), path)]),
                    src,
                    saved,
                    secret: false,
                    allow_changes: false,
                    ssh: String::new(),
                    sql_dir: String::new(),
                })
            });
            self.save();
            key
        });
        self.connect(key);
    }

    /// Opens the connection's session, if it isn't open.
    fn connect(self, key: u32) {
        spawn_local(async move {
            let _ = self.open_session(key).await;
        });
    }

    /// Opens the connection's session, if it isn't open or opening; why not, when it can't.
    async fn open_session(self, key: u32) -> Result<(), String> {
        if self.live.with_untracked(|l| l.contains_key(&key))
            || self.opening.with_untracked(|o| o.contains(&key))
        {
            return Ok(());
        }
        let Some(c) = self.conn(key) else {
            return Ok(());
        };
        self.opening.update(|o| {
            o.insert(key);
        });
        self.errors.update(|e| {
            e.remove(&key);
        });
        let secret = c.secret.then(|| conn::secret_id(key));
        let ssh = if c.ssh.is_empty() {
            None
        } else {
            match super::servers::stored_conns()
                .into_iter()
                .find(|s| s.id == c.ssh)
            {
                Some(s) => s.ssh_args(),
                None => {
                    self.opening.update(|o| {
                        o.remove(&key);
                    });
                    let e = "Its SSH connection was removed from Settings > Connections. Choose \
                             another, or connect directly."
                        .to_string();
                    self.errors.update(|m| {
                        m.insert(key, e.clone());
                    });
                    return Err(e);
                }
            }
        };
        let got = call::<DbConnected>(
            "db_connect",
            json!({
                "driver": c.driver,
                "fields": c.fields,
                "src": c.src,
                "secret": secret,
                "allow": c.allow_changes,
                "ssh": ssh,
            }),
        )
        .await;
        self.opening.update(|o| {
            o.remove(&key);
        });
        match got {
            Ok(s) => {
                self.live.update(|l| {
                    l.insert(key, s);
                });
                Ok(())
            }
            Err(e) => {
                self.errors.update(|m| {
                    m.insert(key, e.clone());
                });
                Err(e)
            }
        }
    }

    /// Closes the connection's session and its tabs.
    fn disconnect(self, key: u32) {
        let ids: Vec<u32> = self
            .tabs
            .with_untracked(|ts| ts.iter().filter(|t| t.conn == key).map(|t| t.id).collect());
        for id in ids {
            self.close_tab(id);
        }
        if let Some(s) = self.live.try_update(|l| l.remove(&key)).flatten() {
            spawn_local(async move {
                let _ = call::<()>("db_disconnect", json!({ "id": s.id })).await;
            });
        }
    }

    /// Takes the connection out of the list.
    fn forget(self, key: u32) {
        self.disconnect(key);
        if self.conn(key).is_some_and(|c| c.secret) {
            spawn_local(async move {
                let _ = call::<()>("secret_clear", json!({ "id": conn::secret_id(key) })).await;
            });
        }
        self.conns.update(|cs| cs.retain(|c| c.key != key));
        self.errors.update(|e| {
            e.remove(&key);
        });
        self.save();
    }

    /// Whether a tab picked by `which` holds changes not saved, which closing it would lose: a
    /// table's staged rows, or a script's text.
    fn unsaved(self, which: impl Fn(&Tab) -> bool) -> bool {
        self.tabs.with_untracked(|ts| {
            ts.iter().any(|t| {
                which(t)
                    && match t.what {
                        What::Table(tt) => !tt.grid.staged.with_untracked(|s| s.is_empty()),
                        What::Query(q) => q.dirty_untracked(),
                        What::Diagram(_) => false,
                    }
            })
        })
    }

    /// As `unsaved`, and if a tab does hold changes, `status` says so.
    fn holds_changes(
        self,
        which: impl Fn(&Tab) -> bool,
        status: RwSignal<(String, &'static str)>,
    ) -> bool {
        let held = self.unsaved(which);
        if held {
            status.set((UNSAVED.into(), "error"));
        }
        held
    }

    /// Closes tab `id`, unless it holds changes not saved.
    fn close_kept(self, id: u32, status: RwSignal<(String, &'static str)>) {
        if !self.holds_changes(|t| t.id == id, status) {
            self.close_tab(id)
        }
    }

    /// Allows changes on the connection, or makes it read-only again: it connects again, so its
    /// tabs close. Not while a tab has changes not saved.
    fn set_allow(self, key: u32, on: bool, status: RwSignal<(String, &'static str)>) {
        if self.holds_changes(|t| t.conn == key, status) {
            return;
        }
        self.conns.update(|cs| {
            if let Some(c) = cs.iter_mut().find(|c| c.key == key) {
                c.allow_changes = on;
            }
        });
        self.save();
        self.disconnect(key);
        self.connect(key);
    }

    fn pin(self, key: u32) {
        self.conns.update(|cs| {
            if let Some(c) = cs.iter_mut().find(|c| c.key == key) {
                c.saved = true;
            }
        });
        self.save();
    }

    fn session(self, key: u32) -> Option<u32> {
        self.live.with_untracked(|l| l.get(&key).map(|s| s.id))
    }

    fn add_tab(self, conn: u32, title: String, make: impl FnOnce() -> What) {
        let Some(session) = self.session(conn) else {
            return;
        };
        let owner = self.owner.with_value(Owner::child);
        let (what, title) = owner.with(|| (make(), RwSignal::new(title)));
        let id = self.next_id();
        self.tabs.update(|ts| {
            ts.push(Tab {
                id,
                conn,
                session,
                title,
                what,
                owner: StoredValue::new(owner),
            })
        });
        self.shown.set(Some(id));
    }

    /// Shows the table's tab, opening one for it if there's none.
    fn open_table(self, conn: u32, table: TableRef, view: bool, mode: Mode) {
        let there = self.tabs.with_untracked(|ts| {
            ts.iter().find_map(|t| match t.what {
                What::Table(tt) if t.conn == conn && tt.table.with_value(|r| *r == table) => {
                    Some((t.id, tt))
                }
                _ => None,
            })
        });
        if let Some((id, tt)) = there {
            tt.mode.set(mode);
            self.shown.set(Some(id));
            return;
        }
        let title = table.name.clone();
        self.add_tab(conn, title, move || {
            What::Table(TableTab {
                table: StoredValue::new(table),
                view,
                mode: RwSignal::new(mode),
                sort: RwSignal::new(None),
                filter: RwSignal::new(String::new()),
                grid: Grid::new(),
                count: RwSignal::new(None),
                counting: RwSignal::new(false),
                structure: RwSignal::new(None),
            })
        });
    }

    fn open_query(self, conn: u32, sql: String) {
        let n = self.tabs.with_untracked(|ts| {
            ts.iter()
                .filter(|t| t.conn == conn && matches!(t.what, What::Query(_)))
                .count()
        }) + 1;
        let title = match self.conn(conn) {
            Some(c) => format!("Query {n} · {}", c.title),
            None => format!("Query {n}"),
        };
        self.add_tab(conn, title, move || What::Query(QueryTab::new(sql, None)));
    }

    /// Shows the diagram of a schema's foreign keys, opening a tab for it if there's none.
    fn open_diagram(self, conn: u32, schema: String) {
        let there = self.tabs.with_untracked(|ts| {
            ts.iter().find_map(|t| match t.what {
                What::Diagram(d) if t.conn == conn && d.schema.with_value(|s| *s == schema) => {
                    Some(t.id)
                }
                _ => None,
            })
        });
        if let Some(id) = there {
            self.shown.set(Some(id));
            return;
        }
        let title = format!("Diagram · {schema}");
        self.add_tab(conn, title, move || What::Diagram(DiagramTab::new(schema)));
    }

    /// The command palette's database choices: each connection, and each open tab.
    pub(super) fn palette(self) -> Vec<(String, DbCmd)> {
        let live = self.live.get_untracked();
        let mut out = vec![("Manage database connections".to_string(), DbCmd::Manage)];
        for c in self.conns.get_untracked() {
            if !live.contains_key(&c.key) {
                out.push((format!("Connect to {}", c.title), DbCmd::Connect(c.key)));
            }
            out.push((format!("New query on {}", c.title), DbCmd::Query(c.key)));
        }
        out.extend(self.tabs.get_untracked().into_iter().map(|t| {
            (
                format!("Show the tab {}", t.title.get_untracked()),
                DbCmd::Tab(t.id),
            )
        }));
        out
    }

    /// Does a palette choice, in the Databases view.
    pub(super) fn run_palette(self, ctx: Ctx, cmd: DbCmd) {
        ctx.view.set(View::Databases);
        match cmd {
            DbCmd::Connect(key) => {
                // The connection's tree, or why it can't connect, is in the sidebar.
                if !ctx.side.get_untracked() {
                    ctx.set_side(true);
                }
                self.connect(key);
            }
            DbCmd::Query(key) => spawn_local(async move {
                // A failure is shown by the connection in the sidebar.
                if self.open_session(key).await.is_ok() {
                    self.open_query(key, String::new());
                } else if !ctx.side.get_untracked() {
                    ctx.set_side(true);
                }
            }),
            DbCmd::Tab(id) => self.shown.set(Some(id)),
            DbCmd::Manage => self.managing.set(true),
        }
    }

    fn close_tab(self, id: u32) {
        let Some(t) = self
            .tabs
            .with_untracked(|ts| ts.iter().find(|t| t.id == id).copied())
        else {
            return;
        };
        match t.what {
            What::Table(tt) => tt.grid.close(t.session),
            What::Query(q) => q.close(t.session),
            What::Diagram(_) => {}
        }
        let at = self
            .tabs
            .with_untracked(|ts| ts.iter().position(|x| x.id == id));
        self.tabs.update(|ts| ts.retain(|x| x.id != id));
        if self.shown.get_untracked() == Some(id) {
            let next = self.tabs.with_untracked(|ts| {
                at.and_then(|i| ts.get(i.min(ts.len().saturating_sub(1))).map(|t| t.id))
            });
            self.shown.set(next);
        }
        // After the views using its signals are gone.
        request_animation_frame(move || t.owner.with_value(Owner::cleanup));
    }
}

impl Ctx {
    /// Opens the SQLite database at `path` on `src` in the Databases view.
    pub(super) fn open_db(self, src: Src, path: String) {
        let title = match src {
            Src::Mac => base(&path),
            _ => format!("{} ({})", base(&path), self.place(src)),
        };
        self.db.add_sqlite(src.key(), path, title, false);
        self.view.set(View::Databases);
        if !self.side.get_untracked() {
            self.set_side(true);
        }
    }
}

/// What's said when closing a tab would lose changes not saved.
const UNSAVED: &str = "A tab has changes not saved: a table's rows or a script. Save or discard \
                       them first.";

/// Whether a file is opened as a database.
pub(super) fn is_db_name(name: &str) -> bool {
    DB_EXTS.contains(&ext(name).as_str())
}

/// The Databases view's sidebar: the connections, each with its tree once it's open.
#[component]
pub(super) fn DbSidebar() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let db = ctx.db;
    view! {
        <nav class="side db-side" aria-label="Databases">
            <div class="side-scroll">
                <div class="sec">
                    <h2>
                        <span class="fold">"Databases"</span>
                        <button
                            class="refresh"
                            title="Add a connection: an SQLite file or a database server"
                            aria-label="Add a connection"
                            on:click=move |_| db.add_new()
                        >
                            {ico(Icon::Plus)}
                        </button>
                        <button
                            class="refresh"
                            title="Manage connections: rename, reorder, connect, remove"
                            aria-label="Manage connections"
                            on:click=move |_| db.managing.set(true)
                        >
                            {ico(Icon::Settings)}
                        </button>
                    </h2>
                    {move || {
                        let conns = db.conns.get();
                        if conns.is_empty() {
                            return view! {
                                <p class="db-none">
                                    "No databases yet. Add an SQLite file or a database server with +, or open a database file from the files."
                                </p>
                            }
                                .into_any();
                        }
                        conns
                            .into_iter()
                            .map(|c| view! { <ConnRow conn=c /> })
                            .collect_view()
                            .into_any()
                    }}
                </div>
            </div>
        </nav>
    }
}

/// Where a connection is: its file, or user@host:port/database.
fn place(conn: &DbConn) -> String {
    let field = |k: &str| {
        conn.fields
            .get(k)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
    };
    match conn.fields.get("path") {
        Some(p) if conn.src == "mac" => p.clone(),
        Some(p) => format!("{p}, copied from {} to browse", conn.src),
        None => {
            let user = field("user").unwrap_or_default();
            let host = field("host").unwrap_or("localhost");
            let port = field("port").map(|p| format!(":{p}")).unwrap_or_default();
            let at = if user.is_empty() {
                String::new()
            } else {
                format!("{user}@")
            };
            let database = field("database")
                .map(|d| format!("/{d}"))
                .unwrap_or_default();
            format!("{at}{host}{port}{database}")
        }
    }
}

/// A connection: its name, then, when open, its tree.
#[component]
fn ConnRow(conn: DbConn) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let db = ctx.db;
    let key = conn.key;
    let open = RwSignal::new(db.live.with_untracked(|l| l.contains_key(&key)));
    let live = Memo::new(move |_| db.live.with(|l| l.get(&key).cloned()));
    // Opened elsewhere (from the file browser): unfolded.
    Effect::new(move |was: Option<bool>| {
        let now = live.with(Option::is_some);
        if now && was == Some(false) {
            open.set(true);
        }
        now
    });
    let toggle = move |_| {
        let now = !open.get_untracked();
        open.set(now);
        if now {
            db.connect(key);
        }
    };
    let tip = place(&conn);
    let editable = conn::editable(&conn);
    let saved = conn.saved;
    view! {
        <div class="tree-row db-conn" style="--depth: 0">
            <button
                class="twisty"
                title=move || if open.get() { "Hide what's in it" } else { "Show what's in it" }
                aria-label="Show or hide what's in it"
                aria-expanded=move || open.get().to_string()
                on:click=toggle
            >
                {chev(open.into())}
            </button>
            <button class="item" title=tip on:click=toggle>
                {ico(Icon::Database)}
                <span>{conn.title.clone()}</span>
            </button>
            {move || {
                db.opening.with(|o| o.contains(&key)).then(|| view! { <span class="spin"></span> })
            }}
            {move || {
                live.get()
                    .map(|s| {
                        if s.copy {
                            view! {
                                <span
                                    class="db-badge"
                                    title="Read-only: it's a copy, made to browse it, so changes to it would be lost"
                                >
                                    {ico(Icon::Lock)}
                                </span>
                            }
                                .into_any()
                        } else if s.read_only {
                            view! {
                                <button
                                    class="db-badge"
                                    title="Read-only. Click to allow changes (it connects again, closing its tabs)"
                                    aria-label="Allow changes"
                                    on:click=move |_| db.set_allow(key, true, ctx.status)
                                >
                                    {ico(Icon::Lock)}
                                </button>
                            }
                                .into_any()
                        } else {
                            view! {
                                <button
                                    class="db-badge open"
                                    title="Changes allowed. Click to make it read-only (it connects again, closing its tabs)"
                                    aria-label="Make it read-only"
                                    on:click=move |_| db.set_allow(key, false, ctx.status)
                                >
                                    {ico(Icon::Unlock)}
                                </button>
                            }
                                .into_any()
                        }
                    })
            }}
            {move || {
                live.with(Option::is_some)
                    .then(|| {
                        view! {
                            <button
                                class="row-btn"
                                title="New query"
                                aria-label="New query"
                                on:click=move |_| db.open_query(key, String::new())
                            >
                                {ico(Icon::Code)}
                            </button>
                        }
                    })
            }}
            {editable
                .then(|| {
                    view! {
                        <button
                            class="row-btn"
                            title="Change the connection"
                            aria-label="Change the connection"
                            on:click=move |_| db.edit(key)
                        >
                            {ico(Icon::Edit)}
                        </button>
                    }
                })}
            {(!saved)
                .then(|| {
                    view! {
                        <button
                            class="row-btn"
                            title="Keep in the list"
                            aria-label="Keep in the list"
                            on:click=move |_| db.pin(key)
                        >
                            {ico(Icon::Pin)}
                        </button>
                    }
                })}
            <button
                class="row-btn"
                title="Close it and take it out of the list"
                aria-label="Remove"
                on:click=move |_| {
                    if !db.holds_changes(|t| t.conn == key, ctx.status) {
                        db.forget(key)
                    }
                }
            >
                {ico(Icon::Close)}
            </button>
        </div>
        {move || {
            db.errors
                .with(|e| e.get(&key).cloned())
                .map(|e| {
                    view! {
                        <p class="db-err" style="--depth: 1">
                            {e}
                        </p>
                    }
                })
        }}
        {move || {
            (open.get() && live.with(Option::is_some))
                .then(|| view! { <Branch conn=key at=vec![] depth=1 /> })
        }}
        {move || open.get().then(|| view! { <ScriptsNode conn=key /> })}
    }
}

/// One level of a connection's tree, listed when it's shown.
#[component]
fn Branch(conn: u32, at: Vec<String>, depth: usize) -> impl IntoView {
    let db = expect_context::<Ctx>().db;
    let nodes = RwSignal::new(None::<Result<Vec<DbNode>, String>>);
    if let Some(id) = db.session(conn) {
        let at = at.clone();
        spawn_local(async move {
            let got = call::<Vec<DbNode>>("db_tree", json!({ "id": id, "at": at })).await;
            let _ = nodes.try_set(Some(got));
        });
    }
    let at = StoredValue::new(at);
    move || match nodes.get() {
        None => view! {
            <div class="tree-row" style=format!("--depth: {depth}")>
                <span class="twisty none"></span>
                <span class="item off">"Reading…"</span>
            </div>
        }
        .into_any(),
        Some(Err(e)) => view! {
            <p class="db-err" style=format!("--depth: {depth}")>
                {e}
            </p>
        }
        .into_any(),
        Some(Ok(ns)) if ns.is_empty() => view! {
            <div class="tree-row" style=format!("--depth: {depth}")>
                <span class="twisty none"></span>
                <span class="item off">"Nothing here"</span>
            </div>
        }
        .into_any(),
        Some(Ok(ns)) => ns
            .into_iter()
            .map(|n| view! { <NodeRow conn node=n at=at.get_value() depth /> })
            .collect_view()
            .into_any(),
    }
}

/// An item in the tree: a schema or a table folds open; a table or view opens in a tab.
#[component]
fn NodeRow(conn: u32, node: DbNode, at: Vec<String>, depth: usize) -> impl IntoView {
    let db = expect_context::<Ctx>().db;
    let open = RwSignal::new(false);
    // The main schema starts open, as most files have only it.
    if node.kind == "schema" && node.name == "main" && at.is_empty() {
        open.set(true);
    }
    let mut below = at.clone();
    below.push(node.name.clone());
    let below = StoredValue::new(below);
    let is_view = node.kind == "view";
    let table = (node.kind == "table" || is_view).then(|| TableRef {
        schema: at.first().cloned().unwrap_or_default(),
        name: node.name.clone(),
    });
    let table = StoredValue::new(table);
    let icon = match node.kind.as_str() {
        "table" => Some(Icon::Table),
        "view" => Some(Icon::Eye),
        _ => None,
    };
    let leaf = node.leaf;
    let schema = (node.kind == "schema" && at.is_empty()).then(|| node.name.clone());
    let fold_tip = move || {
        if open.get() {
            "Hide what's in it"
        } else {
            "Show what's in it"
        }
    };
    let activate = move |_| match table.get_value() {
        Some(t) => db.open_table(conn, t, is_view, Mode::Rows),
        None => open.update(|o| *o = !*o),
    };
    let kind_name = node.kind.clone();
    let tip = if node.detail.is_empty() {
        format!("{} ({kind_name})", node.name)
    } else {
        format!("{} ({kind_name}): {}", node.name, node.detail)
    };
    view! {
        <div class=format!("tree-row db-node {}", node.kind) style=format!("--depth: {depth}")>
            <button
                class="twisty"
                class:none=leaf
                title=fold_tip
                aria-label=fold_tip
                aria-expanded=move || open.get().to_string()
                on:click=move |_| open.update(|o| *o = !*o)
            >
                {chev(open.into())}
            </button>
            <button class="item" title=tip on:click=activate>
                {icon.map(ico)}
                <span>{node.name.clone()}</span>
                {(!node.detail.is_empty())
                    .then(|| view! { <span class="db-detail">{node.detail.clone()}</span> })}
            </button>
            {move || {
                table
                    .get_value()
                    .map(|t| {
                        view! {
                            <button
                                class="row-btn"
                                title="Structure: columns, keys and indexes"
                                aria-label="Structure"
                                on:click=move |_| {
                                    db.open_table(conn, t.clone(), is_view, Mode::Structure)
                                }
                            >
                                {ico(Icon::Info)}
                            </button>
                        }
                    })
            }}
            {schema
                .map(|s| {
                    view! {
                        <button
                            class="row-btn"
                            title="Diagram of foreign keys"
                            aria-label="Diagram of foreign keys"
                            on:click=move |_| db.open_diagram(conn, s.clone())
                        >
                            {ico(Icon::Diagram)}
                        </button>
                    }
                })}
        </div>
        {move || {
            (open.get() && !leaf)
                .then(|| view! { <Branch conn at=below.get_value() depth=depth + 1 /> })
        }}
    }
}

/// The Databases view's main area: its tabs, and the one shown.
#[component]
pub(super) fn DbMain() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let db = ctx.db;
    let shown = Memo::new(move |_| {
        let id = db.shown.get()?;
        db.tabs.with(|ts| ts.iter().find(|t| t.id == id).copied())
    });
    let shown_id = Memo::new(move |_| shown.with(|t| t.map(|t| t.id)));
    // The dialogs are here, not in the sidebar, so they open with it hidden too. The connection
    // dialog comes last, so it stands over the manager it's opened from.
    view! {
        <div class="db-main">
            {move || {
                db.tabs
                    .with(|ts| !ts.is_empty())
                    .then(|| {
                        view! {
                            <div class="tabs db-tabs" role="tablist">
                                {move || {
                                    db.tabs
                                        .get()
                                        .into_iter()
                                        .map(|t| {
                                            let id = t.id;
                                            let icon = match t.what {
                                                What::Table(_) => Icon::Table,
                                                What::Query(_) => Icon::Code,
                                                What::Diagram(_) => Icon::Diagram,
                                            };
                                            let title = t.title;
                                            let dirty = move || match t.what {
                                                What::Query(q) => q.dirty(),
                                                _ => false,
                                            };
                                            // A script's tab with changes not saved.
                                            view! {
                                                <div
                                                    class="tab"
                                                    class:shown=move || db.shown.get() == Some(id)
                                                    role="tab"
                                                    title=move || title.get()
                                                    on:click=move |_| db.shown.set(Some(id))
                                                    on:mouseup=move |ev| {
                                                        if ev.button() == 1 {
                                                            db.close_kept(id, ctx.status)
                                                        }
                                                    }
                                                >
                                                    {ico(icon)}
                                                    <span class="name">
                                                        {move || title.get()} {move || dirty().then_some(" •")}
                                                    </span>
                                                    <button
                                                        class="close"
                                                        title="Close the tab"
                                                        aria-label="Close the tab"
                                                        on:click=move |ev| {
                                                            ev.stop_propagation();
                                                            db.close_kept(id, ctx.status)
                                                        }
                                                    >
                                                        {ico(Icon::Close)}
                                                    </button>
                                                </div>
                                            }
                                        })
                                        .collect_view()
                                }}
                            </div>
                        }
                    })
            }}
            {move || {
                shown_id.get();
                match shown.get_untracked() {
                    None => {
                        view! {
                            <div class="db-empty">
                                {ico(Icon::Database)}
                                <p>
                                    "Pick a table in the sidebar to see its rows, or start a query with the </> button by a database."
                                </p>
                            </div>
                        }
                            .into_any()
                    }
                    Some(t) => {
                        match t.what {
                            What::Table(tt) => {
                                view! { <TableView tab=tt conn=t.conn session=t.session /> }
                                    .into_any()
                            }
                            What::Query(q) => {
                                view! {
                                    <QueryView tab=q conn=t.conn session=t.session title=t.title />
                                }
                                    .into_any()
                            }
                            What::Diagram(d) => {
                                view! { <DiagramView tab=d conn=t.conn session=t.session /> }
                                    .into_any()
                            }
                        }
                    }
                }
            }} {move || db.managing.get().then(|| view! { <ManageDialog /> })}
        </div>
    }
}

/// Writes every row of `query` (a `db_open` query) to a file the user picks, as `format`.
pub(super) fn export_rows(
    ctx: Ctx,
    session: u32,
    query: serde_json::Value,
    format: &'static str,
    name: String,
) {
    spawn_local(async move {
        let got = call::<Option<DbExported>>(
            "db_export",
            json!({ "id": session, "query": query, "format": format, "name": name }),
        )
        .await;
        match got {
            Ok(Some(e)) => ctx.status.set((
                format!(
                    "{} {} exported to {}",
                    thousands(e.rows),
                    if e.rows == 1 { "row" } else { "rows" },
                    e.path
                ),
                "",
            )),
            Ok(None) => {}
            Err(e) => ctx.status.set((e, "error")),
        }
    });
}

/// The SQL that saving the changes runs, as `db_apply` shows it.
#[derive(Clone)]
enum Preview {
    Reading,
    Sql(Vec<String>),
    Failed(String),
}

/// A table's tab: Rows (filter, sort, count; changed when allowed) or Structure.
#[component]
fn TableView(tab: TableTab, conn: u32, session: u32) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let db = ctx.db;
    let TableTab {
        table,
        view,
        mode,
        sort,
        filter,
        grid,
        count,
        counting,
        structure,
    } = tab;
    let allowed = Memo::new(move |_| db.live.with(|l| l.get(&conn).is_some_and(|s| !s.read_only)));
    Effect::new(move |_| grid.editable.set(allowed.get() && !view));
    let editable = move || grid.editable.get();
    let unsaved = Memo::new(move |_| grid.staged.with(|s| !s.is_empty()));
    let typed = RwSignal::new(filter.get_untracked());
    let query = move || {
        let mut q = json!({ "kind": "table", "table": table.get_value() });
        if let Some((column, desc)) = sort.get_untracked() {
            q["sort"] = json!({ "column": column, "desc": desc });
        }
        let f = filter.get_untracked();
        if !f.trim().is_empty() {
            q["filter"] = json!(f);
        }
        q
    };
    let load = move || grid.start(session, query());
    // Reading the rows again would lose the changes not saved.
    let blocked = move || {
        let b = unsaved.get_untracked();
        if b {
            ctx.status.set((
                "Save or discard the changes first: reading the rows again would lose them.".into(),
                "error",
            ));
        }
        b
    };
    // Read again when the sort or filter changes (the first rows are read below).
    Effect::new(move |prev: Option<()>| {
        sort.track();
        filter.track();
        if prev.is_some() {
            load();
        }
    });
    Effect::new(move |_| {
        if mode.get() == Mode::Rows && !grid.started() {
            load();
        }
        if mode.get() == Mode::Structure && structure.with_untracked(Option::is_none) {
            spawn_local(async move {
                let got = call::<DbStructure>(
                    "db_structure",
                    json!({ "id": session, "table": table.get_value() }),
                )
                .await;
                let _ = structure.try_set(Some(got));
            });
        }
    });
    let count_now = move |_| {
        counting.set(true);
        spawn_local(async move {
            let got = call::<u64>(
                "db_count",
                json!({ "id": session, "table": table.get_value() }),
            )
            .await;
            let _ = count.try_set(Some(got));
            let _ = counting.try_set(false);
        });
    };
    let apply = move || {
        if !blocked() {
            filter.set(typed.get_untracked())
        }
    };
    let on_sort = Callback::new(move |col: String| {
        if blocked() {
            return;
        }
        sort.update(|s| {
            *s = match s.take() {
                Some((c, false)) if c == col => Some((c, true)),
                Some((c, true)) if c == col => None,
                _ => Some((col, false)),
            }
        })
    });
    let export = Callback::new(move |format: &'static str| {
        export_rows(
            ctx,
            session,
            query(),
            format,
            table.with_value(|t| t.name.clone()),
        );
    });
    let preview = RwSignal::new(None::<Preview>);
    let saving = RwSignal::new(false);
    let save_error = RwSignal::new(None::<String>);
    // Save shows the SQL first; its OK runs it.
    let save = move |_| {
        let Some(cursor) = grid.cursor() else {
            return;
        };
        let edits = grid.staged.with_untracked(|s| s.edits());
        preview.set(Some(Preview::Reading));
        save_error.set(None);
        spawn_local(async move {
            let got = call::<DbApplied>(
                "db_apply",
                json!({ "id": session, "cursor": cursor, "edits": edits, "dry_run": true }),
            )
            .await;
            if preview.with_untracked(|p| matches!(p, Some(Preview::Reading))) {
                let _ = preview.try_set(Some(match got {
                    Ok(a) => Preview::Sql(a.sql),
                    Err(e) => Preview::Failed(e),
                }));
            }
        });
    };
    let commit = Callback::new(move |()| {
        let Some(cursor) = grid.cursor() else {
            return;
        };
        if saving.get_untracked() {
            return;
        }
        let edits = grid.staged.with_untracked(|s| s.edits());
        saving.set(true);
        save_error.set(None);
        spawn_local(async move {
            let got = call::<DbApplied>(
                "db_apply",
                json!({ "id": session, "cursor": cursor, "edits": edits, "dry_run": false }),
            )
            .await;
            let _ = saving.try_set(false);
            match got {
                Ok(a) => {
                    let backup = a
                        .backup
                        .map(|b| format!(" The database was backed up first, to {b}."))
                        .unwrap_or_default();
                    ctx.status.set((
                        format!(
                            "Saved: {} {} changed.{backup}",
                            thousands(a.changed),
                            if a.changed == 1 { "row" } else { "rows" },
                        ),
                        "",
                    ));
                    let _ = preview.try_set(None);
                    let _ = count.try_set(None);
                    if grid.staged.try_get_untracked().is_some() {
                        load();
                    }
                }
                Err(e) => {
                    let _ = save_error.try_set(Some(e));
                }
            }
        });
    });
    let edit_bar = move || {
        editable().then(|| {
            view! {
                <div class="db-seg" role="group" aria-label="Changes">
                    <button
                        class="btn small"
                        title="Add a row"
                        aria-label="Add a row"
                        on:click=move |_| grid.add_row()
                    >
                        {ico(Icon::RowPlus)}
                    </button>
                    <button
                        class="btn small"
                        class:on=move || grid.picked_deleted()
                        disabled=move || !grid.has_pick()
                        title=move || {
                            if grid.picked_deleted() {
                                "Keep the row: don't delete it"
                            } else {
                                "Delete the picked cell's row when you save"
                            }
                        }
                        aria-label="Delete the row"
                        on:click=move |_| grid.delete_picked()
                    >
                        {ico(Icon::Trash)}
                    </button>
                    <button
                        class="btn small"
                        disabled=move || !unsaved.get()
                        title="Discard the changes not saved"
                        aria-label="Discard the changes"
                        on:click=move |_| grid.discard()
                    >
                        {ico(Icon::Restore)}
                    </button>
                    <button
                        class="btn small primary"
                        disabled=move || !unsaved.get()
                        title="Save the changes: shows the SQL first"
                        aria-label="Save the changes"
                        on:click=save
                    >
                        {ico(Icon::Save)}
                    </button>
                </div>
            }
        })
    };
    view! {
        <div class="db-table">
            <div class="bar db-bar">
                <div class="db-seg" role="group" aria-label="Show">
                    <button
                        class="btn small"
                        class:on=move || mode.get() == Mode::Rows
                        title="Rows"
                        aria-label="Rows"
                        on:click=move |_| mode.set(Mode::Rows)
                    >
                        {ico(Icon::Table)}
                    </button>
                    <button
                        class="btn small"
                        class:on=move || mode.get() == Mode::Structure
                        title="Structure: columns, keys and indexes"
                        aria-label="Structure"
                        on:click=move |_| mode.set(Mode::Structure)
                    >
                        {ico(Icon::Info)}
                    </button>
                </div>
                {move || {
                    (mode.get() == Mode::Rows)
                        .then(|| {
                            view! {
                                <span class="db-where">"WHERE"</span>
                                <input
                                    class="db-filter"
                                    placeholder="a condition, such as id > 10 (Enter to apply)"
                                    spellcheck="false"
                                    autocomplete="off"
                                    autocapitalize="off"
                                    aria-label="Filter: a WHERE condition"
                                    prop:value=move || typed.get()
                                    on:input=move |ev| typed.set(event_target_value(&ev))
                                    on:keydown=move |ev| match ev.key().as_str() {
                                        "Enter" => apply(),
                                        "Escape" => {
                                            if !blocked() {
                                                typed.set(String::new());
                                                filter.set(String::new());
                                            }
                                        }
                                        _ => {}
                                    }
                                />
                                <button
                                    class="btn small"
                                    title="Read the rows again"
                                    aria-label="Read the rows again"
                                    on:click=move |_| {
                                        if !blocked() {
                                            load()
                                        }
                                    }
                                >
                                    {ico(Icon::Refresh)}
                                </button>
                                {edit_bar}
                                <span class="db-grow"></span>
                                <span class="db-count">
                                    {move || match count.get() {
                                        Some(Ok(n)) => format!("{} rows in all", thousands(n)),
                                        Some(Err(e)) => e,
                                        None => String::new(),
                                    }}
                                </span>
                                <button
                                    class="btn small"
                                    disabled=move || counting.get()
                                    title="Count every row (reads the whole table)"
                                    on:click=count_now
                                >
                                    {move || {
                                        if counting.get() { "Counting…" } else { "Count rows" }
                                    }}
                                </button>
                            }
                        })
                }}
            </div>
            {move || match mode.get() {
                Mode::Rows => {
                    view! {
                        <GridView
                            grid
                            session
                            sort=Some(sort)
                            on_sort=Some(on_sort)
                            export=Some(export)
                        />
                    }
                        .into_any()
                }
                Mode::Structure => view! { <StructureView structure /> }.into_any(),
            }}
            {move || {
                preview
                    .get()
                    .map(|p| view! { <SaveDialog preview p saving error=save_error commit /> })
            }}
        </div>
    }
}

/// The SQL that saving runs, to read before it's run.
#[component]
fn SaveDialog(
    preview: RwSignal<Option<Preview>>,
    p: Preview,
    saving: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    commit: Callback<()>,
) -> impl IntoView {
    let close = move || {
        if !saving.get_untracked() {
            preview.set(None)
        }
    };
    let ready = matches!(p, Preview::Sql(_));
    let body = match p {
        Preview::Reading => view! { <p class="hint">"Reading…"</p> }.into_any(),
        Preview::Failed(e) => view! { <p class="error">{e}</p> }.into_any(),
        Preview::Sql(sql) => {
            let n = sql.len();
            let text = sql
                .iter()
                .map(|s| format!("{s};"))
                .collect::<Vec<_>>()
                .join("\n");
            view! {
                <p class="hint">
                    {format!(
                        "{} {}, run together: if one fails, none of them is kept.",
                        thousands(n as u64),
                        if n == 1 { "statement" } else { "statements" },
                    )}
                </p>
                <pre class="db-create db-preview">{text}</pre>
            }
            .into_any()
        }
    };
    view! {
        <div
            class="overlay"
            on:click=move |_| close()
            on:keydown=move |e| {
                if e.key() == "Escape" {
                    close()
                }
            }
        >
            <div class="dialog db-confirm db-save" on:click=|e| e.stop_propagation()>
                <h2>"Save the changes?"</h2>
                {body}
                {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
                <div class="actions">
                    <span class="grow"></span>
                    <button class="btn" disabled=move || saving.get() on:click=move |_| close()>
                        "Cancel"
                    </button>
                    <button
                        class="btn primary"
                        disabled=move || !ready || saving.get()
                        on:click=move |_| commit.run(())
                    >
                        {move || if saving.get() { "Saving…" } else { "Save" }}
                    </button>
                </div>
            </div>
        </div>
    }
}

/// A table's columns, keys, indexes and the statements that make them.
#[component]
fn StructureView(structure: RwSignal<Option<Result<DbStructure, String>>>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let coloured = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        let Some(Ok(s)) = structure.get() else {
            return;
        };
        let text = s.create.join(";\n\n") + ";";
        coloured.set(Some(code_html(&text, None, &[], None, 1..usize::MAX)));
        if !ctx.colour_code.get_untracked() {
            return;
        }
        spawn_local(async move {
            if let Ok(c) = call::<crate::api::TextColours>(
                "colour_text",
                json!({ "name": "create.sql", "text": text }),
            )
            .await
            {
                let html = code_html(&text, c.runs.as_deref(), &[], None, 1..usize::MAX);
                let _ = coloured.try_set(Some(html));
            }
        });
    });
    move || match structure.get() {
        None => view! { <p class="db-note">"Reading…"</p> }.into_any(),
        Some(Err(e)) => view! { <p class="db-err">{e}</p> }.into_any(),
        Some(Ok(s)) => {
            let what = if s.kind == "view" {
                "A view: its rows come from the query below.".to_string()
            } else if s.rowid {
                "A table with a rowid.".to_string()
            } else {
                "A table WITHOUT ROWID: its primary key is its key.".to_string()
            };
            view! {
                <div class="db-structure">
                    <p class="db-note">{what}</p>
                    <h3>"Columns"</h3>
                    <table class="db-list">
                        <thead>
                            <tr>
                                <th>"Name"</th>
                                <th>"Type"</th>
                                <th>"Not null"</th>
                                <th>"Default"</th>
                                <th>"Key"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {s
                                .columns
                                .iter()
                                .map(|c| {
                                    view! {
                                        <tr>
                                            <td>{c.name.clone()}</td>
                                            <td class="db-type">{c.decl.clone()}</td>
                                            <td>{if c.not_null { "yes" } else { "" }}</td>
                                            <td class="db-type">
                                                {c.default.clone().unwrap_or_default()}
                                            </td>
                                            <td>
                                                {match c.pk {
                                                    0 => String::new(),
                                                    1 if s.columns.iter().filter(|c| c.pk > 0).count() == 1 => {
                                                        "primary key".into()
                                                    }
                                                    n => format!("primary key, part {n}"),
                                                }}
                                            </td>
                                        </tr>
                                    }
                                })
                                .collect_view()}
                        </tbody>
                    </table>
                    {(!s.indexes.is_empty())
                        .then(|| {
                            view! {
                                <h3>"Indexes"</h3>
                                <table class="db-list">
                                    <thead>
                                        <tr>
                                            <th>"Name"</th>
                                            <th>"Columns"</th>
                                            <th>"Unique"</th>
                                            <th>"Made by"</th>
                                        </tr>
                                    </thead>
                                    <tbody>
                                        {s
                                            .indexes
                                            .iter()
                                            .map(|i| {
                                                view! {
                                                    <tr>
                                                        <td>{i.name.clone()}</td>
                                                        <td>{i.columns.join(", ")}</td>
                                                        <td>{if i.unique { "yes" } else { "" }}</td>
                                                        <td>
                                                            {match i.origin.as_str() {
                                                                "pk" => "the primary key",
                                                                "u" => "a UNIQUE constraint",
                                                                _ => "CREATE INDEX",
                                                            }}
                                                        </td>
                                                    </tr>
                                                }
                                            })
                                            .collect_view()}
                                    </tbody>
                                </table>
                            }
                        })}
                    {(!s.foreign.is_empty())
                        .then(|| {
                            view! {
                                <h3>"Foreign keys"</h3>
                                <table class="db-list">
                                    <thead>
                                        <tr>
                                            <th>"Columns"</th>
                                            <th>"Refer to"</th>
                                        </tr>
                                    </thead>
                                    <tbody>
                                        {s
                                            .foreign
                                            .iter()
                                            .map(|f| {
                                                view! {
                                                    <tr>
                                                        <td>{f.from.join(", ")}</td>
                                                        <td>{format!("{} ({})", f.table, f.to.join(", "))}</td>
                                                    </tr>
                                                }
                                            })
                                            .collect_view()}
                                    </tbody>
                                </table>
                            }
                        })}
                    <h3>"SQL"</h3>
                    <pre
                        class="db-create"
                        inner_html=move || coloured.get().unwrap_or_default()
                    ></pre>
                </div>
            }
                .into_any()
        }
    }
}

/// 1234567 as "1,234,567".
pub(super) fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn thousands_are_grouped() {
        assert_eq!(super::thousands(0), "0");
        assert_eq!(super::thousands(999), "999");
        assert_eq!(super::thousands(1234567), "1,234,567");
    }
}
