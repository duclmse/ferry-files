//! Lua scripts run on the files picked in a pane (Run script ▸ in the context menu), through mlua
//! with Lua 5.4 built in: those in the app's scripts folder, and the files and folders added in
//! Settings > Scripts. A UI runs `run_file` off its own thread, shows what `tick` gets, and puts
//! a script's questions to the user through an `asker`, sending the answers to `answer`.
//!
//! Scripts in folders inside the scripts folder show in Run script as submenus, one a folder.
//! A script takes code kept in other files with `require` (`scripts/modules.rs`).
//!
//! A script sees only what `ferry` gives it: no `io`, `os` or `package`, so every change it makes
//! goes through `Device::write`, `Device::remove` and the rest, and is checked and backed up like
//! any other. A database it opens to change goes through the Databases view's session, backed up
//! first (`scripts/db.rs`). A book is changed in memory, and written when the script saves it
//! (`scripts/epub.rs`). It searches through `scripts/search.rs`. It runs on a thread of its own, and Stop ends it at its next few instructions.

use crate::device::{self, Device, Entry};
use mlua::{HookTriggers, IntoLuaMulti, Lua, LuaOptions, StdLib, Table, Value, VmState};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

mod api;
mod config;
mod db;
mod epub;
mod files;
mod modules;
pub mod rules;
mod search;
pub mod service;
mod state;
#[cfg(test)]
mod tests;
mod trial;
mod zipping;

use api::*;
use files::*;
pub use search::{Searched, Shown};
use trial::*;

/// Set to stop the script running.
static STOP: AtomicBool = AtomicBool::new(false);
/// Whether a script is running: one at a time.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Most memory a script may take.
const MEMORY: usize = 512 * 1024 * 1024;

/// Takes from `lua` what its base library (which every Lua has) reads files with: `dofile` and
/// `loadfile` go, and `load` reads only text, as precompiled chunks can break the VM.
pub(crate) fn without_files(lua: &Lua) -> mlua::Result<()> {
    lua.load(
        "dofile, loadfile = nil, nil
         local load = load
         _G.load = function(chunk, name, _, env) return load(chunk, name, 't', env) end",
    )
    .set_name("=sandbox")
    .exec()
}

/// Biggest file `ferry.read` reads.
const READ_MAX: u64 = 64 * 1024 * 1024;
/// Lines of output kept: the last ones.
const OUTPUT_MAX: usize = 2000;

/// Written to the scripts folder when it's made, to start from.
const EXAMPLE: &str = r#"-- Lists the files picked (or the folder's), with their sizes. Changes nothing.
--
-- Scripts are Lua 5.4, run from Run script in the right-click menu. The first comment line
-- is what Settings > Scripts says about the script. "Scripting guide.md", next to this file,
-- says everything `ferry` gives a script: reading, making, writing, copying, moving and
-- deleting files and folders, each change checked and backed up like any other.

