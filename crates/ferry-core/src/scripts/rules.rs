//! Rules: scripts run by themselves when something happens. A script says what it can be run on
//! with `--@on` lines at its top (`--@on added "~/Downloads" "*.pdf"`); each line is a rule, off
//! until the user tries it (a trial run, which changes nothing) and turns it on in Settings >
//! Scripts. A script edited after its trial stops running until it's tried again, as what was
//! tried isn't what would run.
//!
//! Rules never ask (nobody may be there to answer), run one at a time on `Runner`'s thread, at
//! most `PER_HOUR` times an hour each, and change files through `Device` like any script, so every
//! change is checked and backed up. A rule's own changes don't start rules: the folders it may
//! have changed are listed again once it's done, so what it made is already known when fsd tells
//! of it. The hooks (`deleting`, `conflict`) run as trials, so they can't change anything.

use super::*;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

/// Most runs of one rule in an hour: a rule that keeps being started is held there.
const PER_HOUR: usize = 30;
/// How long a file must keep its size and time before a rule takes it: still being written
/// (downloaded, copied in) otherwise.
const SETTLE: Duration = Duration::from_secs(2);
/// Longest a rule may run before it's stopped.
const RULE_LIMIT: Duration = Duration::from_secs(600);
/// Longest a hook may run: the delete or copy it's for waits meanwhile.
const HOOK_LIMIT: Duration = Duration::from_secs(10);
/// Longest a column's values may take, for a folder's items.
const COLUMN_LIMIT: Duration = Duration::from_secs(20);
/// Most folders whose listings are kept to tell new files from old.
const FOLDERS_KEPT: usize = 4096;
/// Most files a new folder (moved in) is looked through for, as one rule's event.
const NEW_FOLDER_MAX: usize = 2000;
/// Runs kept in the log.
const LOG_KEPT: usize = 200;

static RULE_STOP: AtomicBool = AtomicBool::new(false);
static HOOK_STOP: AtomicBool = AtomicBool::new(false);
static COLUMN_STOP: AtomicBool = AtomicBool::new(false);
/// Hooks and columns run one at a time each, as each has one stop flag.
static HOOKS: Mutex<()> = Mutex::new(());
static COLUMNS: Mutex<()> = Mutex::new(());

/// The words of `s`, split at spaces; "quoted words" keep theirs.
pub(super) fn words(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (vec![], String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// FNV-1a: the same for the same text on every run and build, as what's kept on disk is
/// compared with it.
pub(super) fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What starts a rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Files new in `folder` or a folder in it (`changed`: or changed) whose names fit `pattern`,
    /// once they stop growing.
    Files {
        folder: String,
        pattern: String,
        changed: bool,
    },
    /// A phone, disk or server connected, whose name fits `name`.
    Device { name: String },
    /// Each day at this many minutes after midnight, the computer's time; one missed while
    /// Ferry was closed runs when it starts.
    Daily { at: u32 },
    /// Every this many minutes.
    Every { minutes: u32 },
    /// At the minutes a cron schedule (`text`) names, the computer's time; one missed while no
    /// runner ran, in the day before, runs when one starts (once it has run once).
    Cron {
        text: String,
        cron: crate::cron::Cron,
    },
    /// When Ferry starts.
    Start,
    /// When fsd finds new results for `query`, looked for every `minutes`.
    Search { query: String, minutes: u32 },
    /// After files were copied or moved into `folder` (or anywhere, when empty).
    Copied { folder: String },
    /// Before files in `folder` (or anywhere) are deleted: `ferry.refuse` keeps them.
    Deleting { folder: String },
    /// When a copy's name is taken: `ferry.rename_to` gives another.
    Conflict,
}

impl Trigger {
    /// The trigger an `--@on` line says.
    pub fn parse(line: &str) -> Result<Trigger, String> {
        let w = words(line);
        let arg = |i: usize| w.get(i).map(String::as_str);
        let folder = |i: usize| -> Result<String, String> {
            match arg(i) {
                Some(f) => expand(f),
                None => Err(format!("“{line}” needs a folder.")),
            }
        };
        let optional = |i: usize| {
            arg(i)
                .map(expand)
                .transpose()
                .map(Option::unwrap_or_default)
        };
        match arg(0).unwrap_or("") {
            kind @ ("added" | "changed") => Ok(Trigger::Files {
                folder: folder(1)?,
                pattern: arg(2).unwrap_or("*").to_string(),
                changed: kind == "changed",
            }),
            "device" => Ok(Trigger::Device {
                name: arg(1).unwrap_or("*").to_string(),
            }),
            "daily" => {
                let at = arg(1).and_then(|t| {
                    let (h, m) = t.split_once(':')?;
                    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
                    (h < 24 && m < 60).then_some(h * 60 + m)
                });
                at.map(|at| Trigger::Daily { at })
                    .ok_or_else(|| format!("“{line}”: give the time as 09:30."))
            }
            "every" => Ok(Trigger::Every {
                minutes: minutes(arg(1), line)?,
            }),
            "cron" => {
                // Quoted ("0 9 * * mon-fri") or not: the rest of the line.
                let text = w[1..].join(" ");
                if text.trim().is_empty() {
                    return Err(format!(
                        "“{line}” needs a schedule, as cron \"0 9 * * mon-fri\"."
                    ));
                }
                let cron =
                    crate::cron::Cron::parse(&text).map_err(|e| format!("“{line}”: {e}."))?;
                Ok(Trigger::Cron { text, cron })
            }
            "start" => Ok(Trigger::Start),
            "search" => {
                let query = arg(1)
                    .filter(|q| !q.trim().is_empty())
                    .ok_or_else(|| format!("“{line}” needs a search, in quotes."))?;
                let minutes = match (arg(2), arg(3)) {
                    (None, _) => 10,
                    (Some("every"), at) => minutes(at, line)?,
                    _ => return Err(format!("“{line}”: after the search, only every 10m.")),
                };
                Ok(Trigger::Search {
                    query: query.to_string(),
                    minutes,
                })
            }
            "copied" => Ok(Trigger::Copied {
                folder: optional(1)?,
            }),
            "deleting" => Ok(Trigger::Deleting {
                folder: optional(1)?,
            }),
            "conflict" => Ok(Trigger::Conflict),
            other => Err(format!(
                "There's no rule “{other}”: added, changed, device, daily, every, cron, start, \
                 search, copied, deleting or conflict."
            )),
        }
    }

    /// Its event's kind, `ferry.event.kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            Trigger::Files { changed: false, .. } => "added",
            Trigger::Files { changed: true, .. } => "changed",
            Trigger::Device { .. } => "device",
            Trigger::Daily { .. } => "daily",
            Trigger::Every { .. } => "every",
            Trigger::Cron { .. } => "cron",
            Trigger::Start => "start",
            Trigger::Search { .. } => "search",
            Trigger::Copied { .. } => "copied",
            Trigger::Deleting { .. } => "deleting",
            Trigger::Conflict => "conflict",
        }
    }

    /// Whether it runs while a delete or copy waits for it (as a trial).
    pub fn is_hook(&self) -> bool {
        matches!(self, Trigger::Deleting { .. } | Trigger::Conflict)
    }
}

/// The last minute up to `now`, in the day before it, that `cron` names, as a Unix time: a rule
/// is due when it last ran before then. A day back, so a schedule missed while no runner ran
/// still runs once, as `daily` does, and an old one doesn't.
fn cron_due(cron: &crate::cron::Cron, now: chrono::DateTime<chrono::Local>) -> Option<i64> {
    use chrono::{Datelike, Timelike};
    let start = now.with_second(0)?.with_nanosecond(0)?;
    (0..=24 * 60).find_map(|back| {
        let t = start - chrono::Duration::minutes(back);
        cron.matches(
            t.minute(),
            t.hour(),
            t.day(),
            t.month(),
            t.weekday().num_days_from_sunday(),
        )
        .then(|| t.timestamp())
    })
}

