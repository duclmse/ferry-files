//! A database file (SQLite, or a file index: `fsid`) opened in a pane: its tables, a table's rows a page at a time, and SQL to run.
//! It opens read-only; Allow changes reopens a file of the computer's for changes, each statement
//! that destroys something confirmed first, and the file backed up before its first change. A
//! phone's or server's file is a copy, which isn't changed. The sessions are ferry-core's (`db`).

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{MONO, theme};
use crate::widgets::Named as _;
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::db::{self, Cell, Opts, Query, Session, TableRef, guard};
use ferry_core::device::Device;
use gpui::{
    Context, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*, px,
    uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

mod cells;
pub mod connect;
pub(crate) mod fsid;
mod more;
#[cfg(test)]
mod run_tests;
mod scripts;
mod tree;

use ferry_core::db::export::Format;
use more::Tab;

gpui::actions!(db, [RunSql]);

/// Where the database view's own keys work: wherever the keyboard is in it.
pub const KEYS_CONTEXT: &str = "Database";
/// Run's other key: ⌘↩ beside ⌃↩ on a Mac; elsewhere both are Ctrl+Enter.
#[cfg(target_os = "macos")]
pub const RUN_KEYS: &[(&str, &str)] = &[("cmd-enter", KEYS_CONTEXT)];
#[cfg(not(target_os = "macos"))]
pub const RUN_KEYS: &[(&str, &str)] = &[];

pub fn bind_keys(cx: &mut gpui::App) {
    cells::bind_keys(cx);
    let keys: Vec<_> = std::iter::once("ctrl-enter")
        .chain(RUN_KEYS.iter().map(|(k, _)| *k))
        .map(|k| crate::keys::key(k, RunSql, Some(KEYS_CONTEXT), cx))
        .collect();
    cx.bind_keys(keys);
}

/// The rows a script gave, under it: their height, as their top edge was dragged.
const RESULTS: crate::split::Part = crate::split::Part {
    key: "db-results",
    from: crate::split::From::Bottom,
    min: 80.,
    rest: 100.,
};

/// The file kinds opened as SQLite databases.
pub const DB_EXTS: &[&str] = &["sqlite", "sqlite3", "db", "db3"];
/// Rows read at a time.
const PAGE: usize = 200;
/// The narrowest and widest a column of the grid is dragged to.
const COL_MIN: f32 = 48.;
const COL_MAX: f32 = 1200.;
/// The widest a column starts, however long what's in it.
const COL_FIT: f32 = 500.;

/// A grid column's right edge being dragged (`DbView::resizing` says which).
struct ColResize;

pub fn opens(name: &str) -> bool {
    let x = name
        .rsplit_once('.')
        .map(|(_, x)| x.to_lowercase())
        .unwrap_or_default();
    DB_EXTS.contains(&x.as_str()) || fsid::EXTS.contains(&x.as_str()) || is_parquet(name)
}

/// The driver Parquet files open with: an extension, which says how to turn it on when it's off.
const PARQUET: &str = "ferry-db-parquet";

fn is_parquet(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, x)| x.eq_ignore_ascii_case("parquet"))
}

/// Whether file `name` opens in Databases from the preview: a database, an index or text.
pub fn queries(name: &str) -> bool {
    opens(name) || crate::preview::is_delimited(name)
}

/// Whether the file at `path` is opened only to be read: an index, delimited text, a Parquet
/// file, or a file in an archive, which is a copy of it.
fn reads_only(path: &str) -> bool {
    is_index(path) && !is_list(path)
        || crate::preview::is_delimited(path)
        || is_parquet(path)
        || ferry_core::inside::is_inside(path)
}

/// Whether the driver `name` takes no changes. Extensions can't say, and all but Parquet's do.
fn driver_reads_only(name: &str) -> bool {
    name == PARQUET
        || drivers()
            .iter()
            .any(|d| d.read_only() && d.info().name == name)
}

/// Whether file `name` is an index or a file list.
pub(crate) fn is_index(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, x)| fsid::EXTS.contains(&x.to_lowercase().as_str()))
}

/// Whether file `name` is an Everything file list, which can be made an index.
pub(crate) fn is_list(name: &str) -> bool {
    is_index(name) && fsid::driver_for(name) == "efu"
}

/// The drivers in the app: ferry-core's and the file indexes'.
fn drivers() -> Vec<Box<dyn db::Driver>> {
    let mut d = db::drivers();
    d.push(Box::new(fsid::Fsid));
    d.push(Box::new(fsid::Efu));
    d.push(Box::new(fsid::DelimitedText));
    #[cfg(feature = "fsd")]
    d.push(Box::new(fsid::FsdLive));
    d
}

/// The driver called `name`: one in the app, or an extension that's on.
fn find_driver(name: &str) -> Result<Box<dyn db::Driver>, String> {
    let now = db::current_name(name);
    match drivers().into_iter().find(|d| d.info().name == now) {
        Some(d) => Ok(d),
        None => db::find_driver(name),
    }
}