local items = ferry.items
if #items == 0 then
  for _, e in ipairs(ferry.list(ferry.dir)) do
    if not e.dir then items[#items + 1] = e.path end
  end
end
for _, path in ipairs(items) do
  local e = ferry.stat(path)
  if e and not e.dir then
    print(e.name .. "  " .. e.size .. " bytes")
  end
end
"#;

/// The guide to scripting (docs/scripting.md), kept in the scripts folder as GUIDE_NAME.
const GUIDE: &str = include_str!("../../../docs/scripting.md");
const GUIDE_NAME: &str = "Scripting guide.md";

/// The scripts folder: `folder` (an app path) when Settings > Scripts has another, else the app's.
fn folder_or_default(folder: Option<&str>) -> Result<std::path::PathBuf, String> {
    match folder.filter(|f| !f.is_empty()) {
        Some(f) => {
            let at = crate::platform::native(f);
            if at.is_dir() {
                Ok(at)
            } else {
                Err(format!(
                    "The scripts folder {} isn't there. Pick another in Settings > Scripts.",
                    at.display()
                ))
            }
        }
        None => dir(),
    }
}

/// The app's scripts folder, made (with the example in it) the first time it's asked for. The
/// guide in it is the app's: written again when it isn't this version's. (A folder picked in
/// Settings instead gets neither: it's the user's.)
fn dir() -> Result<std::path::PathBuf, String> {
    let dir = crate::platform::scripts_dir();
    if !dir.is_dir() {
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Can't make the scripts folder {}: {e}", dir.display()))?;
        let _ = std::fs::write(dir.join("list sizes.lua"), EXAMPLE);
    }
    let guide = dir.join(GUIDE_NAME);
    if std::fs::read_to_string(&guide).ok().as_deref() != Some(GUIDE) {
        let _ = std::fs::write(&guide, GUIDE);
    }
    Ok(dir)
}

/// The scripting guide in the scripts folder, as an app path, to open in the editor.
pub fn guide() -> Result<String, String> {
    Ok(crate::platform::app_path(&dir()?.join(GUIDE_NAME)))
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct ScriptInfo {
    /// The file's name without ".lua".
    pub name: String,
    /// The file, as an app path.
    pub path: String,
    /// Its first comment line.
    pub about: String,
    /// The folders it's in inside the scripts folder (or the place it was found in), with `/`:
    /// "" when it's in that folder itself, "comics/old" two folders in. Run script shows each
    /// folder as a submenu.
    pub folder: String,
    /// The scripts folder or place it was found in, as an app path: `require` looks for modules
    /// up to there.
    pub root: String,
    /// What its `--@menu` lines say it's for: Run script offers it only for those (`fits`).
    pub menu: Vec<String>,
    /// Its `--@on` lines, as written: the rules it can be (`rules`).
    pub on: Vec<String>,
    /// Its `--@if` lines, as written: what each of its rules waits for before it runs
    /// (`rules::Condition`).
    pub when: Vec<String>,
    /// Its `--@column` line's name: a column of the panes, filled in by its `column` function.
    pub column: Option<String>,
}

impl ScriptInfo {
    /// Its name with the folders it's in, for a list of every script: "comics/convert".
    pub fn full_name(&self) -> String {
        if self.folder.is_empty() {
            self.name.clone()
        } else {
            format!("{}/{}", self.folder, self.name)
        }
    }

    /// Whether Run script offers it for `picked` (names, and whether each is a folder): always,
    /// unless its `--@menu` lines name what it's for. `nothing` is for no pick, `folders` and
    /// `files` for either kind, a pattern (`*.cbz`) for files by name; every item picked must
    /// fit one of them.
    pub fn fits(&self, picked: &[(String, bool)]) -> bool {
        if self.menu.is_empty() {
            return true;
        }
        if picked.is_empty() {
            return self.menu.iter().any(|m| m == "nothing");
        }
        let globs: Vec<Vec<char>> = self
            .menu
            .iter()
            .filter(|m| !matches!(m.as_str(), "nothing" | "folders" | "files"))
            .map(|m| m.to_lowercase().chars().collect())
            .collect();
        picked.iter().all(|(name, dir)| {
            let name: Vec<char> = name.to_lowercase().chars().collect();
            if *dir {
                self.menu.iter().any(|m| m == "folders")
            } else {
                self.menu.iter().any(|m| m == "files")
                    || globs.iter().any(|g| crate::find::glob(g, &name))
            }
        })
    }
}

/// What a script's header says of it: the `--@` lines of the comments it starts with.
#[derive(Default, Debug, PartialEq)]
struct Header {
    menu: Vec<String>,
    on: Vec<String>,
    when: Vec<String>,
    column: Option<String>,
}

fn header(src: &str) -> Header {
    let mut h = Header::default();
    for line in src.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        let Some(c) = line.strip_prefix("--") else {
            break;
        };
        let Some(c) = c.trim().strip_prefix('@') else {
            continue;
        };
        let (key, rest) = c.split_once(char::is_whitespace).unwrap_or((c, ""));
        let rest = rest.trim();
        match key {
            "menu" => h.menu.extend(rules::words(rest)),
            "on" if !rest.is_empty() => h.on.push(rest.to_string()),
            "if" if !rest.is_empty() => h.when.push(rest.to_string()),
            "column" => h.column = rules::words(rest).into_iter().next(),
            _ => {}
        }
    }
    h
}

/// How many folders deep scripts are looked for in a scripts folder.
const FOLDERS_DEEP: usize = 8;
/// Most folders looked in for scripts in one scripts folder or place, so one with a big tree in
/// it doesn't hold the menu up.
const FOLDERS_MAX: usize = 1000;

/// The first `--` comment of a script, if it starts with one.
fn about(src: &str) -> String {
    src.lines()
        .next()
        .and_then(|l| l.trim().strip_prefix("--"))
        .map(|l| l.trim().to_string())
        .unwrap_or_default()
}

/// The script at `path`, when it's a .lua file: `folder` and `root` say where it was found.
fn info(path: &std::path::Path, folder: &str, root: &std::path::Path) -> Option<ScriptInfo> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let stem = name.strip_suffix(".lua")?.to_string();
    if !path.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let h = header(&text);
    Some(ScriptInfo {
        name: stem,
        path: crate::platform::app_path(path),
        about: about(&text),
        folder: folder.to_string(),
        root: crate::platform::app_path(root),
        menu: h.menu,
        on: h.on,
        when: h.when,
        column: h.column,
    })
}