/// "30m", "2h" as minutes: at least one.
fn minutes(w: Option<&str>, line: &str) -> Result<u32, String> {
    let bad = || format!("“{line}”: give how often as 30m or 2h.");
    let w = w.ok_or_else(bad)?;
    let (n, unit) = w.split_at(w.find(|c: char| !c.is_ascii_digit()).unwrap_or(w.len()));
    let n: u32 = n.parse().map_err(|_| bad())?;
    let m = match unit {
        "m" | "" => n,
        "h" => n.saturating_mul(60),
        _ => return Err(bad()),
    };
    if m == 0 {
        return Err(bad());
    }
    Ok(m)
}

/// A rule's folder as an app path: `~` is the home folder; anything else must be whole.
fn expand(f: &str) -> Result<String, String> {
    let home = || dirs::home_dir().map(|h| crate::platform::app_path(&h));
    let at = match f.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", home().ok_or("There's no home folder for ~.")?)
        }
        _ => f.to_string(),
    };
    if !at.starts_with('/') {
        return Err(format!(
            "“{f}”: give the whole folder (/Users/me/Downloads or ~/Downloads)."
        ));
    }
    let trimmed = at.trim_end_matches('/');
    Ok(if trimmed.is_empty() {
        "/".into()
    } else {
        trimmed.into()
    })
}

/// Whether `path` is `folder` or in it; anywhere when `folder` is empty.
fn under(path: &str, folder: &str) -> bool {
    folder.is_empty()
        || folder == "/"
        || path == folder
        || path
            .strip_prefix(folder)
            .is_some_and(|r| r.starts_with('/'))
}

fn fits(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    crate::find::glob(&p, &n)
}

/// Names that are files still being made: a browser's download, an editor's spare copy.
fn unfinished(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with('.')
        || n.starts_with("~$")
        || [
            ".part",
            ".crdownload",
            ".download",
            ".tmp",
            ".partial",
            ".opdownload",
        ]
        .iter()
        .any(|x| n.ends_with(x))
}

/// What started a rule's run: `ferry.event`.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Event {
    /// The trigger's kind: "added", "device", "daily"...
    pub kind: String,
    /// The `--@on` line.
    pub rule: String,
    /// The files it's about: new, copied or about to be deleted.
    pub paths: Vec<String>,
    /// The rule's folder, or a device's.
    pub folder: Option<String>,
    /// The device's name.
    pub device: Option<String>,
    /// A search rule's search.
    pub query: Option<String>,
    /// For a name taken: the name, and the file being copied.
    pub name: Option<String>,
    pub from: Option<String>,
}

/// Adds the rule functions to `ferry`: `event`, `notify`, `refuse` and `rename_to`.
pub(super) fn add(
    lua: &Lua,
    ferry: &Table,
    event: Option<&Event>,
    said: &Arc<Said>,
    trial: bool,
    out: &Arc<Out>,
) -> mlua::Result<()> {
    if let Some(e) = event {
        let t = lua.create_table()?;
        t.set("kind", e.kind.as_str())?;
        t.set("rule", e.rule.as_str())?;
        t.set(
            "paths",
            lua.create_sequence_from(e.paths.iter().map(String::as_str))?,
        )?;
        t.set("folder", e.folder.as_deref())?;
        t.set("device", e.device.as_deref())?;
        t.set("query", e.query.as_deref())?;
        t.set("name", e.name.as_deref())?;
        t.set("from", e.from.as_deref())?;
        ferry.set("event", t)?;
    }
    let raw = lua.create_table()?;
    let (s, o) = (said.clone(), out.clone());
    raw.set(
        "notify",
        func(lua, move |_, (text, about): (String, Option<Value>)| {
            let paths = match about {
                None | Some(Value::Nil) => vec![],
                Some(v) => paths(v, "ferry.notify")?,
            };
            if trial {
                o.push(format!("Would tell: {text}"));
                return Ok(());
            }
            let mut n = s.notices.lock().unwrap_or_else(|e| e.into_inner());
            if n.len() >= 20 {
                return Err(fail("A script may tell at most 20 things a run."));
            }
            n.push(Notice { text, paths });
            Ok(())
        })?,
    )?;
    let kind = event.map(|e| e.kind.clone()).unwrap_or_default();
    let (s, k) = (said.clone(), kind.clone());
    raw.set(
        "refuse",
        func(lua, move |_, why: String| {
            if k != "deleting" {
                return Err(fail(
                    "ferry.refuse is for a rule run before a delete (--@on deleting).",
                ));
            }
            *s.reply.lock().unwrap_or_else(|e| e.into_inner()) = Some(Reply::Refuse(why));
            Ok(())
        })?,
    )?;
    let s = said.clone();
    raw.set(
        "rename_to",
        func(lua, move |_, name: String| {
            if kind != "conflict" {
                return Err(fail(
                    "ferry.rename_to is for a rule run on a name taken (--@on conflict).",
                ));
            }
            let name = name.trim().to_string();
            if name.is_empty() || name.contains(['/', '\\', ':']) || name == "." || name == ".." {
                return Err(fail(
                    "Give ferry.rename_to a name, without / \\ or : in it.",
                ));
            }
            *s.reply.lock().unwrap_or_else(|e| e.into_inner()) = Some(Reply::RenameTo(name));
            Ok(())
        })?,
    )?;
    for pair in lift(lua, raw)?.pairs::<Value, Value>() {
        let (k, v) = pair?;
        ferry.set(k, v)?;
    }
    Ok(())
}

/// Calls the script's `column` function on each of `items`, keeping what it gives as text.
pub(super) fn column_of(lua: &Lua, items: &[Entry], said: &Said) -> mlua::Result<()> {
    let f: Value = lua.globals().get("column")?;
    let Value::Function(f) = f else {
        return Err(mlua::Error::runtime(
            "The script has --@column but no function column(item).",
        ));
    };
    let mut got = Vec::with_capacity(items.len());
    for e in items {
        let v: Value = f.call(entry(lua, e)?)?;
        got.push(match v {
            Value::Nil => String::new(),
            v => show(&v),
        });
    }
    *said.column.lock().unwrap_or_else(|e| e.into_inner()) = got;
    Ok(())
}

/// Calls `f`, setting `stop` if it takes longer than `limit`.
fn limited<R>(stop: &AtomicBool, limit: Duration, f: impl FnOnce() -> R) -> R {
    stop.store(false, Ordering::SeqCst);
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            let start = Instant::now();
            while !done.load(Ordering::Relaxed) {
                if start.elapsed() > limit {
                    stop.store(true, Ordering::SeqCst);
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let r = f();
        done.store(true, Ordering::Relaxed);
        r
    })
}

/// A rule can't ask: nobody may be there.
fn no_asking() -> Asker {
    Arc::new(|_, _, _| {
        Err("A rule can't ask: it runs by itself. Use ferry.state for settings.".into())
    })
}

/// Runs the script at `script` for `event`, as `run_file` does. `trial`: changing nothing.
#[allow(clippy::too_many_arguments)]
fn run_script(
    script: &str,
    root: &str,
    on: &On,
    extra: Extra,
    trial: bool,
    stop: &'static AtomicBool,
    limit: Duration,
) -> Result<(ScriptReport, Vec<String>), String> {
    let path = crate::platform::native(script);
    let code = std::fs::read_to_string(&path)
        .map_err(|e| format!("Can't read the script {}: {e}", path.display()))?;
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let root = crate::platform::native(root);
    let modules = modules::Modules::of(&path, Some(&root));
    let saved = state::Saved::of(&path);
    Ok(limited(stop, limit, || {
        run_ext(
            on,
            &name,
            &code,
            modules,
            stop,
            trial,
            &|_| {},
            no_asking(),
            &extra,
            &saved,
        )
    }))
}