pub enum DbEvent {
    Close,
    /// The pane type button was clicked, here.
    Kinds(gpui::Point<gpui::Pixels>),
    /// The scripts were moved to this folder (its menu's Change the folder): for the kept
    /// connection to keep.
    SqlDir(String),
    /// Show in Ferry, from the scripts' menu: this file or folder (an app path) in a tab.
    Show(String),
    /// A script was opened from the tree, which may be in the sidebar: for the pane showing the
    /// database to come forward.
    Reveal,
}

pub struct DbView {
    dev: Arc<Device>,
    path: String,
    on_computer: bool,
    name: String,
    session: Option<Arc<dyn Session>>,
    /// The session again when it reads a file index, for its unpacked copy.
    index: Option<Arc<fsid::FsidSession>>,
    /// The index's unpacked copy is kept in Ferry's cache.
    kept: bool,
    allow: bool,
    tables: Vec<tree::Listed>,
    table: Option<TableRef>,
    columns: Vec<String>,
    /// Cells as shown; shared strings, so a row made for the grid costs no copy.
    rows: Vec<Vec<SharedString>>,
    cursor: Option<u32>,
    /// Bumped by each query opened, so a result that was overtaken is dropped.
    query_gen: u64,
    done: bool,
    /// How long the query shown took to give its first page, for the status bar.
    took: Option<std::time::Duration>,
    sql: Entity<TextField>,
    note: Option<(String, bool)>,
    /// Hands the note to the window's notifications as it's drawn (`told.rs`).
    teller: crate::told::Teller,
    busy: bool,
    /// A server's session, not a file's.
    server: bool,
    /// The driver's name, for laying out SQL in its dialect: "sqlite", "fsid"… for a file.
    driver: String,
    tab: Tab,
    structure: Option<Result<ferry_core::db::Structure, String>>,
    diagram: Option<Result<ferry_core::db::Diagram, String>>,
    /// The cell being changed: row, column, and where it's typed.
    editing: Option<(usize, usize, Entity<TextField>, Subscription)>,
    /// The exact number of rows in the table shown, once counted, and whether it's being counted.
    counted: Option<Result<u64, String>>,
    counting: bool,
    /// The SQL last run, to export what it gave.
    last_sql: Option<String>,
    /// The computer, where the scripts are kept.
    mac: Arc<Device>,
    /// The tree's sections closed (they start open), its folders open (they start closed), and
    /// the tables whose columns are shown (read, or being).
    closed: HashSet<String>,
    opened: HashSet<String>,
    cols: HashMap<TableRef, Option<Result<Vec<ferry_core::db::Node>, String>>>,
    /// The scripts' folder, its folders' items as listed, and the folders open.
    sql_dir: String,
    script_items: HashMap<String, Result<Vec<ferry_core::device::Entry>, String>>,
    scripts_open: HashSet<String>,
    naming: Option<(scripts::Naming, Entity<TextField>, Subscription)>,
    /// The scripts tree's menu, when asked for.
    script_menu: Option<scripts::ScriptMenu>,
    /// The columns' widths in the grid that fit what's in them, and the text size they were
    /// measured at; None until the rows are next drawn.
    fitted: Option<(f32, Vec<f32>)>,
    /// The widths dragged, by column, and the column whose edge is being dragged: where the drag
    /// started and its width then.
    dragged: HashMap<usize, f32>,
    resizing: Option<(usize, f32, f32)>,
    /// The script open in the Script tab, and whether to focus it when next drawn.
    script: Option<scripts::Script>,
    focus_script: bool,
    /// The cells picked in the grid, whether the mouse is stretching the pick, and the grid's
    /// focus, for its keys.
    pick: Option<cells::Pick>,
    picking: bool,
    grid_focus: gpui::FocusHandle,
    /// Its pane's place in the tab, and the pane, when others are there too: its bar then starts
    /// with what the pane is dragged by. Set as the pane is drawn.
    pub(crate) place: Option<(usize, gpui::EntityId)>,
    _sub: Subscription,
}

impl EventEmitter<DbEvent> for DbView {}

impl DbView {
    /// Column `i`'s width in the grid.
    fn col_width(&self, i: usize) -> f32 {
        let fitted = || self.fitted.as_ref()?.1.get(i).copied();
        self.dragged
            .get(&i)
            .copied()
            .or_else(fitted)
            .unwrap_or(COL_MIN)
    }