/// The scripts in folder `at` and the folders in it, `folder` being where `at` is in `root`. A
/// folder called `lib` holds modules for `require`, not scripts; hidden ones (".git") are left
/// out too. `left` counts down the folders that may still be looked in.
fn scripts_in(
    at: &std::path::Path,
    folder: &str,
    root: &std::path::Path,
    left: &mut usize,
    out: &mut Vec<ScriptInfo>,
) {
    if *left == 0 {
        return;
    }
    *left -= 1;
    let mut subs = vec![];
    for e in std::fs::read_dir(at).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        if path.is_dir() {
            let deep = folder.split('/').filter(|p| !p.is_empty()).count();
            if !name.eq_ignore_ascii_case("lib") && deep < FOLDERS_DEEP {
                subs.push((path, name));
            }
        } else {
            out.extend(info(&path, folder, root));
        }
    }
    for (path, name) in subs {
        let inner = if folder.is_empty() {
            name
        } else {
            format!("{folder}/{name}")
        };
        scripts_in(&path, &inner, root, left, out);
    }
}

/// The scripts in the scripts folder (`folder`, or the app's), then in `places` (app paths of .lua files, and of folders
/// whose .lua files are taken), each once, by folder then name. Scripts in folders inside a
/// folder are taken too, each with the folders it's in.
pub fn list(places: &[String], folder: Option<&str>) -> Result<Vec<ScriptInfo>, String> {
    {
        let mut found: Vec<ScriptInfo> = vec![];
        let folders = std::iter::once(folder_or_default(folder)?)
            .chain(places.iter().map(|p| crate::platform::native(p)));
        for at in folders {
            if at.is_dir() {
                let mut left = FOLDERS_MAX;
                scripts_in(&at, "", &at, &mut left, &mut found);
            } else if let Some(root) = at.parent() {
                found.extend(info(&at, "", root));
            }
        }
        let mut seen = HashSet::new();
        found.retain(|s| seen.insert(s.path.clone()));
        found.sort_by(|a, b| {
            a.folder
                .to_lowercase()
                .cmp(&b.folder.to_lowercase())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.path.cmp(&b.path))
        });
        Ok(found)
    }
}

/// Makes script `name` (".lua" added) in the scripts folder (`folder`, or the app's), to start writing; returns its app
/// path. Refuses a name that's taken.
pub fn new_script(name: &str, folder: Option<&str>) -> Result<String, String> {
    {
        let name = name.trim().trim_end_matches(".lua").trim().to_string();
        if name.is_empty() || name.contains(['/', '\\', ':']) || name.starts_with('.') {
            return Err("Give the script a name, without / \\ or : in it.".into());
        }
        let path = folder_or_default(folder)?.join(format!("{name}.lua"));
        if path.exists() {
            return Err(format!("There's already a script called {name}."));
        }
        let start = "-- What this script does, in a line (shown in Settings > Scripts).\n\n\
                     -- ferry.items: the paths picked; ferry.dir: the folder. See \"list sizes.lua\" for the rest.\n\
                     for _, path in ipairs(ferry.items) do\n  print(path)\nend\n";
        std::fs::write(&path, start).map_err(|e| format!("Can't make {}: {e}", path.display()))?;
        Ok(crate::platform::app_path(&path))
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct ScriptReport {
    /// What it printed.
    pub output: Vec<String>,
    /// Why it stopped early: its error, or Stop.
    pub error: Option<String>,
    /// How many files and folders it wrote, made, renamed or removed.
    pub changed: u32,
    /// The lists it asked to show (`ferry.show`), each for a tab of its own.
    pub shows: Vec<Shown>,
    /// What it asked to tell (`ferry.notify`).
    pub notices: Vec<Notice>,
    /// Its answer to the rule that ran it before a delete or on a name taken.
    pub reply: Option<Reply>,
}

/// A note a script asked the app to tell, and the files it's about (to open from it).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    pub paths: Vec<String>,
}

/// What a script run by a rule answered.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub enum Reply {
    /// Don't delete (`ferry.refuse`), and why.
    Refuse(String),
    /// Give the file this name instead (`ferry.rename_to`).
    RenameTo(String),
}