/// Runs the script at `script` (with `--@column`) on `items`, changing nothing: its `column`
/// function's value for each, as text ("" for nil).
pub fn column(
    script: &str,
    root: &str,
    dev: Arc<Device>,
    dir: &str,
    items: Vec<Entry>,
) -> Result<Vec<String>, String> {
    let _one = COLUMNS.lock().unwrap_or_else(|e| e.into_inner());
    let on = On {
        dev,
        dir: dir.into(),
        items: items.iter().map(|e| e.path.clone()).collect(),
        searched: None,
    };
    let extra = Extra {
        event: None,
        column: Some(items),
    };
    let (r, got) = run_script(script, root, &on, extra, true, &COLUMN_STOP, COLUMN_LIMIT)?;
    match r.error {
        Some(e) => Err(e),
        None => Ok(got),
    }
}

/// One rule: a script's `--@on` line.
#[derive(Clone, Debug)]
pub struct Rule {
    pub script: ScriptInfo,
    /// The line, as written: what the rule is known by.
    pub on: String,
    pub trigger: Result<Trigger, String>,
    /// Turned on in Settings.
    pub enabled: bool,
    pub status: Status,
}

/// Whether a rule may run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub enum Status {
    /// Never tried: it can't be turned on.
    Untried,
    /// Tried as the script is now.
    Tried,
    /// The script changed since it was tried: it doesn't run until it's tried again.
    Changed,
}

impl Rule {
    fn key(&self) -> (String, String) {
        (self.script.path.clone(), self.on.clone())
    }

    /// Whether it runs: on, tried as it is, and its line understood.
    pub fn active(&self) -> bool {
        self.enabled && self.status == Status::Tried && self.trigger.is_ok()
    }
}

/// The rules' settings, kept in `rules.json`.
#[derive(Serialize, serde::Deserialize, Default, Clone, Debug)]
struct Kept {
    /// Every rule held off at once.
    #[serde(default)]
    all_off: bool,
    #[serde(default)]
    rules: Vec<KeptRule>,
    /// Where scripts are, as the app last said: for `ferry-rules`, which has no settings of its own.
    #[serde(default)]
    places: Option<(Vec<String>, Option<String>)>,
}

#[derive(Serialize, serde::Deserialize, Clone, Debug, Default)]
struct KeptRule {
    script: String,
    on: String,
    #[serde(default)]
    enabled: bool,
    /// The script's text's hash when it was last tried without an error.
    #[serde(default)]
    tried: Option<u64>,
    /// When it last ran, in seconds since 1970: for the schedules.
    #[serde(default)]
    last: Option<i64>,
}

/// What the rules' settings are read and written under, so a change isn't lost to another.
static KEPT: Mutex<()> = Mutex::new(());

fn kept_file() -> PathBuf {
    crate::platform::rules_dir().join("rules.json")
}

fn read_kept() -> Kept {
    std::fs::read(kept_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn change_kept(f: impl FnOnce(&mut Kept) -> Result<(), String>) -> Result<(), String> {
    let _one = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let mut k = read_kept();
    f(&mut k)?;
    let file = kept_file();
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Can't make {}: {e}", d.display()))?;
    }
    let text = serde_json::to_vec_pretty(&k).map_err(|e| e.to_string())?;
    let part = file.with_extension("json.part");
    std::fs::write(&part, text)
        .and_then(|()| std::fs::rename(&part, &file))
        .map_err(|e| format!("Can't keep the rules in {}: {e}", file.display()))
}

fn kept_rule<'a>(k: &'a mut Kept, script: &str, on: &str) -> &'a mut KeptRule {
    let at = k
        .rules
        .iter()
        .position(|r| r.script == script && r.on == on);
    let at = at.unwrap_or_else(|| {
        k.rules.push(KeptRule {
            script: script.into(),
            on: on.into(),
            ..Default::default()
        });
        k.rules.len() - 1
    });
    &mut k.rules[at]
}

/// Where scripts are found: Settings > Scripts' places and folder, for the runner and hooks.
static PLACES: Mutex<Option<(Vec<String>, Option<String>)>> = Mutex::new(None);
/// The rules that run, as last found (`refresh`).
static ACTIVE: Mutex<Vec<Rule>> = Mutex::new(vec![]);

/// Tells the rules where scripts are (Settings > Scripts), and finds them again.
pub fn set_places(places: Vec<String>, folder: Option<String>) {
    let now = Some((places, folder));
    if read_kept().places != now {
        let kept = now.clone();
        if let Err(e) = change_kept(|k| {
            k.places = kept;
            Ok(())
        }) {
            eprintln!("{e}");
        }
    }
    *PLACES.lock().unwrap_or_else(|e| e.into_inner()) = now;
    refresh();
}

/// `ferry-rules`, beside the app's program: fsd's extension that runs the rules, and what asks
/// fsd's for the whole computer as an administrator.
pub fn helper() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let p = me
        .parent()?
        .join(format!("ferry-rules{}", std::env::consts::EXE_SUFFIX));
    p.is_file().then_some(p)
}

/// Where scripts are, as the app last said (`set_places`), and finds the rules there: for a
/// runner without the app. False when the app never said.
pub fn use_kept_places() -> bool {
    let Some(at) = read_kept().places else {
        return false;
    };
    *PLACES.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
    refresh();
    true
}

/// While held, this program runs the rules: one runner at a time, the app's or fsd's
/// (`ferry-rules`), or each would run every rule. The OS lets go of it when the program ends, however it ends.
fn hold_runner() -> Option<std::fs::File> {
    let file = crate::platform::rules_dir().join("runner.lock");
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&file)
        .ok()?;
    f.try_lock().ok()?;
    Some(f)
}

/// The folders of fsd's rules for the whole computer, when this program runs them: only their
/// scripts run, never a user's.
static COMPUTER: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);
/// Those of them refused when last looked, and why.
static REFUSED: Mutex<Vec<String>> = Mutex::new(vec![]);

/// Runs only the scripts in `folders` (the computer's paths), as an administrator: fsd's rules for
/// the whole computer. Each folder is checked each time the rules are found again, and one that
/// someone other than an administrator may change is left out (`refused`), as its scripts would
/// run with the administrator's rights.
pub fn only_computers(folders: Vec<PathBuf>) {
    *COMPUTER.lock().unwrap_or_else(|e| e.into_inner()) = Some(folders);
    refresh();
}