    /// Measures the columns' widths by their names and the first page's rows, once for each
    /// result and again when the text size changes: later pages don't move the columns.
    fn fit_columns(&mut self, window: &Window) {
        let style = window.text_style();
        let rem = window.rem_size();
        let size = style.font_size.to_pixels(rem);
        if self.fitted.as_ref().is_some_and(|f| f.0 == f32::from(size)) {
            return;
        }
        let measure = |text: &str| -> f32 {
            let text = SharedString::from(text.replace(['\n', '\r'], " "));
            let runs = [style.to_run(text.len())];
            let line = window.text_system().shape_line(text, size, &runs, None);
            f32::from(line.width)
        };
        // A cell's padding (`px_2` each side), its border, and a little to spare.
        let pad = f32::from(rem) + 3.;
        let rows = &self.rows[..self.rows.len().min(PAGE)];
        let widths = self
            .columns
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let cells = rows.iter().filter_map(|r| r.get(i)).map(|v| v.as_ref());
                longest(cells)
                    .into_iter()
                    .chain([name.as_str()])
                    .map(|v| measure(start(v)) + pad)
                    .fold(COL_MIN, f32::max)
                    .min(COL_FIT)
                    .ceil()
            })
            .collect();
        self.fitted = Some((f32::from(size), widths));
    }

    /// What it's called in the Developer view: the file's name, or the connection's.
    /// The kept connection that opens this database again, for a file on the computer; None for
    /// a server's (kept from the form) or another device's file.
    pub fn as_saved(&self) -> Option<connect::Saved> {
        (!self.server && self.on_computer && !self.driver.is_empty() && !self.path.is_empty()).then(
            || {
                connect::Saved::for_file(
                    &self.name,
                    &self.driver,
                    &self.path,
                    self.allow,
                    &self.sql_dir,
                )
            },
        )
    }

    pub fn name(&self) -> String {
        if self.name.is_empty() {
            "Database".into()
        } else {
            self.name.clone()
        }
    }

    /// The session, once open.
    pub fn session(&self) -> Option<Arc<dyn Session>> {
        self.session.clone()
    }

    /// The database file on the computer it shows, if that's what it shows.
    pub fn file(&self) -> Option<&str> {
        (!self.server && self.on_computer).then_some(self.path.as_str())
    }
}

/// The status bar's count: "12 rows in 8 ms", and while more can be read, how long the first
/// page took.
fn rows_text(n: usize, done: bool, took: Option<std::time::Duration>) -> String {
    let rows = format!(
        "{} row{}",
        crate::pane::grouped(n as u64),
        if n == 1 { "" } else { "s" }
    );
    match (done, took) {
        (true, Some(t)) => format!("{rows} in {}", crate::pane::took_text(t)),
        (true, None) => rows,
        (false, Some(t)) => format!(
            "{rows} so far; the first came in {}",
            crate::pane::took_text(t)
        ),
        (false, None) => format!("{rows} so far"),
    }
}

/// As much of `v` as can matter to a column's width: `COL_FIT` is full well before its end.
fn start(v: &str) -> &str {
    v.char_indices().nth(400).map_or(v, |(at, _)| &v[..at])
}

/// The few of `cells` likely widest, by their letters (one outside ASCII may be twice as wide),
/// so not every cell is laid out to be measured.
fn longest<'a>(cells: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let wide = |v: &str| -> usize {
        start(v)
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum()
    };
    let mut all: Vec<_> = cells.map(|v| (wide(v), v)).collect();
    all.sort_unstable_by_key(|x| std::cmp::Reverse(x.0));
    all.dedup();
    all.into_iter().take(6).map(|x| x.1).collect()
}

/// A cell as shown in the grid.
fn shown(c: &Cell) -> SharedString {
    match c {
        Cell::Null => "NULL".into(),
        Cell::Int { v } | Cell::Float { v } => v.clone().into(),
        Cell::Text { v, len } => match len {
            Some(n) => format!("{v}… ({n} bytes)").into(),
            None => v.replace('\n', " ").into(),
        },
        Cell::Bytes { len, mime } => match mime {
            Some(m) => format!("({len} bytes, {m})").into(),
            None => format!("({len} bytes)").into(),
        },
    }
}

impl DbView {
    pub fn new(
        dev: Arc<Device>,
        mac: Arc<Device>,
        path: String,
        on_computer: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::blank(dev, mac, path, None, cx);
        this.on_computer = on_computer;
        this.connect(false, cx);
        this
    }