/// How a run differs from Run script's: what started it and where it keeps what it saves.
#[derive(Default, Clone)]
struct Extra {
    /// The rule's event, `ferry.event`.
    event: Option<rules::Event>,
    /// For `column`: the items to call the script's `column` function on.
    column: Option<Vec<Entry>>,
}

/// What a run told beside its output.
#[derive(Default)]
struct Said {
    notices: Mutex<Vec<Notice>>,
    reply: Mutex<Option<Reply>>,
    column: Mutex<Vec<String>>,
}

/// What a script runs on.
#[derive(Clone)]
pub struct On {
    pub dev: Arc<Device>,
    /// The pane's folder.
    pub dir: String,
    /// The paths picked in it; all of a search's results when none of them was.
    pub items: Vec<String>,
    /// The search `items` are results of.
    pub searched: Option<Searched>,
}

impl On {
    /// The folder the script is told of: none for results from anywhere, as the pane's folder is
    /// then one nobody sees.
    fn folder(&self) -> Option<&str> {
        match &self.searched {
            Some(s) => s.dir.as_deref(),
            None => Some(&self.dir),
        }
    }
}

/// What a script printed since the last of these, and how much it has changed so far: sent as
/// the "script" event while it runs.
#[derive(Serialize, Clone, Debug)]
pub struct ScriptProgress {
    pub lines: Vec<String>,
    pub changed: u32,
}

/// Puts a script's question to the user (`text`; with `confirm`, to answer yes or no; else to
/// type an answer, starting from `default`) and waits: Some(answer), None when they cancel or
/// say no. An error when the script is stopped meanwhile.
pub type Asker =
    Arc<dyn Fn(String, Option<String>, bool) -> Result<Option<String>, String> + Send + Sync>;

/// A script's question, for the UI to put to the user and `answer`.
#[derive(Serialize, Clone, Debug)]
pub struct Question {
    pub id: u32,
    pub text: String,
    pub default: Option<String>,
    pub confirm: bool,
}

/// The question waiting for an answer, and where `script_answer` sends it.
static WAITING: Mutex<Option<(u32, std::sync::mpsc::Sender<Option<String>>)>> = Mutex::new(None);

/// The user's answer to the script's question `id`: None for Cancel (or No).
pub fn answer(id: u32, answer: Option<String>) {
    let mut w = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    if w.as_ref().is_some_and(|(at, _)| *at == id) {
        if let Some((_, tx)) = w.take() {
            let _ = tx.send(answer);
        }
    }
}

/// Asks through the UI: `put` shows the question, then this waits for `answer`, or Stop.
pub fn asker(put: impl Fn(Question) + Send + Sync + 'static) -> Asker {
    Arc::new(move |text, default, confirm| {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, tx));
        put(Question {
            id,
            text,
            default,
            confirm,
        });
        let got = loop {
            match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(a) => break Ok(a),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if STOP.load(Ordering::SeqCst) => {
                    break Err("Stopped.".to_string())
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break Ok(None),
            }
        };
        let mut w = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        if w.as_ref().is_some_and(|(at, _)| *at == id) {
            *w = None;
        }
        got
    })
}

/// How often a running script's new lines are sent.
const TICK: std::time::Duration = std::time::Duration::from_millis(250);