/// The computer's script folders left out, each with why (`only_computers`).
pub fn refused() -> Vec<String> {
    REFUSED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn computers_scripts(folders: &[PathBuf]) -> Result<Vec<ScriptInfo>, String> {
    let (mut found, mut refused) = (vec![], vec![]);
    for f in folders {
        match crate::platform::admins_only(f) {
            Ok(root) => {
                let at = crate::platform::app_path(&root);
                match super::list(&[], Some(&at)) {
                    Ok(s) => found.extend(s),
                    Err(e) => refused.push(e),
                }
            }
            Err(e) => refused.push(format!("{} is left out: {e}.", f.display())),
        }
    }
    let mut seen = HashSet::new();
    found.retain(|s: &ScriptInfo| seen.insert(s.path.clone()));
    *REFUSED.lock().unwrap_or_else(|e| e.into_inner()) = refused;
    Ok(found)
}

/// Every script's rules, with what Settings says of each; whether they're all held off.
pub fn list() -> Result<(Vec<Rule>, bool), String> {
    let (places, folder) = PLACES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default();
    let computer = COMPUTER.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let scripts = match computer {
        Some(folders) => computers_scripts(&folders)?,
        None => super::list(&places, folder.as_deref())?,
    };
    let k = read_kept();
    let mut out = vec![];
    for s in scripts.into_iter().filter(|s| !s.on.is_empty()) {
        let text = std::fs::read_to_string(crate::platform::native(&s.path)).unwrap_or_default();
        let now = hash(&text);
        for on in &s.on {
            let kept = k.rules.iter().find(|r| r.script == s.path && &r.on == on);
            let status = match kept.and_then(|r| r.tried) {
                None => Status::Untried,
                Some(h) if h == now => Status::Tried,
                Some(_) => Status::Changed,
            };
            out.push(Rule {
                script: s.clone(),
                on: on.clone(),
                trigger: Trigger::parse(on),
                enabled: kept.is_some_and(|r| r.enabled),
                status,
            });
        }
    }
    Ok((out, k.all_off))
}

/// Finds the rules that run again: after a script or setting changed.
pub fn refresh() -> Vec<Rule> {
    let active: Vec<Rule> = match list() {
        Ok((rules, false)) => rules.into_iter().filter(Rule::active).collect(),
        _ => vec![],
    };
    *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = active.clone();
    active
}

fn active() -> Vec<Rule> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Turns the rule `on` of the script at `script` on or off. On only once it's been tried as the
/// script is now.
pub fn set_enabled(script: &str, on: &str, enabled: bool) -> Result<(), String> {
    if enabled {
        let text = std::fs::read_to_string(crate::platform::native(script))
            .map_err(|e| format!("Can't read {script}: {e}"))?;
        let k = read_kept();
        let tried = k
            .rules
            .iter()
            .find(|r| r.script == script && r.on == on)
            .and_then(|r| r.tried);
        if tried != Some(hash(&text)) {
            return Err("Try the rule first (it changes nothing), then turn it on.".into());
        }
    }
    change_kept(|k| {
        kept_rule(k, script, on).enabled = enabled;
        Ok(())
    })?;
    refresh();
    Ok(())
}

/// Holds every rule off, or lets those turned on run again.
pub fn set_all_off(off: bool) -> Result<(), String> {
    change_kept(|k| {
        k.all_off = off;
        Ok(())
    })?;
    refresh();
    Ok(())
}

/// Tries a rule: runs its script as a trial (nothing changes) on an example of its event, the
/// newest files in its folder for a folder's. Without an error, the rule can then be turned on.
pub fn try_rule(rule: &Rule, pc: Arc<Device>) -> Result<ScriptReport, String> {
    let trigger = rule.trigger.clone()?;
    let text = std::fs::read_to_string(crate::platform::native(&rule.script.path))
        .map_err(|e| format!("Can't read {}: {e}", rule.script.path))?;
    let home = dirs::home_dir()
        .map(|h| crate::platform::app_path(&h))
        .unwrap_or_else(|| "/".into());
    let mut event = Event {
        kind: trigger.kind().into(),
        rule: rule.on.clone(),
        ..Default::default()
    };
    let mut dir = home.clone();
    match &trigger {
        Trigger::Files {
            folder, pattern, ..
        } => {
            let mut files: Vec<Entry> = pc
                .listdir(folder)
                .map_err(|e| format!("Can't list {folder}: {e}"))?
                .into_iter()
                .filter(|e| !e.dir && !unfinished(&e.name) && fits(pattern, &e.name))
                .collect();
            files.sort_by_key(|e| std::cmp::Reverse(e.mtime));
            event.paths = files.into_iter().take(3).map(|e| e.path).collect();
            event.folder = Some(folder.clone());
            dir = folder.clone();
        }
        Trigger::Device { .. } => {
            event.device = Some(pc.label());
            event.folder = Some(home.clone());
        }
        Trigger::Search { query, .. } => {
            let (found, _) = search::everywhere(query, 3, &RULE_STOP).unwrap_or_default();
            event.paths = found.into_iter().map(|e| e.path).collect();
            event.query = Some(query.clone());
        }
        Trigger::Copied { folder } | Trigger::Deleting { folder } => {
            event.folder = (!folder.is_empty()).then(|| folder.clone());
            if !folder.is_empty() {
                dir = folder.clone();
            }
        }
        Trigger::Conflict => {
            event.name = Some("example.txt".into());
            event.from = Some(device::join(&home, "example.txt"));
        }
        Trigger::Daily { .. } | Trigger::Every { .. } | Trigger::Cron { .. } | Trigger::Start => {}
    }
    let on = On {
        dev: pc,
        dir,
        items: event.paths.clone(),
        searched: None,
    };
    let extra = Extra {
        event: Some(event),
        column: None,
    };
    let (r, _) = run_script(
        &rule.script.path,
        &rule.script.root,
        &on,
        extra,
        true,
        &RULE_STOP,
        RULE_LIMIT,
    )?;
    if r.error.is_none() {
        change_kept(|k| {
            kept_rule(k, &rule.script.path, &rule.on).tried = Some(hash(&text));
            Ok(())
        })?;
        refresh();
    }
    Ok(r)
}

/// Stops the rule running, if any.
pub fn stop() {
    RULE_STOP.store(true, Ordering::SeqCst);
}

/// A rule's run, in the log.
#[derive(Serialize, serde::Deserialize, Clone, Debug, Default)]
pub struct Ran {
    /// When it started, in seconds since 1970.
    pub at: i64,
    /// The script's name, and its `--@on` line.
    pub script: String,
    pub on: String,
    /// What started it, in a few words.
    pub why: String,
    /// What it changed.
    pub changed: u32,
    /// Its error, or why it didn't run.
    pub error: Option<String>,
    /// The last lines it printed.
    pub output: Vec<String>,
    /// What it asked to tell.
    #[serde(skip)]
    pub notices: Vec<Notice>,
}

impl Ran {
    /// What to tell of the run: its notices, else its error, else how many files it changed.
    pub fn notes(&self) -> Vec<(String, bool)> {
        let mut v: Vec<(String, bool)> = self
            .notices
            .iter()
            .map(|n| (format!("{}: {}", self.script, n.text), false))
            .collect();
        if let Some(e) = &self.error {
            v.push((format!("Rule {} ({}): {e}", self.script, self.why), true));
        } else if self.changed > 0 && v.is_empty() {
            let n = self.changed;
            v.push((
                format!(
                    "Rule {} ({}) changed {n} {}.",
                    self.script,
                    self.why,
                    if n == 1 { "file" } else { "files" }
                ),
                false,
            ));
        }
        v
    }
}

fn log_file() -> PathBuf {
    crate::platform::rules_dir().join("runs.jsonl")
}

static LOG: Mutex<()> = Mutex::new(());

fn log(r: &Ran) {
    let _one = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let file = log_file();
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut runs = read_log();
    runs.push(r.clone());
    let from = runs.len().saturating_sub(LOG_KEPT);
    let text: String = runs[from..]
        .iter()
        .filter_map(|r| serde_json::to_string(r).ok())
        .map(|l| l + "\n")
        .collect();
    let _ = std::fs::write(file, text);
}

fn read_log() -> Vec<Ran> {
    std::fs::read_to_string(log_file())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// The rules' last runs, the newest first (those of a runner without the app too).
pub fn history() -> Vec<Ran> {
    let mut r = read_log();
    r.reverse();
    r
}

/// Runs `rule` for `event` on `on`; logs it.
fn run_rule(rule: &Rule, on: &On, event: Event, why: String) -> Ran {
    let at = now_secs();
    let extra = Extra {
        event: Some(event),
        column: None,
    };
    let r = run_script(
        &rule.script.path,
        &rule.script.root,
        on,
        extra,
        false,
        &RULE_STOP,
        RULE_LIMIT,
    );
    let ran = match r {
        Ok((r, _)) => Ran {
            at,
            script: rule.script.full_name(),
            on: rule.on.clone(),
            why,
            changed: r.changed,
            error: r.error,
            output: r.output.iter().rev().take(20).rev().cloned().collect(),
            notices: r.notices,
        },
        Err(e) => Ran {
            at,
            script: rule.script.full_name(),
            on: rule.on.clone(),
            why,
            error: Some(e),
            ..Default::default()
        },
    };
    log(&ran);
    let _ = change_kept(|k| {
        kept_rule(k, &rule.script.path, &rule.on).last = Some(at);
        Ok(())
    });
    ran
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Before `paths` on `dev` are deleted: the `deleting` rules, as trials. An error says why not to
/// (a rule refused, or failed: then nothing is deleted, as it may have been to refuse).
pub fn before_delete(dev: &Arc<Device>, paths: &[String]) -> Result<(), String> {
    let rules: Vec<Rule> = active()
        .into_iter()
        .filter(|r| match &r.trigger {
            Ok(Trigger::Deleting { folder }) => paths.iter().any(|p| under(p, folder)),
            _ => false,
        })
        .collect();
    if rules.is_empty() {
        return Ok(());
    }
    let _one = HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    for rule in rules {
        let Ok(Trigger::Deleting { folder }) = &rule.trigger else {
            continue;
        };
        let mine: Vec<String> = paths.iter().filter(|p| under(p, folder)).cloned().collect();
        let event = Event {
            kind: "deleting".into(),
            rule: rule.on.clone(),
            paths: mine.clone(),
            folder: (!folder.is_empty()).then(|| folder.clone()),
            device: Some(dev.label()),
            ..Default::default()
        };
        let on = On {
            dev: dev.clone(),
            dir: mine.first().map(|p| device::dirname(p)).unwrap_or_default(),
            items: mine,
            searched: None,
        };
        let extra = Extra {
            event: Some(event),
            column: None,
        };
        let name = rule.script.full_name();
        let r = run_script(
            &rule.script.path,
            &rule.script.root,
            &on,
            extra,
            true,
            &HOOK_STOP,
            HOOK_LIMIT,
        );
        match r {
            Err(e) | Ok((ScriptReport { error: Some(e), .. }, _)) => {
                return Err(format!(
                    "Nothing was deleted: the rule {name} failed ({e}). Fix it or turn it off in Settings > Scripts."
                ))
            }
            Ok((
                ScriptReport {
                    reply: Some(Reply::Refuse(why)),
                    ..
                },
                _,
            )) => return Err(format!("{name} keeps these: {why}")),
            Ok(_) => {}
        }
    }
    Ok(())
}

/// When `name` is taken in the folder `from` is copied to: the name a `conflict` rule gives
/// instead, if one does. A rule that fails gives none.
pub fn rename_for(dev: &Arc<Device>, dir: &str, name: &str, from: &str) -> Option<String> {
    let rules: Vec<Rule> = active()
        .into_iter()
        .filter(|r| matches!(r.trigger, Ok(Trigger::Conflict)))
        .collect();
    if rules.is_empty() {
        return None;
    }
    let _one = HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    for rule in rules {
        let event = Event {
            kind: "conflict".into(),
            rule: rule.on.clone(),
            paths: vec![device::join(dir, name)],
            folder: Some(dir.into()),
            device: Some(dev.label()),
            name: Some(name.into()),
            from: Some(from.into()),
            ..Default::default()
        };
        let on = On {
            dev: dev.clone(),
            dir: dir.into(),
            items: vec![from.into()],
            searched: None,
        };
        let extra = Extra {
            event: Some(event),
            column: None,
        };
        let r = run_script(
            &rule.script.path,
            &rule.script.root,
            &on,
            extra,
            true,
            &HOOK_STOP,
            HOOK_LIMIT,
        );
        if let Ok((
            ScriptReport {
                error: None,
                reply: Some(Reply::RenameTo(n)),
                ..
            },
            _,
        )) = r
        {
            return Some(n);
        }
    }
    None
}

/// What the runner is told.
enum Input {
    /// These folders of the computer changed; None: any may have.
    Folders(Option<Vec<String>>),
    Device(On),
    Copied(On),
    Refresh,
}

/// Runs the rules, one at a time, on a thread of its own, as their events come.
#[derive(Clone)]
pub struct Runner {
    tx: Sender<Input>,
}

impl Runner {
    /// Starts the runner for the computer `pc`: `told` gets each run, as it ends (its notices to
    /// show). Runs the `start` rules, and the `daily` ones missed while it wasn't running.
    pub fn start(pc: Arc<Device>, told: impl Fn(Ran) + Send + 'static) -> Runner {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("rules".into())
            .spawn(move || Work::new(pc, Box::new(told)).run(rx));
        if let Err(e) = spawned {
            eprintln!("Can't start the rules' thread: {e}");
        }
        Runner { tx }
    }

    /// The computer's folders fsd saw change (None: any may have).
    pub fn folders(&self, dirs: Option<Vec<String>>) {
        let _ = self.tx.send(Input::Folders(dirs));
    }

    /// A device connected: `on.dir` is its top folder.
    pub fn device(&self, on: On) {
        let _ = self.tx.send(Input::Device(on));
    }

    /// Files were copied or moved: `on.items` are where they are now.
    pub fn copied(&self, on: On) {
        let _ = self.tx.send(Input::Copied(on));
    }

    /// The rules changed (turned on or off, a script edited): finds them again.
    pub fn refresh(&self) {
        let _ = self.tx.send(Input::Refresh);
    }
}

/// A file a folder rule waits for to stop growing.
struct Waiting {
    size: u64,
    mtime: i64,
    since: Instant,
    /// The rules it's for, by key.
    rules: Vec<(String, String)>,
    changed: bool,
}

/// A rule by its script and line.
type Key = (String, String);

/// The runner's thread.
struct Work {
    pc: Arc<Device>,
    told: Box<dyn Fn(Ran) + Send>,
    rules: Vec<Rule>,
    /// Folders' files as last listed: name to (size, mtime, folder).
    seen: HashMap<String, HashMap<String, (u64, i64, bool)>>,
    /// Files in a folder never listed are new when changed after this: when the runner started,
    /// or a rule last changed something.
    since: i64,
    waiting: HashMap<String, Waiting>,
    /// Each rule's runs in the last hour, and whether it was told it's held.
    runs: HashMap<(String, String), (VecDeque<Instant>, bool)>,
    /// Each search rule's results as last looked, and when it's next looked.
    searches: HashMap<Key, (Option<HashSet<String>>, Instant)>,
    /// Schedules are looked at no more than this often.
    next_schedule: Instant,
}

impl Work {
    fn new(pc: Arc<Device>, told: Box<dyn Fn(Ran) + Send>) -> Work {
        Work {
            pc,
            told,
            rules: vec![],
            seen: HashMap::new(),
            since: now_secs(),
            waiting: HashMap::new(),
            runs: HashMap::new(),
            searches: HashMap::new(),
            next_schedule: Instant::now(),
        }
    }

    fn run(mut self, rx: Receiver<Input>) {
        let _held = loop {
            if let Some(f) = hold_runner() {
                break f;
            }
            // Another runs them (fsd's, while the app is closed too): folders and schedules are
            // its to see, as it lists the same folders. Only the app sees devices connect and
            // its own copies, so those rules run here meanwhile.
            match rx.recv_timeout(Duration::from_secs(15)) {
                Ok(Input::Device(on)) => {
                    self.rules = refresh();
                    self.device(on);
                }
                Ok(Input::Copied(on)) => {
                    self.rules = refresh();
                    self.copied(on);
                }
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        self.refresh();
        for rule in self.rules.clone() {
            if matches!(rule.trigger, Ok(Trigger::Start)) {
                self.fire(&rule, None, "Ferry started".into());
            }
        }
        loop {
            let wait = if self.waiting.is_empty() {
                Duration::from_secs(15)
            } else {
                Duration::from_millis(500)
            };
            match rx.recv_timeout(wait) {
                Ok(Input::Folders(dirs)) => self.folders(dirs),
                Ok(Input::Device(on)) => self.device(on),
                Ok(Input::Copied(on)) => self.copied(on),
                Ok(Input::Refresh) => self.refresh(),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.settled();
            if Instant::now() >= self.next_schedule {
                self.next_schedule = Instant::now() + Duration::from_secs(15);
                self.schedules();
                self.searches();
            }
        }
    }

    fn refresh(&mut self) {
        self.rules = refresh();
        let keys: HashSet<_> = self.rules.iter().map(Rule::key).collect();
        self.searches.retain(|k, _| keys.contains(k));
        self.waiting.retain(|_, w| {
            w.rules.retain(|k| keys.contains(k));
            !w.rules.is_empty()
        });
        // A folder rule's folder is known from the start, so only what comes after is new.
        let folders: Vec<String> = self
            .rules
            .iter()
            .filter_map(|r| match &r.trigger {
                Ok(Trigger::Files { folder, .. }) => Some(folder.clone()),
                _ => None,
            })
            .collect();
        for f in folders {
            if !self.seen.contains_key(&f) {
                self.relist(&f);
            }
        }
    }

    /// Lists `dir` again, keeping what's in it: what was new or changed since the last listing
    /// (all its files changed after `since`, when it wasn't listed before).
    fn relist(&mut self, dir: &str) -> Vec<(Entry, bool)> {
        let Ok(es) = self.pc.listdir(dir) else {
            self.seen.remove(dir);
            return vec![];
        };
        let old = self.seen.get(dir);
        let mut out = vec![];
        for e in &es {
            match old.and_then(|o| o.get(&e.name)) {
                None if old.is_some() || e.mtime >= self.since => out.push((e.clone(), false)),
                Some(&(size, mtime, _)) if !e.dir && (size, mtime) != (e.size, e.mtime) => {
                    out.push((e.clone(), true))
                }
                _ => {}
            }
        }
        if self.seen.len() >= FOLDERS_KEPT && !self.seen.contains_key(dir) {
            // The folders rules watch stay: one of them dropped would make all its files new.
            let watched: Vec<String> = self.watched();
            let drop = self.seen.keys().find(|k| !watched.contains(k)).cloned();
            if let Some(k) = drop {
                self.seen.remove(&k);
            }
        }
        self.seen.insert(
            dir.into(),
            es.into_iter()
                .map(|e| (e.name, (e.size, e.mtime, e.dir)))
                .collect(),
        );
        out
    }

    fn watched(&self) -> Vec<String> {
        self.rules
            .iter()
            .filter_map(|r| match &r.trigger {
                Ok(Trigger::Files { folder, .. }) => Some(folder.clone()),
                _ => None,
            })
            .collect()
    }

    fn folders(&mut self, dirs: Option<Vec<String>>) {
        let files: Vec<Rule> = self
            .rules
            .iter()
            .filter(|r| matches!(r.trigger, Ok(Trigger::Files { .. })))
            .cloned()
            .collect();
        if files.is_empty() {
            return;
        }
        let dirs = dirs.unwrap_or_else(|| self.seen.keys().cloned().collect());
        for dir in dirs {
            let for_dir: Vec<&Rule> = files
                .iter()
                .filter(|r| matches!(&r.trigger, Ok(Trigger::Files { folder, .. }) if under(&dir, folder)))
                .collect();
            if for_dir.is_empty() {
                continue;
            }
            let mut found = self.relist(&dir);
            // A folder moved in brings its files: each is new.
            let mut more = vec![];
            for (e, _) in found.iter().filter(|(e, _)| e.dir) {
                more.extend(self.tree(&e.path));
            }
            found.extend(more.into_iter().map(|e| (e, false)));
            for (e, changed) in found
                .into_iter()
                .filter(|(e, _)| !e.dir && !unfinished(&e.name))
            {
                let keys: Vec<(String, String)> = for_dir
                    .iter()
                    .filter(|r| match &r.trigger {
                        Ok(Trigger::Files {
                            pattern,
                            changed: also,
                            ..
                        }) => (*also || !changed) && fits(pattern, &e.name),
                        _ => false,
                    })
                    .map(|r| r.key())
                    .collect();
                if keys.is_empty() {
                    continue;
                }
                let w = self.waiting.entry(e.path.clone()).or_insert(Waiting {
                    size: e.size,
                    mtime: e.mtime,
                    since: Instant::now(),
                    rules: vec![],
                    changed,
                });
                for k in keys {
                    if !w.rules.contains(&k) {
                        w.rules.push(k);
                    }
                }
            }
        }
    }

    /// The files in the folder `dir` and those in it, listed (so they're known), up to
    /// NEW_FOLDER_MAX.
    fn tree(&mut self, dir: &str) -> Vec<Entry> {
        let (mut out, mut todo) = (vec![], vec![dir.to_string()]);
        while let Some(d) = todo.pop() {
            let Ok(es) = self.pc.listdir(&d) else {
                continue;
            };
            self.seen.insert(
                d.clone(),
                es.iter()
                    .map(|e| (e.name.clone(), (e.size, e.mtime, e.dir)))
                    .collect(),
            );
            for e in es {
                if out.len() >= NEW_FOLDER_MAX {
                    return out;
                }
                if e.dir {
                    todo.push(e.path);
                } else {
                    out.push(e);
                }
            }
        }
        out
    }

    /// Runs the folder rules on the files that stopped growing.
    fn settled(&mut self) {
        if self.waiting.is_empty() {
            return;
        }
        let mut ready: Vec<(String, Waiting)> = vec![];
        let paths: Vec<String> = self.waiting.keys().cloned().collect();
        for p in paths {
            let Some(w) = self.waiting.get_mut(&p) else {
                continue;
            };
            match self.pc.stat(&p) {
                Ok(Some(e)) if !e.dir => {
                    if (e.size, e.mtime) != (w.size, w.mtime) {
                        (w.size, w.mtime, w.since) = (e.size, e.mtime, Instant::now());
                    } else if w.since.elapsed() >= SETTLE {
                        if let Some(w) = self.waiting.remove(&p) {
                            ready.push((p, w));
                        }
                    }
                }
                _ => {
                    self.waiting.remove(&p);
                }
            }
        }
        if ready.is_empty() {
            return;
        }
        for rule in self.rules.clone() {
            let Ok(Trigger::Files { folder, .. }) = &rule.trigger else {
                continue;
            };
            let key = rule.key();
            let mut paths: Vec<String> = ready
                .iter()
                .filter(|(_, w)| w.rules.contains(&key))
                .map(|(p, _)| p.clone())
                .collect();
            if paths.is_empty() {
                continue;
            }
            paths.sort();
            let changed = ready.iter().any(|(p, w)| w.changed && paths.contains(p));
            let why = match paths.len() {
                1 => format!(
                    "{} {}",
                    if changed { "Changed:" } else { "New:" },
                    device::basename(&paths[0])
                ),
                n => format!("{n} files in {}", device::basename(folder)),
            };
            let event = Event {
                kind: rule
                    .trigger
                    .as_ref()
                    .map(Trigger::kind)
                    .unwrap_or_default()
                    .into(),
                rule: rule.on.clone(),
                paths: paths.clone(),
                folder: Some(folder.clone()),
                device: Some(self.pc.label()),
                ..Default::default()
            };
            let on = On {
                dev: self.pc.clone(),
                dir: folder.clone(),
                items: paths,
                searched: None,
            };
            self.fire(&rule, Some((on, event)), why);
        }
    }

    fn device(&mut self, on: On) {
        let label = on.dev.label();
        for rule in self.rules.clone() {
            let Ok(Trigger::Device { name }) = &rule.trigger else {
                continue;
            };
            if !fits(name, &label) {
                continue;
            }
            let event = Event {
                kind: "device".into(),
                rule: rule.on.clone(),
                folder: Some(on.dir.clone()),
                device: Some(label.clone()),
                ..Default::default()
            };
            self.fire(
                &rule,
                Some((on.clone(), event)),
                format!("{label} connected"),
            );
        }
    }

    fn copied(&mut self, on: On) {
        for rule in self.rules.clone() {
            let Ok(Trigger::Copied { folder }) = &rule.trigger else {
                continue;
            };
            let mine: Vec<String> = on
                .items
                .iter()
                .filter(|p| under(p, folder))
                .cloned()
                .collect();
            if mine.is_empty() {
                continue;
            }
            let event = Event {
                kind: "copied".into(),
                rule: rule.on.clone(),
                paths: mine.clone(),
                folder: Some(on.dir.clone()),
                device: Some(on.dev.label()),
                ..Default::default()
            };
            let why = format!("{} copied to {}", mine.len(), device::basename(&on.dir));
            let on = On {
                items: mine,
                ..on.clone()
            };
            self.fire(&rule, Some((on, event)), why);
        }
    }

    fn schedules(&mut self) {
        let kept = read_kept();
        let now = chrono::Local::now();
        for rule in self.rules.clone() {
            let last = kept
                .rules
                .iter()
                .find(|r| r.script == rule.script.path && r.on == rule.on)
                .and_then(|r| r.last);
            let due = match &rule.trigger {
                Ok(Trigger::Daily { at }) => {
                    use chrono::TimeZone;
                    let today = now
                        .date_naive()
                        .and_hms_opt(at / 60, at % 60, 0)
                        .and_then(|t| chrono::Local.from_local_datetime(&t).earliest());
                    today.is_some_and(|t| now >= t && last.is_none_or(|l| l < t.timestamp()))
                }
                Ok(Trigger::Every { minutes }) => {
                    last.is_none_or(|l| now.timestamp() - l >= *minutes as i64 * 60)
                }
                Ok(Trigger::Cron { cron, .. }) => {
                    // One never run waits for its next minute, not one before it was turned on.
                    cron_due(cron, now).is_some_and(|t| match last {
                        Some(l) => l < t,
                        None => now.timestamp() - t < 60,
                    })
                }
                _ => false,
            };
            if due {
                let why = match &rule.trigger {
                    Ok(Trigger::Daily { at }) => format!("Daily at {:02}:{:02}", at / 60, at % 60),
                    Ok(Trigger::Cron { text, .. }) => format!("On schedule ({text})"),
                    _ => "On schedule".into(),
                };
                self.fire(&rule, None, why);
            }
        }
    }

    fn searches(&mut self) {
        for rule in self.rules.clone() {
            let Ok(Trigger::Search { query, minutes }) = &rule.trigger else {
                continue;
            };
            let key = rule.key();
            let (old, next) = self.searches.remove(&key).unwrap_or((None, Instant::now()));
            if Instant::now() < next {
                self.searches.insert(key, (old, next));
                continue;
            }
            let next = Instant::now() + Duration::from_secs(*minutes as u64 * 60);
            let Ok((found, _)) = search::everywhere(query, 100_000, &RULE_STOP) else {
                self.searches.insert(key, (old, next));
                continue;
            };
            let now: HashSet<String> = found.into_iter().map(|e| e.path).collect();
            // The first look is what's there already.
            let mut new: Vec<String> = match &old {
                Some(old) => now.difference(old).cloned().collect(),
                None => vec![],
            };
            self.searches.insert(key, (Some(now), next));
            if new.is_empty() {
                continue;
            }
            new.sort();
            let event = Event {
                kind: "search".into(),
                rule: rule.on.clone(),
                paths: new.clone(),
                device: Some(self.pc.label()),
                query: Some(query.clone()),
                ..Default::default()
            };
            let why = format!("{} new for {query}", new.len());
            let on = On {
                dev: self.pc.clone(),
                dir: new.first().map(|p| device::dirname(p)).unwrap_or_default(),
                items: new,
                searched: None,
            };
            self.fire(&rule, Some((on, event)), why);
        }
    }

    /// Runs `rule`, unless it ran PER_HOUR times in the last hour; then lists the folders it may
    /// have changed again, so its own files don't start rules.
    fn fire(&mut self, rule: &Rule, with: Option<(On, Event)>, why: String) {
        let hour = Duration::from_secs(3600);
        let (runs, told) = self.runs.entry(rule.key()).or_default();
        while runs.front().is_some_and(|t| t.elapsed() > hour) {
            runs.pop_front();
        }
        if runs.len() >= PER_HOUR {
            if !*told {
                *told = true;
                let ran = Ran {
                    at: now_secs(),
                    script: rule.script.full_name(),
                    on: rule.on.clone(),
                    why,
                    error: Some(format!(
                        "Held: it ran {PER_HOUR} times in the last hour. It runs again when the hour's runs are fewer."
                    )),
                    ..Default::default()
                };
                log(&ran);
                (self.told)(ran);
            }
            return;
        }
        runs.push_back(Instant::now());
        *told = false;
        let (on, event) = with.unwrap_or_else(|| {
            let home = dirs::home_dir()
                .map(|h| crate::platform::app_path(&h))
                .unwrap_or_else(|| "/".into());
            let event = Event {
                kind: rule
                    .trigger
                    .as_ref()
                    .map(Trigger::kind)
                    .unwrap_or_default()
                    .into(),
                rule: rule.on.clone(),
                device: Some(self.pc.label()),
                ..Default::default()
            };
            let on = On {
                dev: self.pc.clone(),
                dir: home,
                items: vec![],
                searched: None,
            };
            (on, event)
        });
        let ran = run_rule(rule, &on, event, why);
        if ran.changed > 0 {
            self.since = now_secs() + 1;
            let dirs: Vec<String> = self.seen.keys().cloned().collect();
            for d in dirs {
                self.relist(&d);
            }
        }
        (self.told)(ran);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(error: Option<&str>, changed: u32, notices: &[&str]) -> Ran {
        Ran {
            at: 0,
            script: "Tidy".into(),
            on: "start".into(),
            why: "at start".into(),
            changed,
            error: error.map(String::from),
            output: vec![],
            notices: notices
                .iter()
                .map(|t| super::super::Notice {
                    text: t.to_string(),
                    paths: vec![],
                })
                .collect(),
        }
    }

    #[test]
    fn a_run_is_told_by_what_it_said_or_did() {
        assert!(ran(None, 0, &[]).notes().is_empty());
        assert_eq!(
            ran(None, 2, &[]).notes(),
            [("Rule Tidy (at start) changed 2 files.".to_string(), false)]
        );
        assert_eq!(
            ran(None, 2, &["Done"]).notes(),
            [("Tidy: Done".to_string(), false)]
        );
        assert!(ran(Some("boom"), 0, &[]).notes()[0].1);
    }

    #[test]
    fn one_runner_holds_the_rules_at_a_time() {
        let first = hold_runner().expect("the first holds them");
        assert!(hold_runner().is_none(), "a second waits");
        drop(first);
        assert!(
            hold_runner().is_some(),
            "and holds them once the first lets go"
        );
    }

    fn scratch(name: &str) -> (PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("ferry-rules-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = crate::platform::app_path(&dir);
        (dir, app)
    }

    fn pc() -> Arc<Device> {
        Arc::new(Device::new(Box::new(crate::local::Local)))
    }

    #[test]
    fn lines_say_their_triggers() {
        assert_eq!(
            words(r#"added "~/My Books" *.pdf"#),
            ["added", "~/My Books", "*.pdf"]
        );
        let home = crate::platform::app_path(&dirs::home_dir().unwrap());
        assert_eq!(
            Trigger::parse(r#"added "~/Down loads""#),
            Ok(Trigger::Files {
                folder: format!("{home}/Down loads"),
                pattern: "*".into(),
                changed: false
            })
        );
        assert_eq!(
            Trigger::parse("daily 09:30"),
            Ok(Trigger::Daily { at: 570 })
        );
        assert_eq!(
            Trigger::parse("every 2h"),
            Ok(Trigger::Every { minutes: 120 })
        );
        assert_eq!(
            Trigger::parse(r#"search "ext:pdf" every 5m"#),
            Ok(Trigger::Search {
                query: "ext:pdf".into(),
                minutes: 5
            })
        );
        assert_eq!(
            Trigger::parse(r#"cron "0 9 * * mon-fri""#),
            Ok(Trigger::Cron {
                text: "0 9 * * mon-fri".into(),
                cron: crate::cron::Cron::parse("0 9 * * mon-fri").unwrap()
            })
        );
        assert_eq!(
            Trigger::parse("cron */15 * * * *").map(|t| t.kind()),
            Ok("cron")
        );
        assert!(Trigger::parse("cron \"61 * * * *\"")
            .unwrap_err()
            .contains("minute 61 isn't between 0 and 59"));
        assert!(Trigger::parse("cron").is_err());
        use chrono::TimeZone;
        let at = |d, h, m| {
            chrono::Local
                .with_ymd_and_hms(2026, 12, d, h, m, 30)
                .unwrap()
        };
        let weekdays = crate::cron::Cron::parse("0 9 * * mon-fri").unwrap();
        // Monday the 21st at 09:00, and still at 15:00; Saturday's look finds Friday's.
        assert_eq!(
            cron_due(&weekdays, at(21, 9, 0)),
            Some(at(21, 9, 0).timestamp() - 30)
        );
        assert_eq!(
            cron_due(&weekdays, at(21, 15, 0)),
            Some(at(21, 9, 0).timestamp() - 30)
        );
        assert_eq!(
            cron_due(&weekdays, at(26, 8, 0)),
            Some(at(25, 9, 0).timestamp() - 30)
        );
        // Sunday afternoon: Friday's is more than a day back.
        assert_eq!(cron_due(&weekdays, at(27, 15, 0)), None);
        assert!(Trigger::parse("daily 25:00").is_err());
        assert!(Trigger::parse("added Downloads").is_err());
        assert!(Trigger::parse("whenever").is_err());
        assert!(under("/a/b/c", "/a/b") && !under("/a/bc", "/a/b") && under("/x", ""));
        assert!(unfinished("a.pdf.crdownload") && unfinished(".DS_Store") && !unfinished("a.pdf"));
    }

    #[test]
    fn headers_name_rules_menus_and_columns() {
        let h = header(
            "-- Files new books.\n--@on added \"~/Downloads\" *.epub\n--@menu *.cbz folders\n\
             --@column \"Pages\"\n\nprint(1)\n--@on start\n",
        );
        assert_eq!(h.on, [r#"added "~/Downloads" *.epub"#]);
        assert_eq!(h.menu, ["*.cbz", "folders"]);
        assert_eq!(h.column.as_deref(), Some("Pages"));
        let s = ScriptInfo {
            name: "x".into(),
            path: String::new(),
            about: String::new(),
            folder: String::new(),
            root: String::new(),
            menu: h.menu,
            on: vec![],
            column: None,
        };
        assert!(s.fits(&[("A.CBZ".into(), false), ("d".into(), true)]));
        assert!(!s.fits(&[("a.zip".into(), false)]));
        assert!(!s.fits(&[]));
    }

    /// A rule's run: the event it's given, what it keeps, tells and answers.
    #[test]
    fn a_rule_gets_its_event_and_keeps_its_state() {
        let (dir, app) = scratch("event");
        let script = dir.join("count.lua");
        std::fs::write(
            &script,
            r#"--@on deleting
local n = (ferry.state.get("n") or 0) + 1
ferry.state.set("n", n)
ferry.state.set("seen", { ferry.event.kind, #ferry.event.paths })
ferry.notify("ran " .. n, ferry.event.paths)
if n == 2 then ferry.refuse("not twice") end
print(pcall(ferry.rename_to, "x"))
print(pcall(ferry.ask, "?"))
"#,
        )
        .unwrap();
        let _ = std::fs::remove_file(state::file_of(&script));
        let path = crate::platform::app_path(&script);
        let on = On {
            dev: pc(),
            dir: app.clone(),
            items: vec![],
            searched: None,
        };
        let event = || Extra {
            event: Some(Event {
                kind: "deleting".into(),
                paths: vec![format!("{app}/a")],
                ..Default::default()
            }),
            column: None,
        };
        let first = run_script(&path, &app, &on, event(), false, &RULE_STOP, RULE_LIMIT)
            .unwrap()
            .0;
        assert_eq!(first.error, None);
        assert_eq!(first.notices[0].text, "ran 1");
        assert_eq!(first.reply, None);
        assert!(first.output[0].starts_with("false"), "{:?}", first.output);
        assert!(first.output[1].contains("can't ask"), "{:?}", first.output);
        let second = run_script(&path, &app, &on, event(), false, &RULE_STOP, RULE_LIMIT)
            .unwrap()
            .0;
        assert_eq!(second.reply, Some(Reply::Refuse("not twice".into())));
        // A trial keeps nothing.
        let tried = run_script(&path, &app, &on, event(), true, &RULE_STOP, RULE_LIMIT)
            .unwrap()
            .0;
        assert!(tried.notices.is_empty());
        assert!(
            tried.output.iter().any(|l| l == "Would tell: ran 3"),
            "{:?}",
            tried.output
        );
        let kept: serde_json::Value =
            serde_json::from_slice(&std::fs::read(state::file_of(&script)).unwrap()).unwrap();
        assert_eq!(kept["n"], 2);
        assert_eq!(kept["seen"], serde_json::json!(["deleting", 1]));
        let _ = std::fs::remove_file(state::file_of(&script));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_column_is_each_items_value() {
        let (dir, app) = scratch("column");
        let script = dir.join("size.lua");
        std::fs::write(
            &script,
            "--@column Big\nfunction column(e) if e.size > 2 then return e.size end end\n",
        )
        .unwrap();
        let dev = pc();
        for (n, b) in [("a", "1"), ("b", "12345")] {
            std::fs::write(dir.join(n), b).unwrap();
        }
        let items: Vec<Entry> = ["a", "b"]
            .iter()
            .map(|n| dev.stat(&format!("{app}/{n}")).unwrap().unwrap())
            .collect();
        let got = column(&crate::platform::app_path(&script), &app, dev, &app, items).unwrap();
        assert_eq!(got, ["", "5"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The folder rules see new files once they settle, and not the files their own run made.
    #[test]
    fn folder_rules_take_new_files_but_not_their_own() {
        let (dir, app) = scratch("folders");
        let watched = dir.join("in");
        std::fs::create_dir_all(&watched).unwrap();
        std::fs::write(watched.join("old.pdf"), "old").unwrap();
        let script = dir.join("file.lua");
        std::fs::write(
            &script,
            "for _, p in ipairs(ferry.event.paths) do\n  \
               ferry.write(ferry.join(ferry.event.folder, ferry.basename(p) .. \".seen.pdf\"), \"x\")\n\
             end\nprint(#ferry.event.paths)\n",
        )
        .unwrap();
        let rule = Rule {
            script: ScriptInfo {
                name: "file".into(),
                path: crate::platform::app_path(&script),
                about: String::new(),
                folder: String::new(),
                root: app.clone(),
                menu: vec![],
                on: vec![],
                column: None,
            },
            on: format!("added {app}/in *.pdf"),
            trigger: Trigger::parse(&format!(r#"added "{app}/in" *.pdf"#)),
            enabled: true,
            status: Status::Tried,
        };
        let ran = Arc::new(Mutex::new(vec![]));
        let r2 = ran.clone();
        let mut w = Work::new(pc(), Box::new(move |r: Ran| r2.lock().unwrap().push(r)));
        w.rules = vec![rule];
        let inside = format!("{app}/in");
        w.relist(&inside);
        std::fs::write(watched.join("new.pdf"), "new").unwrap();
        std::fs::write(watched.join("new.txt"), "no").unwrap();
        w.folders(Some(vec![inside.clone()]));
        assert_eq!(w.waiting.len(), 1);
        std::thread::sleep(SETTLE + Duration::from_millis(100));
        w.settled();
        {
            let ran = ran.lock().unwrap();
            assert_eq!(ran.len(), 1);
            assert_eq!(ran[0].error, None, "{:?}", ran[0]);
            assert_eq!(ran[0].changed, 1);
        }
        assert!(watched.join("new.pdf.seen.pdf").exists());
        // fsd tells of the file the rule made: it's known already.
        w.folders(Some(vec![inside]));
        assert!(w.waiting.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