    /// `sql_dir`: the scripts' folder, else the app's for the name.
    fn blank(
        dev: Arc<Device>,
        mac: Arc<Device>,
        path: String,
        sql_dir: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let sql = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("SQL to run, then Enter");
            f
        });
        let sub = cx.subscribe(&sql, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Submit(s) = ev {
                let s = s.trim().to_string();
                this.run_sql(s, false, cx)
            }
        });
        let name = ferry_core::device::basename(&path).to_string();
        let sql_dir = sql_dir.unwrap_or_else(|| ferry_core::db::script::dir_for(&name));
        let driver = if is_index(&path) {
            fsid::driver_for(&path)
        } else if crate::preview::is_delimited(&path) {
            "delimited"
        } else if is_parquet(&path) {
            PARQUET
        } else {
            "sqlite"
        };
        let mut this = DbView {
            name,
            dev,
            path,
            on_computer: false,
            session: None,
            index: None,
            kept: false,
            allow: false,
            tables: vec![],
            table: None,
            columns: vec![],
            rows: vec![],
            cursor: None,
            query_gen: 0,
            done: true,
            took: None,
            sql,
            note: None,
            teller: Default::default(),
            busy: false,
            server: false,
            driver: driver.into(),
            tab: Tab::Rows,
            structure: None,
            diagram: None,
            counted: None,
            counting: false,
            editing: None,
            last_sql: None,
            mac,
            closed: HashSet::new(),
            opened: HashSet::new(),
            cols: HashMap::new(),
            scripts_open: HashSet::from([sql_dir.clone()]),
            sql_dir,
            script_items: HashMap::new(),
            naming: None,
            script_menu: None,
            fitted: None,
            dragged: HashMap::new(),
            resizing: None,
            script: None,
            focus_script: false,
            pick: None,
            picking: false,
            grid_focus: cx.focus_handle(),
            place: None,
            _sub: sub,
        };
        this.relist_scripts(cx);
        this
    }

    /// A session opened elsewhere (a server's, from `connect::ConnectView`), called `title`.
    pub fn from_session(
        mac: Arc<Device>,
        session: Arc<dyn Session>,
        allow: bool,
        title: String,
        driver: String,
        sql_dir: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::blank(mac.clone(), mac, title, Some(sql_dir), cx);
        this.server = true;
        this.driver = driver;
        this.allow = allow;
        this.busy = true;
        let s = session.clone();
        this.session = Some(session);
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { tree::tables(&*s) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match got {
                    Ok(t) => {
                        this.tables = t;
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
        this
    }

    /// Opens the file, read-only or (on the computer) for changes.
    fn connect(&mut self, allow: bool, cx: &mut Context<Self>) {
        let (dev, path, mac) = (self.dev.clone(), self.path.clone(), self.on_computer);
        let allow = allow && mac && !reads_only(&path);
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let local = ferry_core::files::local_copy(&dev, mac, &path)?;
                    let mut index = None;
                    let s: Arc<dyn Session> = if is_index(&path) {
                        let s = Arc::new(if allow {
                            fsid::open_for_changes(dev.clone(), &path)?
                        } else {
                            fsid::open(&local)?
                        });
                        index = Some(s.clone());
                        s
                    } else if crate::preview::is_delimited(&path) {
                        Arc::new(fsid::open_delimited(&local)?)
                    } else if is_parquet(&path) {
                        let file = ferry_core::platform::app_path(&local);
                        let fields = [("path".to_string(), file)].into();
                        Arc::from(db::find_driver(PARQUET)?.connect(&fields, Opts::default())?)
                    } else if allow {
                        let d = dev.clone();
                        let backup: db::Backup = Arc::new(
                            move |file: &std::path::Path,
                                  copy: &mut dyn FnMut(&std::path::Path) -> db::Result<()>| {
                                d.backup_with(&ferry_core::platform::app_path(file), |dest| {
                                    copy(dest).map_err(ferry_core::device::DevError::Msg)
                                })
                                .map(|p| ferry_core::platform::app_path(&p))
                                .map_err(|e| e.to_string())
                            },
                        );
                        Arc::from(db::open_file(
                            &local,
                            Opts {
                                allow: true,
                                backup: Some(backup),
                                ..Opts::default()
                            },
                        )?)
                    } else {
                        Arc::from(db::open_read_only(&local)?)
                    };

                    let tables = tree::tables(&*s)?;
                    Ok::<_, String>((s, tables, index))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match got {
                    Ok((s, tables, index)) => {
                        this.session = Some(s);
                        this.kept = index.as_ref().and_then(|i| i.kept()) == Some(true);
                        this.index = index;
                        this.allow = allow;
                        this.tables = tables;
                        // The file is one table, the first: the rest only say how it's made.
                        let first = this.tables.first().map(|t| t.t.clone());
                        if let Some(t) =
                            first.filter(|_| this.driver == PARQUET && this.table.is_none())
                        {
                            this.open_table(t, cx);
                        }
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_query(&mut self, q: Query, cx: &mut Context<Self>) {
        let Some(s) = self.session.clone() else {
            return;
        };
        if let Some(c) = self.cursor.take() {
            s.close_cursor(c);
        }
        self.query_gen += 1;
        let query_gen = self.query_gen;
        self.busy = true;
        self.note = None;
        self.took = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let s2 = s.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let started = std::time::Instant::now();
                    let o = s2.open(q, PAGE)?;
                    let took = started.elapsed();
                    // Tables may have come or gone.
                    let tables = o.changed.map(|_| tree::tables(&*s2));
                    Ok::<_, String>((o, tables, took))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.query_gen != query_gen {
                    // A newer query was opened meanwhile: this result is not shown, and its
                    // cursor is closed.
                    if let Some(c) = got.ok().and_then(|(o, _, _)| o.cursor) {
                        s.close_cursor(c);
                    }
                    return;
                }
                this.busy = false;
                match got {
                    Ok((o, new_tables, took)) => {
                        this.took = Some(took);
                        let columns: Vec<String> =
                            o.columns.iter().map(|c| c.name.clone()).collect();
                        // The same columns keep the widths dragged; the rest fit their rows.
                        if columns != this.columns {
                            this.dragged.clear();
                        }
                        this.fitted = None;
                        this.columns = columns;
                        this.pick = None;
                        this.rows = o
                            .page
                            .rows
                            .iter()
                            .map(|r| r.iter().map(shown).collect())
                            .collect();
                        this.cursor = o.cursor;
                        this.done = o.page.done;
                        if let Some(n) = o.changed {
                            this.note = Some((
                                format!("Done: {n} row{} changed.", if n == 1 { "" } else { "s" }),
                                false,
                            ));
                            if let Some(Ok(t)) = new_tables {
                                this.tables = t;
                                this.cols.clear();
                            }
                        }
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_table(&mut self, t: TableRef, cx: &mut Context<Self>) {
        self.table = Some(t.clone());
        self.counted = None;
        self.counting = false;
        self.editing = None;
        self.structure = None;
        if self.tab == Tab::Structure {
            self.load_structure(cx);
        }
        self.open_query(
            Query::Table {
                table: t,
                sort: None,
                filter: None,
            },
            cx,
        );
    }

    fn run_sql(&mut self, sql: String, confirmed: bool, cx: &mut Context<Self>) {
        if sql.is_empty() {
            return;
        }
        let w = guard::warnings(&sql);
        if self.allow && !w.is_empty() && !confirmed {
            let me = cx.entity().downgrade();
            crate::ask::Ask::new(
                "Run this statement?",
                w.join(" "),
                "Run it",
                move |_, cx| {
                    let _ = me.update(cx, |this, cx| this.run_sql(sql.clone(), true, cx));
                },
            )
            .icon(Icon::Play)
            .danger()
            .show(cx);
            return;
        }
        self.table = None;
        self.last_sql = Some(sql.clone());
        if self.tab != Tab::Script {
            self.tab = Tab::Rows;
        }
        self.open_query(Query::Sql { sql, confirmed }, cx);
    }

    /// Runs the SQL of the tab shown: what's selected of it, else the statement at the cursor (a
    /// script) or all of it (the rows' box).
    fn run_shown(&mut self, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Script => self.run_script(cx),
            // Not while a cell is being changed: that would take its row away.
            Tab::Rows if self.editing.is_none() => {
                let f = self.sql.read(cx);
                let sql = f.selected_text().unwrap_or(f.text()).trim().to_string();
                self.run_sql(sql, false, cx)
            }
            _ => {}
        }
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(c)) = (self.session.clone(), self.cursor) else {
            return;
        };
        if self.done || self.busy {
            return;
        }
        self.busy = true;
        let query_gen = self.query_gen;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { s.fetch(c, PAGE) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.query_gen != query_gen {
                    return;
                }
                this.busy = false;
                match got {
                    Ok(p) => {
                        this.rows
                            .extend(p.rows.iter().map(|r| r.iter().map(shown).collect()));
                        this.done = p.done;
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Drop for DbView {
    fn drop(&mut self) {
        if let (Some(s), Some(c)) = (&self.session, self.cursor) {
            s.close_cursor(c);
        }
    }
}

impl Render for DbView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, place) = (cx.entity_id(), "Database".to_string());
        self.teller.hand_on(id, &mut self.note, &place, cx);
        if std::mem::take(&mut self.focus_script)
            && let Some(s) = &self.script
        {
            s.ed.update(cx, |x, cx| x.focus(window, cx));
        }
        self.fit_columns(window);
        let t = theme(cx);
        let ncols = self.columns.len();
        let n = self.rows.len();
        let header = div()
            .id("db-head")
            .flex()
            .flex_row()
            .h(px(26.))
            .bg(t.side)
            .border_b_1()
            .border_color(t.line)
            .children(self.columns.iter().enumerate().map(|(i, c)| {
                let w = self.col_width(i);
                div()
                    .debug_selector(|| format!("db-col-{i}"))
                    .relative()
                    .w(px(w))
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .border_r_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .truncate()
                            .text_color(t.muted)
                            .child(c.clone()),
                    )
                    // Its right edge, dragged, makes it wider or narrower.
                    .child(
                        div()
                            .id(("db-grip", i))
                            .absolute()
                            .right_0()
                            .top_0()
                            .h_full()
                            .w(px(6.))
                            .cursor(gpui::CursorStyle::ResizeColumn)
                            .hover(|s| s.bg(t.line_strong))
                            .when(self.resizing.is_some_and(|r| r.0 == i), |d| {
                                d.bg(t.line_strong)
                            })
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, _| {
                                    this.resizing = Some((i, f32::from(ev.position.x), w));
                                }),
                            )
                            .on_drag(ColResize, |_, _, _, cx| cx.new(|_| gpui::Empty)),
                    )
            }))
            .on_drag_move(
                cx.listener(|this, ev: &gpui::DragMoveEvent<ColResize>, _, cx| {
                    if let Some((i, x0, w0)) = this.resizing {
                        let w = (w0 + f32::from(ev.event.position.x) - x0).clamp(COL_MIN, COL_MAX);
                        this.dragged.insert(i, w);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing.take().is_some() {
                        cx.notify();
                    }
                }),
            );
        let grid_w = ((0..ncols).map(|i| self.col_width(i)).sum::<f32>() + 40.).max(200.);
        // Over the table: the SQL to run, and the question before running what changes much.
        let sql_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .font_family(MONO)
                    .child(self.sql.clone()),
            )
            .child(icon_button(
                "db-run",
                Icon::Play,
                format!(
                    "Run, or just the part selected ({})",
                    crate::keys::shown("ctrl-enter")
                ),
                true,
                t,
                cx.listener(|this, _, _, cx| this.run_shown(cx)),
            ));
        let top = div()
            .flex_none()
            .flex()
            .flex_col()
            .child(self.tabs_bar(cx))
            // The SQL to run gives rows, so it's over them only.
            .when(self.tab == Tab::Rows, |d| d.child(sql_row));
        div()
            .key_context(KEYS_CONTEXT)
            .on_action(cx.listener(|this, _: &RunSql, _, cx| this.run_shown(cx)))
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .map(|d| {
                        let grid =
                        div()
                            .id("db-grid")
                            .key_context(cells::GRID_CONTEXT)
                            .track_focus(&self.grid_focus)
                            .on_action(cx.listener(Self::copy_cells))
                            .on_action(cx.listener(Self::select_all_cells))
                            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, _| this.picking = false))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_x_scroll()
                            // Only a sideways wheel or swipe moves the columns: up and down is the rows'.
                            .map(|mut d| {
                                d.style().restrict_scroll_to_axis = Some(true);
                                d
                            })
                            .child(
                                div()
                                    .w(px(grid_w))
                                    .min_w_full()
                                    .h_full()
                                    .flex()
                                    .flex_col()
                                    .child(header)
                                    .child(
                                        uniform_list(
                                            "db-rows",
                                            n,
                                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                                let t = theme(cx);
                                                // Near the end: the next page.
                                                if range.end + 20 >= this.rows.len() && !this.done {
                                                    this.more(cx);
                                                }
                                                range
                                                    .map(|i| {
                                                        div()
                                                            .w_full()
                                                            .h(px(24.))
                                                            .flex()
                                                            .flex_row()
                                                            .when(i % 2 == 1, |d| d.bg(t.hover))
                                                            .hover(|s| s.bg(t.hover_strong))
                                                            .children(this.rows.get(i).into_iter().flatten().enumerate().map(|(c, v)| {
                                                                let field = this
                                                                    .editing
                                                                    .as_ref()
                                                                    .filter(|e| e.0 == i && e.1 == c)
                                                                    .map(|e| e.2.clone());
                                                                div()
                                                                    .id(("cell", i * 10_000 + c))
                                                                    .w(px(this.col_width(c)))
                                                                    .flex_none()
                                                                    .px_2()
                                                                    .truncate()
                                                                    .when(v == "NULL", |d| {
                                                                        d.text_color(t.muted)
                                                                    })
                                                                    .when(this.pick.is_some_and(|p| p.has(i, c)), |d| {
                                                                        d.bg(t.selected)
                                                                    })
                                                                    .map(|d| match field {
                                                                        Some(f) => d.h_full().flex().child(crate::text_field::in_row(f)),
                                                                        None => d.child(v.clone()),
                                                                    })
                                                                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, ev, window, cx| {
                                                                        this.cell_down(i, c, ev, window, cx)
                                                                    }))
                                                                    .on_mouse_move(cx.listener(move |this, ev, _, cx| {
                                                                        this.cell_over(i, c, ev, cx)
                                                                    }))
                                                            }))
                                                            .when(this.can_edit(), |d| {
                                                                d.child(crate::widgets::danger_icon_button(
                                                                    ("del-row", i),
                                                                    Icon::Trash,
                                                                    "Delete this row",
                                                                    true,
                                                                    t,
                                                                    cx.listener(move |this, _, _, cx| this.delete_row(i, cx)),
                                                                ))
                                                            })
                                                    })
                                                    .collect::<Vec<_>>()
                                            }),
                                        )
                                        .flex_1()
                                        // A sideways wheel or swipe moves the columns, not the rows.
                                        .map(|mut l| {
                                            l.style().restrict_scroll_to_axis = Some(true);
                                            l
                                        })
                                        .scrollbars(),
                                    ),
                            )
                            .scrollbars();
                        let right = div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(top);
                        d.child(self.main_area(right, grid, cx))
                    }),
            )
            .child(self.status_bar(cx))
    }
}