/// Runs the script at `script` (an app path of a .lua file on this computer) on `on`. With `trial`, nothing is changed: each change it would make is a line
/// of its output instead. `tick` gets what it prints while it runs. `root` is the scripts folder
/// it was found in (its `ScriptInfo::root`): `require` looks for modules up to there; None, in
/// the script's own folder only. Slow: on a thread of its own.
pub fn run_file(
    on: &On,
    script: &str,
    root: Option<&str>,
    trial: bool,
    tick: &(dyn Fn(ScriptProgress) + Sync),
    ask: Asker,
) -> Result<ScriptReport, String> {
    let path = crate::platform::native(script);
    let Some(s) = path.parent().and_then(|p| info(&path, "", p)) else {
        return Err(format!(
            "{} isn't a Lua script (a .lua file) any more.",
            path.display()
        ));
    };
    let name = s.name;
    let code = std::fs::read_to_string(&path)
        .map_err(|e| format!("Can't read the script {}: {e}", path.display()))?;
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A script is already running. Stop it first.".into());
    }
    STOP.store(false, Ordering::SeqCst);
    let root = root.map(crate::platform::native);
    let modules = modules::Modules::of(&path, root.as_deref());
    let saved = state::Saved::of(&path);
    let r = run_ext(
        on,
        &name,
        &code,
        modules,
        &STOP,
        trial,
        tick,
        ask,
        &Extra::default(),
        &saved,
    );
    RUNNING.store(false, Ordering::SeqCst);
    Ok(r.0)
}

/// Stops the script running, if any.
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
}

/// What a script prints: the last OUTPUT_MAX lines, and how many it has printed in all.
#[derive(Default)]
struct Out {
    lines: Mutex<std::collections::VecDeque<String>>,
    printed: std::sync::atomic::AtomicU64,
}

impl Out {
    fn push(&self, line: String) {
        let mut o = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        o.push_back(line);
        if o.len() > OUTPUT_MAX {
            o.pop_front();
        }
        self.printed.fetch_add(1, Ordering::Relaxed);
    }

    /// The lines printed after the first `seen`, of those still kept.
    fn since(&self, seen: u64) -> (Vec<String>, u64) {
        let o = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        let printed = self.printed.load(Ordering::Relaxed);
        let new = ((printed - seen) as usize).min(o.len());
        (o.iter().skip(o.len() - new).cloned().collect(), printed)
    }
}

/// Runs `code` with `ferry` set up for `on`, until it ends or `stop` is set; with `trial`,
/// without changing anything. `tick` gets what it prints as it goes, every TICK.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn run(
    on: &On,
    name: &str,
    code: &str,
    modules: Option<modules::Modules>,
    stop: &'static AtomicBool,
    trial: bool,
    tick: &(dyn Fn(ScriptProgress) + Sync),
    ask: Asker,
) -> ScriptReport {
    let none = state::Saved::none();
    let extra = Extra::default();
    run_ext(
        on, name, code, modules, stop, trial, tick, ask, &extra, &none,
    )
    .0
}

/// `run`, for a rule's event or a column, keeping what it saves in `saved`; also what its
/// `column` function gave.
#[allow(clippy::too_many_arguments)]
fn run_ext(
    on: &On,
    name: &str,
    code: &str,
    modules: Option<modules::Modules>,
    stop: &'static AtomicBool,
    trial: bool,
    tick: &(dyn Fn(ScriptProgress) + Sync),
    ask: Asker,
    extra: &Extra,
    saved: &state::Saved,
) -> (ScriptReport, Vec<String>) {
    let said = Arc::new(Said::default());
    let output = Arc::new(Out::default());
    let changed = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let shows = search::Shows::default();
    let done = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            let (mut seen, mut was) = (0, 0);
            while !done.load(Ordering::Relaxed) {
                // In short sleeps, so a script that ends quickly isn't kept waiting.
                let start = std::time::Instant::now();
                while start.elapsed() < TICK && !done.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                let (lines, printed) = output.since(seen);
                let n = changed.load(Ordering::Relaxed);
                if printed != seen || n != was {
                    (seen, was) = (printed, n);
                    tick(ScriptProgress { lines, changed: n });
                }
            }
        });
        let r = lua_run(
            on, name, code, modules, stop, trial, &output, &changed, ask, &shows, extra, saved,
            &said,
        );
        done.store(true, Ordering::Relaxed);
        r
    });
    let output = std::mem::take(&mut *output.lines.lock().unwrap_or_else(|e| e.into_inner()));
    let shows = std::mem::take(&mut *shows.lock().unwrap_or_else(|e| e.into_inner()));
    let notices = std::mem::take(&mut *said.notices.lock().unwrap_or_else(|e| e.into_inner()));
    let column = std::mem::take(&mut *said.column.lock().unwrap_or_else(|e| e.into_inner()));
    let reply = said.reply.lock().unwrap_or_else(|e| e.into_inner()).take();
    let report = ScriptReport {
        output: output.into(),
        error: result.err().map(|e| plain_error(&e)),
        changed: changed.load(Ordering::Relaxed),
        shows,
        notices,
        reply,
    };
    (report, column)
}