impl DbView {
    /// What's beside the tree: the rows, the structure, the diagram, or the script over the rows
    /// it gave.
    fn main_area(&self, d: gpui::Div, grid: impl IntoElement, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let wrap = || div().flex_1().min_h_0().min_w_0();
        match (self.tab, &self.script) {
            (Tab::Structure, _) => d.child(wrap().child(self.structure_view(cx))),
            (Tab::Diagram, _) => d.child(wrap().child(self.diagram_view(cx))),
            (Tab::Script, Some(s)) => d.child(
                wrap()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(s.ed.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(|| RESULTS.key.into())
                            .relative()
                            .map(|d| match crate::split::dragged(RESULTS.key, cx) {
                                Some(h) => d.h(px(h)),
                                None => d.h(gpui::relative(0.4)),
                            })
                            // The window may be lower than when it was dragged.
                            .max_h(gpui::relative(0.85))
                            .flex_none()
                            .flex()
                            .border_t_1()
                            .border_color(t.line)
                            .child(grid)
                            .child(crate::split::edge(&RESULTS)),
                    )
                    .on_drag_move(crate::split::follow(RESULTS))
                    .on_drop(crate::split::done),
            ),
            // Connected with nothing opened yet: nothing is queried until a table is picked.
            _ if self.table.is_none() && self.columns.is_empty() && self.session.is_some() => d
                .child(
                    wrap().flex().items_center().justify_center().child(
                        div()
                            .text_color(t.muted)
                            .child("Pick a table in the tree, or write a query."),
                    ),
                ),
            _ => d.child(wrap().flex().child(grid)),
        }
    }

    /// Whether a query or a change is running.
    pub(crate) fn working(&self) -> bool {
        self.busy
    }

    /// The bar along the bottom: how many rows, and exporting them to Downloads.
    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.rows.len();
        let shown = self.table.is_some() || self.last_sql.is_some();
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_3()
            .h(px(28.))
            .border_t_1()
            .border_color(t.line)
            .text_xs()
            .text_color(t.muted)
            .child(crate::app::kind_button(Icon::Database, t, {
                let me = cx.entity().downgrade();
                move |at, _, cx| {
                    let _ = me.update(cx, |_, cx| cx.emit(DbEvent::Kinds(at)));
                }
            }))
            .child(
                div()
                    .flex_none()
                    .child(match (self.allow, self.on_computer, self.server) {
                        (true, _, true) => "Changes allowed",
                        (true, _, false) => "Changes allowed; backed up before the first",
                        (false, true, _) | (false, _, true) => "Read-only",
                        (false, false, false) => "A copy, read-only",
                    }),
            )
            .child(div().flex_none().child("·"))
            .child(div().flex_1().min_w_0().truncate().child(if self.busy {
                "Working…".to_string()
            } else {
                rows_text(n, self.done, self.took)
            }))
            .when(shown, |d| {
                d.child(div().mr_1().child("Export to Downloads:"))
                    .children(
                        [
                            ("CSV", Format::Csv),
                            ("JSON", Format::Json),
                            ("SQL", Format::Sql),
                        ]
                        .into_iter()
                        .map(|(words, f)| {
                            div()
                                .id(words)
                                .named(
                                    gpui::Role::Button,
                                    format!("Export to Downloads as {words}"),
                                )
                                .reached()
                                .px_1p5()
                                .h(px(20.))
                                .flex()
                                .items_center()
                                .rounded(crate::theme::size::r6())
                                .text_color(t.text)
                                .hover(|s| s.bg(t.hover))
                                .child(words)
                                .on_click(cx.listener(move |this, _, _, cx| this.export(f, cx)))
                        }),
                    )
            })
    }

    /// Rows, Structure and Diagram; a new row and NULL while changing a cell; between what the pane
    /// is dragged by, when it isn't alone in its tab, and Close.
    fn tabs_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let tab = |id: &'static str, which: Tab, words: &'static str, cx: &mut Context<Self>| {
            let on = self.tab == which;
            div()
                .id(id)
                .named(gpui::Role::Tab, words)
                .reached()
                .aria_selected(on)
                .px_2()
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(crate::theme::size::r6())
                .border_1()
                .border_color(if on { t.accent } else { t.line })
                .when(on, |d| d.bg(t.selected))
                .child(words)
                .on_click(cx.listener(move |this, _, _, cx| this.set_tab(which, cx)))
        };
        let grip = self.place.map(|(at, pane)| {
            crate::app::pane_grip(pane, self.name().into(), t)
                .debug_selector(move || format!("grip-pane-{at}"))
        });
        let (id, close) = match self.place {
            Some((at, _)) => (format!("close-pane-{at}"), "Close the database's pane"),
            None => ("db-close".into(), "Close the database"),
        };
        let close = div().debug_selector(move || id).child(icon_button(
            "db-close",
            Icon::Close,
            close,
            true,
            t,
            cx.listener(|this, _, _, cx| this.close(cx)),
        ));
        // In a narrow pane what's between the two takes a second line.
        let parts = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(tab("db-tab-rows", Tab::Rows, "Rows", cx))
            .child(tab("db-tab-structure", Tab::Structure, "Structure", cx))
            .child(tab("db-tab-diagram", Tab::Diagram, "Diagram", cx))
            .when_some(self.script.as_ref(), |d, s| {
                let ed = s.ed.read(cx);
                let name = format!(
                    "{}{}",
                    ferry_core::device::basename(&s.path),
                    if ed.is_dirty(cx) { " •" } else { "" }
                );
                // A line sets the script apart from the table's tabs.
                d.child(div().flex_none().w(px(1.)).h(px(16.)).mx_1().bg(t.line))
                    .child(
                        div()
                            .group("db-script")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(tab("db-tab-script", Tab::Script, "", cx).child(name))
                            .child(icon_button(
                                "db-script-run",
                                Icon::Play,
                                format!(
                                    "Run the statement at the cursor, or the part selected ({})",
                                    crate::keys::shown("ctrl-enter")
                                ),
                                true,
                                t,
                                cx.listener(|this, _, _, cx| this.run_script(cx)),
                            ))
                            .child(icon_button(
                                "db-script-format",
                                Icon::Format,
                                "Format: lay out the SQL selected, or all of it, a clause a line",
                                true,
                                t,
                                cx.listener(|this, _, _, cx| this.format_script(cx)),
                            ))
                            // Shown while the pointer is over the script's tab, as the files' tabs'
                            // close buttons are; its place is kept, so nothing moves.
                            .child(
                                div()
                                    .opacity(0.)
                                    .group_hover("db-script", |s| s.opacity(1.))
                                    .child(icon_button(
                                        "db-script-close",
                                        Icon::Close,
                                        "Close the script",
                                        true,
                                        t,
                                        cx.listener(|this, _, _, cx| {
                                            let dirty = this
                                                .script
                                                .as_ref()
                                                .is_some_and(|s| s.ed.read(cx).is_dirty(cx));
                                            if dirty {
                                                this.note = Some((
                                                "The script has changes not saved: ⌘S saves them."
                                                    .into(),
                                                true,
                                            ));
                                                cx.notify();
                                            } else {
                                                this.close_script(cx)
                                            }
                                        }),
                                    )),
                            ),
                    )
            })
            .child(div().flex_1())
            .when(self.editing.is_some(), |d| {
                d.child(icon_button(
                    "db-null",
                    Icon::Null,
                    "Make it NULL",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.set_null(cx)),
                ))
            })
            .when(self.can_edit(), |d| {
                d.child(icon_button(
                    "db-add",
                    Icon::RowPlus,
                    "New row",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.add_row(cx)),
                ))
            })
            .when(self.table.is_some() && self.tab == Tab::Rows, |d| {
                d.when_some(self.counted.clone(), |d, c| {
                    d.child(div().text_xs().text_color(t.muted).child(match c {
                        Ok(n) => format!(
                            "{} row{} in all",
                            crate::pane::grouped(n),
                            if n == 1 { "" } else { "s" }
                        ),
                        Err(e) => e,
                    }))
                })
                .child(
                    div()
                        .id("db-count-tip")
                        .child(word_button(
                            "db-count",
                            None,
                            if self.counting {
                                "Counting…"
                            } else {
                                "Count rows"
                            },
                            false,
                            t,
                            cx.listener(|this, _, _, cx| this.count_rows(cx)),
                        ))
                        .tooltip(|_, cx| {
                            crate::widgets::Tip::view(
                                "Count every row (reads the whole table)".into(),
                                cx,
                            )
                        }),
                )
            })
            .when(self.on_computer && self.index.is_some(), |d| {
                d.child(icon_button(
                    "db-keep",
                    Icon::Pin,
                    if self.kept {
                        "Delete the unpacked copy kept in Ferry's cache: the index is unpacked \
                         at each open again"
                    } else {
                        "Keep the unpacked copy in Ferry's cache, so this index opens at once \
                         until it changes"
                    },
                    !self.busy,
                    t,
                    cx.listener(|this, _, _, cx| this.keep_unpacked(cx)),
                ))
            })
            .when(
                self.on_computer && !self.server && !reads_only(&self.path),
                |d| {
                    let allow = self.allow;
                    d.child(icon_button(
                        "db-allow",
                        if allow { Icon::Unlock } else { Icon::Lock },
                        if allow {
                            "Make read-only: open it again so nothing in it can be changed"
                        } else {
                            "Allow changes: open it again for changes; the file is backed up \
                         before the first"
                        },
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.connect(!allow, cx)),
                    ))
                },
            );
        // As high as the address bar beside it.
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .min_h(px(36.))
            .pl_3()
            .pr_2()
            .py_1()
            .border_b_1()
            .border_color(t.line)
            .when(grip.is_some(), |d| d.pl_1())
            .children(grip)
            .child(parts)
            .child(close)
    }

    /// Keeps the index's unpacked copy in Ferry's cache, so it opens at once next time, or
    /// deletes it.
    fn keep_unpacked(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.index.clone() else {
            return;
        };
        let on = !self.kept;
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { index.keep(on) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.note = Some(match got {
                    Ok(Some(len)) => {
                        this.kept = true;
                        (
                            format!(
                                "Kept the unpacked copy ({}) in Ferry's cache: this index opens \
                                 at once until it changes, when it's unpacked and kept again.",
                                crate::folder::human_size(len)
                            ),
                            false,
                        )
                    }
                    Ok(None) => {
                        this.kept = false;
                        (
                            "Deleted the unpacked copy: the index is unpacked at each open again."
                                .into(),
                            false,
                        )
                    }
                    Err(e) => (e, true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Closes the database, as its × does: not while a script has changes not saved, which
    /// are shown instead.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.unsaved(cx) {
            self.show_unsaved(cx);
            self.note = Some((
                "The script has changes not saved: ⌘S saves them.".into(),
                true,
            ));
            cx.notify();
        } else {
            cx.emit(DbEvent::Close)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_as_shown() {
        assert_eq!(shown(&Cell::Null), "NULL");
        assert_eq!(shown(&Cell::int(5)), "5");
        assert_eq!(shown(&Cell::Bytes { len: 3, mime: None }), "(3 bytes)");
        assert!(opens("a.SQLite") && !opens("a.txt"));
        assert!(opens("a.Parquet") && !opens("parquet"));
        assert!(reads_only("/a.parquet") && !reads_only("/a.sqlite"));
        assert!(driver_reads_only(PARQUET) && !driver_reads_only("sqlite"));
    }

    #[test]
    fn the_row_count_says_how_long_the_query_took() {
        let ms = std::time::Duration::from_millis;
        assert_eq!(rows_text(1, true, Some(ms(8))), "1 row in 8 ms");
        assert_eq!(rows_text(1200, true, None), "1,200 rows");
        assert_eq!(
            rows_text(500, false, Some(ms(1234))),
            "500 rows so far; the first came in 1.2 s"
        );
        assert_eq!(rows_text(0, false, None), "0 rows so far");
    }
}