#[allow(clippy::too_many_arguments)]
fn lua_run(
    on: &On,
    name: &str,
    code: &str,
    modules: Option<modules::Modules>,
    stop: &'static AtomicBool,
    trial: bool,
    output: &Arc<Out>,
    changed: &Changed,
    ask: Asker,
    shows: &search::Shows,
    extra: &Extra,
    saved: &state::Saved,
    said: &Arc<Said>,
) -> mlua::Result<()> {
    {
        let dev = &on.dev;
        let libs = StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE;
        let lua = Lua::new_with(libs, LuaOptions::default())?;
        lua.set_memory_limit(MEMORY)?;
        without_files(&lua)?;
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(10_000),
            move |_, _| {
                if stop.load(Ordering::Relaxed) {
                    Err(mlua::Error::runtime("Stopped."))
                } else {
                    Ok(VmState::Continue)
                }
            },
        )?;
        let pretend = trial.then(|| {
            Arc::new(Pretend {
                dev: dev.clone(),
                dir: on.dir.clone(),
                t: Mutex::default(),
                out: output.clone(),
                changed: changed.clone(),
            })
        });
        let dbs = Arc::new(db::Ctx {
            dev: dev.clone(),
            stop,
            changed: changed.clone(),
            pretend: pretend.clone(),
            ask: ask.clone(),
            opened: db::Opened::default(),
        });
        let books = Arc::new(epub::Ctx {
            dev: dev.clone(),
            changed: changed.clone(),
            pretend: pretend.clone(),
            opened: Mutex::default(),
        });
        let zips = Arc::new(zipping::Ctx {
            dev: dev.clone(),
            changed: changed.clone(),
            pretend: pretend.clone(),
            opened: Mutex::default(),
        });
        let ferry = api(
            &lua,
            on,
            changed,
            stop,
            pretend,
            ask,
            dbs.clone(),
            books.clone(),
            zips.clone(),
            shows,
        )?;
        state::add(&lua, &ferry, saved, trial, output)?;
        rules::add(&lua, &ferry, extra.event.as_ref(), said, trial, output)?;
        let g = lua.globals();
        g.set("ferry", ferry)?;
        modules::install(&lua, modules)?;
        let out = output.clone();
        g.set(
            "print",
            lua.create_function(move |_, args: mlua::Variadic<Value>| {
                out.push(args.iter().map(show).collect::<Vec<_>>().join("\t"));
                Ok(())
            })?,
        )?;
        // "@": named as a file, so errors say "name.lua:3:".
        let mut ran = lua.load(code).set_name(format!("@{name}.lua")).exec();
        if let (Ok(()), Some(items)) = (&ran, &extra.column) {
            ran = rules::column_of(&lua, items, said);
        }
        if ran.is_ok() && !trial {
            saved.save().map_err(mlua::Error::runtime)?;
        }
        for line in epub::unsaved(&books)
            .into_iter()
            .chain(zipping::unclosed(&zips))
        {
            output.push(line);
        }
        // Databases changed on a phone or server go back, whether or not the script finished:
        // what it changed is changed, as on the computer.
        match (ran, db::finish(&dbs)) {
            (ran, Ok(())) => ran,
            (Ok(()), Err(e)) => Err(mlua::Error::runtime(e)),
            (Err(ran), Err(e)) => {
                output.push(e);
                Err(ran)
            }
        }
    }
}

/// A value as `print` shows it.
fn show(v: &Value) -> String {
    match v {
        Value::Nil => "nil".into(),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.to_string_lossy().to_string(),
        Value::Error(e) => plain_error(e),
        other => format!("<{}>", other.type_name()),
    }
}

/// A script's error in a line or two: its message and where (no Rust or Lua internals).
fn plain_error(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, .. } => plain_error(cause),
        mlua::Error::RuntimeError(m) => m.lines().next().unwrap_or_default().to_string(),
        mlua::Error::MemoryError(_) => format!(
            "The script used more than {} MB of memory.",
            MEMORY / 1024 / 1024
        ),
        other => other
            .to_string()
            .lines()
            .next()
            .unwrap_or_default()
            .to_string(),
    }
}
