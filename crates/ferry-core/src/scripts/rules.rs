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
/// Most rules one rule's run starts through `after` rules, one after another.
const AFTER_DEEP: usize = 5;
/// Longest the `quit` rules may take together: the app waits for them as it quits.
const QUIT_LIMIT: Duration = Duration::from_secs(10);
/// How long the preview must stay on a file before an `opened` rule takes it: going through a
/// folder with the arrow keys shows each file for a moment.
const OPEN_SETTLE: Duration = Duration::from_millis(1500);
/// Longest copied text a `clipboard text` rule's pattern is tried on, in characters: `glob` takes
/// far longer with each `*` on a long one.
const CLIP_PATTERN_MAX: usize = 2000;
/// Most entries a folder's walk looks at, for `grown` and `stale`.
const WALK_MAX: usize = 200_000;
/// A wait that took this much longer by the clock than it was set for: the computer slept.
const SLEPT: Duration = Duration::from_secs(60);

static RULE_STOP: AtomicBool = AtomicBool::new(false);
static HOOK_STOP: AtomicBool = AtomicBool::new(false);
static QUIT_STOP: AtomicBool = AtomicBool::new(false);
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
    /// Files and folders gone from `folder` or a folder in it whose names fit `pattern`, whatever
    /// removed them (not renamed: `Renamed` has those).
    Removed { folder: String, pattern: String },
    /// Files and folders renamed or moved in `folder`: a name gone and one new, with the same
    /// size and time, in the same look. Best effort: two alike may be paired the wrong way.
    Renamed { folder: String, pattern: String },
    /// When `folder` (with the folders in it) comes to hold more than `bytes`.
    Grown { folder: String, bytes: u64 },
    /// Files in `folder` (or a folder in it) whose names fit `pattern`, not changed for `secs`:
    /// looked for once a day.
    Stale {
        folder: String,
        secs: u64,
        pattern: String,
    },
    /// A disk mounted or ejected, whose name fits `name`; `only` "mounted" or "ejected" for one.
    Disk {
        name: String,
        only: Option<&'static str>,
    },
    /// When the disk holding `folder` comes to have less free than `free`.
    LowSpace { folder: String, free: Free },
    /// When nobody has used the computer for `secs`.
    Idle { secs: u64 },
    /// When the computer wakes from sleep.
    Wake,
    /// When it goes on battery (`Some(true)`), is plugged in (`Some(false)`), or either.
    Power { battery: Option<bool> },
    /// When it joins or leaves a network whose name fits `name` (`platform::network`); `only`
    /// "joined" or "left" for one.
    Network {
        name: String,
        only: Option<&'static str>,
    },
    /// After a copy or move in the app failed or skipped files.
    TransferFailed,
    /// After fsd finished crawling its folders.
    Indexed,
    /// After a rule of the script named `script` (a pattern of its name, with the folders it's
    /// in: "comics/convert") ran.
    After { script: String },
    /// When the app quits: within QUIT_LIMIT.
    Quit,
    /// When the app's preview shows a file whose name fits `pattern`.
    Opened { pattern: String },
    /// When something is copied to the system's clipboard: only what's `only`, when given, and
    /// files with a name, or text, that fits `pattern`.
    Clipboard {
        only: Option<&'static str>,
        pattern: String,
    },
}

/// What was copied to the system's clipboard, for the `clipboard` rules.
pub enum Copied {
    /// Files on the computer, as app paths.
    Files(Vec<String>),
    Text(String),
    /// A picture's bytes, in the format whose extension this is.
    Picture(Vec<u8>, &'static str),
}

/// How little free space `low-space` is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Free {
    /// Of the disk's size.
    Percent(u8),
    Bytes(u64),
}

impl Free {
    /// Whether `free` of `total` bytes is less.
    fn under(self, free: u64, total: u64) -> bool {
        match self {
            Free::Percent(p) => (free as u128) * 100 < (p as u128) * (total as u128),
            Free::Bytes(b) => free < b,
        }
    }
}

/// What a script's `--@if` line waits for: each of its rules holds its event until then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    /// The computer is plugged in (or has no battery).
    Power,
    /// Nobody has used it for this many seconds.
    Idle { secs: u64 },
}

impl Condition {
    pub fn parse(line: &str) -> Result<Condition, String> {
        let w = words(line);
        match w.first().map(String::as_str) {
            Some("power") if w.len() == 1 => Ok(Condition::Power),
            Some("idle") if w.len() <= 3 => Ok(Condition::Idle {
                secs: match w.get(1) {
                    None => 600,
                    Some(_) => {
                        let mut w = w.clone();
                        join_units(&mut w);
                        if w.len() > 2 {
                            return Err(format!("“--@if {line}”: give how long as idle 5m."));
                        }
                        duration(w.get(1).map(String::as_str), line)?
                    }
                },
            }),
            _ => Err(format!(
                "“--@if {line}”: a rule can wait for power (plugged in) or idle 10m."
            )),
        }
    }

    /// Whether it holds now. Where the system doesn't say, it does: a rule isn't held forever
    /// for what can't be known (a desktop's battery, a service's idle time on Windows).
    pub fn holds(&self) -> bool {
        match self {
            Condition::Power => crate::platform::on_battery() != Some(true),
            Condition::Idle { secs } => crate::platform::idle_secs().is_none_or(|s| s >= *secs),
        }
    }
}

impl Trigger {
    /// The trigger an `--@on` line says.
    pub fn parse(line: &str) -> Result<Trigger, String> {
        let mut w = words(line);
        if w.first().is_some_and(|k| AMOUNTS.contains(&k.as_str())) {
            join_units(&mut w);
        }
        let arg = |i: usize| w.get(i).map(String::as_str);
        let folder = |i: usize| -> Result<String, String> {
            match arg(i) {
                Some(f) => expand(f),
                None => Err(format!("“{line}” needs a folder.")),
            }
        };
        // File name templates: the words from `i` on, each one or several split by `;`
        // (`*.zip *.rar`, `"*.zip;*.rar"`), kept as one, split by `;`; all files when none.
        let templates = |i: usize| {
            let t: Vec<&str> = w
                .iter()
                .skip(i)
                .flat_map(|t| t.split(';'))
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .collect();
            if t.is_empty() {
                "*".to_string()
            } else {
                t.join(";")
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
                pattern: templates(2),
                changed: kind == "changed",
            }),
            "device" => Ok(Trigger::Device {
                name: arg(1).unwrap_or("*").to_string(),
            }),
            "daily" => match arg(1) {
                None => Ok(Trigger::Daily { at: 0 }),
                Some(t) => clock(t, true)
                    .filter(|_| w.len() == 2)
                    .map(|at| Trigger::Daily { at })
                    .ok_or_else(|| format!("“{line}”: give the time as 09:30, 9am or 9:30pm.")),
            },
            kind @ ("hourly" | "weekly" | "weekdays" | "weekends" | "monthly" | "yearly") => {
                let cron = calendar(kind, &w[1..]).map_err(|e| format!("“{line}”: {e}"))?;
                Ok(Trigger::Cron {
                    text: line.trim().to_string(),
                    cron,
                })
            }
            at if at.starts_with('@') && w.len() == 1 => {
                let cron = crate::cron::Cron::parse(at).map_err(|e| format!("“{line}”: {e}."))?;
                Ok(Trigger::Cron {
                    text: at.to_string(),
                    cron,
                })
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
            kind @ ("removed" | "renamed") => {
                let (folder, pattern) = (folder(1)?, templates(2));
                Ok(if kind == "removed" {
                    Trigger::Removed { folder, pattern }
                } else {
                    Trigger::Renamed { folder, pattern }
                })
            }
            "grown" => Ok(Trigger::Grown {
                folder: folder(1)?,
                bytes: size(arg(2), line)?,
            }),
            "stale" => {
                // The age may be left out: 30 days.
                let (secs, from) = match arg(2).map(|a| duration(Some(a), line)) {
                    Some(Ok(s)) => (s, 3),
                    Some(Err(e)) if arg(2).is_some_and(looks_like_amount) => return Err(e),
                    _ => (30 * 86_400, 2),
                };
                Ok(Trigger::Stale {
                    folder: folder(1)?,
                    secs,
                    pattern: templates(from),
                })
            }
            kind @ ("disk" | "mounted" | "ejected") => {
                let (only, at) = match (kind, arg(1)) {
                    ("disk", Some(c @ ("mounted" | "ejected"))) => {
                        (Some(if c == "mounted" { "mounted" } else { "ejected" }), 2)
                    }
                    ("disk", _) => (None, 1),
                    ("mounted", _) => (Some("mounted"), 1),
                    _ => (Some("ejected"), 1),
                };
                Ok(Trigger::Disk {
                    name: arg(at).unwrap_or("*").to_string(),
                    only,
                })
            }
            "low-space" => {
                // The folder and the amount may each be left out: your home folder's disk, 10%.
                let (at, amount) = match (arg(1), arg(2)) {
                    (Some(f), Some(a)) => (expand(f)?, a),
                    (Some(a), None) if looks_like_amount(a) => (expand("~")?, a),
                    (Some(f), None) => (expand(f)?, "10%"),
                    (None, _) => (expand("~")?, "10%"),
                };
                let free = match amount.strip_suffix('%') {
                    Some(p) => match p.parse::<u8>() {
                        Ok(p @ 1..=99) => Free::Percent(p),
                        _ => return Err(format!("“{line}”: a percent from 1% to 99%.")),
                    },
                    None => Free::Bytes(size(Some(amount), line)?),
                };
                Ok(Trigger::LowSpace { folder: at, free })
            }
            "idle" => Ok(Trigger::Idle {
                // Left out: 10 minutes.
                secs: match arg(1) {
                    None => 600,
                    a => duration(a, line)?,
                },
            }),
            "wake" => Ok(Trigger::Wake),
            "power" => Ok(Trigger::Power {
                battery: match arg(1) {
                    None => None,
                    Some("battery") => Some(true),
                    Some("plugged") => Some(false),
                    Some(_) => {
                        return Err(format!("“{line}”: power, power battery or power plugged."));
                    }
                },
            }),
            "battery" if w.len() == 1 => Ok(Trigger::Power {
                battery: Some(true),
            }),
            "plugged" if w.len() == 1 => Ok(Trigger::Power {
                battery: Some(false),
            }),
            "network" => {
                let (only, at) = match arg(1) {
                    Some("joined") => (Some("joined"), 2),
                    Some("left") => (Some("left"), 2),
                    _ => (None, 1),
                };
                Ok(Trigger::Network {
                    name: arg(at).unwrap_or("*").to_string(),
                    only,
                })
            }
            "transfer-failed" => Ok(Trigger::TransferFailed),
            "indexed" => Ok(Trigger::Indexed),
            "after" => Ok(Trigger::After {
                script: arg(1)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| format!("“{line}” needs a script's name, as after \"tidy\"."))?
                    .to_string(),
            }),
            "quit" => Ok(Trigger::Quit),
            "opened" => Ok(Trigger::Opened {
                pattern: templates(1),
            }),
            "clipboard" => match arg(1) {
                None => Ok(Trigger::Clipboard {
                    only: None,
                    pattern: "*".into(),
                }),
                Some("files") => Ok(Trigger::Clipboard {
                    only: Some("files"),
                    pattern: templates(2),
                }),
                Some("text") => Ok(Trigger::Clipboard {
                    only: Some("text"),
                    pattern: templates(2),
                }),
                Some("picture") if w.len() == 2 => Ok(Trigger::Clipboard {
                    only: Some("picture"),
                    pattern: "*".into(),
                }),
                Some(_) => Err(format!(
                    "“{line}”: say what's copied, as clipboard files *.pdf, clipboard text \
                     https://* or clipboard picture."
                )),
            },
            other => Err(format!(
                "There's no rule “{other}”: added, changed, removed, renamed, grown, stale, \
                 device, disk, mounted, ejected, low-space, daily, hourly, weekly, weekdays, \
                 weekends, monthly, yearly, every, cron, start, idle, wake, power, battery, \
                 plugged, network, search, indexed, copied, transfer-failed, deleting, conflict, \
                 after, opened, clipboard or quit."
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
            Trigger::Removed { .. } => "removed",
            Trigger::Renamed { .. } => "renamed",
            Trigger::Grown { .. } => "grown",
            Trigger::Stale { .. } => "stale",
            Trigger::Disk { .. } => "disk",
            Trigger::LowSpace { .. } => "low-space",
            Trigger::Idle { .. } => "idle",
            Trigger::Wake => "wake",
            Trigger::Power { .. } => "power",
            Trigger::Network { .. } => "network",
            Trigger::TransferFailed => "transfer-failed",
            Trigger::Indexed => "indexed",
            Trigger::After { .. } => "after",
            Trigger::Quit => "quit",
            Trigger::Opened { .. } => "opened",
            Trigger::Clipboard { .. } => "clipboard",
        }
    }

    /// Whether only the app sees it happen: those run there even while another runner (fsd's)
    /// runs the rest.
    pub fn app_only(&self) -> bool {
        matches!(
            self,
            Trigger::Device { .. }
                | Trigger::Copied { .. }
                | Trigger::TransferFailed
                | Trigger::Quit
                | Trigger::Opened { .. }
                | Trigger::Clipboard { .. }
        )
    }

    /// The folder whose listings it follows, for the folder rules.
    fn watches(&self) -> Option<&str> {
        match self {
            Trigger::Files { folder, .. }
            | Trigger::Removed { folder, .. }
            | Trigger::Renamed { folder, .. } => Some(folder),
            _ => None,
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
    let bad = || format!("“{line}”: give how often as 30m, 2h, 1h30m or hour.");
    let w = w.ok_or_else(bad)?;
    // A plain number is minutes.
    if let Ok(n) = w.parse::<u32>() {
        return if n == 0 { Err(bad()) } else { Ok(n) };
    }
    let secs = duration(Some(w), line).map_err(|_| bad())?;
    if secs < 60 || secs % 60 != 0 {
        return Err(format!(
            "“{line}”: give how often in whole minutes: 1m at least."
        ));
    }
    u32::try_from(secs / 60).map_err(|_| bad())
}

/// The kinds whose amounts may be written apart from their units: `30 days`, `20 GB`, `10 %`.
const AMOUNTS: [&str; 11] = [
    "every",
    "idle",
    "stale",
    "grown",
    "low-space",
    "search",
    "daily",
    "weekly",
    "weekdays",
    "weekends",
    "monthly",
];

/// Words a number's unit may be, written apart from it.
const UNITS: [&str; 39] = [
    "s", "sec", "secs", "second", "seconds", "m", "min", "mins", "minute", "minutes", "h", "hr",
    "hrs", "hour", "hours", "d", "day", "days", "w", "wk", "wks", "week", "weeks", "b", "kb", "mb",
    "gb", "tb", "kib", "mib", "gib", "tib", "k", "g", "t", "%", "bytes", "am", "pm",
];

/// Joins a number and the unit after it: "30" "days" is "30days".
fn join_units(w: &mut Vec<String>) {
    let mut i = 1;
    while i + 1 < w.len() {
        let number = !w[i].is_empty() && w[i].chars().all(|c| c.is_ascii_digit() || c == '.');
        if number && UNITS.contains(&w[i + 1].to_ascii_lowercase().as_str()) {
            let unit = w.remove(i + 1);
            w[i].push_str(&unit);
        }
        i += 1;
    }
}

/// Whether `w` looks like an amount (starts with a number), not a folder or a name template
/// (`2024*.pdf`).
fn looks_like_amount(w: &str) -> bool {
    w.starts_with(|c: char| c.is_ascii_digit()) && !w.contains(['*', '?', '/', ';'])
}

/// "90s", "10m", "2h", "1h30m", "30d", "2w", "1.5h", "30days", "hour" as seconds: at least one.
fn duration(w: Option<&str>, line: &str) -> Result<u64, String> {
    let bad = || format!("“{line}”: give how long as 10m, 2h, 1h30m, 30d or 2w.");
    let w = w.ok_or_else(bad)?.to_ascii_lowercase();
    // A unit alone is one of it: "hour".
    let w = if w.starts_with(|c: char| c.is_ascii_alphabetic()) {
        format!("1{w}")
    } else {
        w
    };
    let mut rest = w.as_str();
    let mut secs = 0f64;
    while !rest.is_empty() {
        let n_end = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        let (n, more) = rest.split_at(n_end);
        let u_end = more
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(more.len());
        let (unit, more) = more.split_at(u_end);
        let n: f64 = n.parse().map_err(|_| bad())?;
        let each = match unit {
            "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
            "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
            "d" | "day" | "days" => 86_400.0,
            "w" | "wk" | "wks" | "week" | "weeks" => 7.0 * 86_400.0,
            _ => return Err(bad()),
        };
        secs += n * each;
        rest = more;
    }
    if !(secs >= 1.0 && secs < u64::MAX as f64) {
        return Err(bad());
    }
    Ok(secs.round() as u64)
}

/// A time of day as minutes after midnight: "09:30", "21:30", "9am", "9:30pm", "noon",
/// "midnight", and (`bare`) "9", an hour alone.
fn clock(t: &str, bare: bool) -> Option<u32> {
    let t = t.to_ascii_lowercase();
    match t.as_str() {
        "noon" => return Some(720),
        "midnight" => return Some(0),
        _ => {}
    }
    let (t, half) = match (t.strip_suffix("am"), t.strip_suffix("pm")) {
        (Some(t), _) => (t, Some(false)),
        (_, Some(t)) => (t, Some(true)),
        _ => (t.as_str(), None),
    };
    let (h, m) = match t.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        Some(_) => return None,
        None if bare || half.is_some() => (t.parse::<u32>().ok()?, 0),
        None => return None,
    };
    if m >= 60 {
        return None;
    }
    let h = match half {
        None if h < 24 => h,
        Some(pm) if (1..=12).contains(&h) => h % 12 + if pm { 12 } else { 0 },
        _ => return None,
    };
    Some(h * 60 + m)
}

/// The schedule `hourly [MM]`, `weekly [DAYS] [TIME]`, `weekdays [TIME]`, `weekends [TIME]`,
/// `monthly [DAY] [TIME]` or `yearly` says, as cron's.
fn calendar(kind: &str, args: &[String]) -> Result<crate::cron::Cron, String> {
    let at = |a: Option<&String>| -> Result<u32, String> {
        match a {
            None => Ok(0),
            Some(t) => {
                clock(t, false).ok_or_else(|| format!("give the time as 09:30 or 9am, not “{t}”."))
            }
        }
    };
    let text = match (kind, args) {
        ("hourly", []) => "0 * * * *".to_string(),
        ("hourly", [m]) => {
            let m: u32 = m
                .trim_start_matches(':')
                .parse()
                .ok()
                .filter(|m| *m < 60)
                .ok_or_else(|| format!("give the minute past the hour as :15, not “{m}”."))?;
            format!("{m} * * * *")
        }
        ("weekdays" | "weekends", [] | [_]) => {
            let t = at(args.first())?;
            let days = if kind == "weekdays" {
                "mon-fri"
            } else {
                "sat,sun"
            };
            format!("{} {} * * {days}", t % 60, t / 60)
        }
        ("weekly", [] | [_] | [_, _]) => {
            // The days, then the time; either may be left out (Sunday, midnight).
            let (days, t) = match args {
                [d, t] => (d.as_str(), at(Some(t))?),
                [one] if clock(one, false).is_some() => ("sun", at(Some(one))?),
                [d] => (d.as_str(), 0),
                _ => ("sun", 0),
            };
            if days.chars().any(|c| c.is_ascii_digit()) {
                return Err(format!("name the days, as mon or mon,thu, not “{days}”."));
            }
            format!("{} {} * * {days}", t % 60, t / 60)
        }
        ("monthly", [] | [_] | [_, _]) => {
            // The day of the month, then the time; either may be left out (the 1st, midnight).
            let day = |d: &str| -> Result<u32, String> {
                d.trim_end_matches(|c: char| c.is_ascii_alphabetic())
                    .parse()
                    .ok()
                    .filter(|d| (1..=31).contains(d))
                    .ok_or_else(|| format!("give the day of the month as 1 to 31, not “{d}”."))
            };
            let (d, t) = match args {
                [d, t] => (day(d)?, at(Some(t))?),
                [one] if clock(one, false).is_some() => (1, at(Some(one))?),
                [d] => (day(d)?, 0),
                _ => (1, 0),
            };
            format!("{} {} {d} * *", t % 60, t / 60)
        }
        ("yearly", []) => "0 0 1 1 *".to_string(),
        _ => return Err(format!("too many words after {kind}.")),
    };
    crate::cron::Cron::parse(&text).map_err(|e| format!("{e}."))
}

/// "20GB", "500MB", "1.5TB" (1000s, as the Finder counts), "4GiB" (1024s) as bytes.
fn size(w: Option<&str>, line: &str) -> Result<u64, String> {
    let bad = || format!("“{line}”: give the size as 500MB, 20GB or 1.5TB.");
    let w = w.ok_or_else(bad)?;
    let at = w
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(w.len());
    let (n, unit) = w.split_at(at);
    let n: f64 = n.parse().map_err(|_| bad())?;
    let each: f64 = match unit.to_ascii_uppercase().as_str() {
        "B" => 1.0,
        "KB" | "K" => 1e3,
        "MB" | "M" => 1e6,
        "GB" | "G" => 1e9,
        "TB" | "T" => 1e12,
        "KIB" => 1024.0,
        "MIB" => 1024f64.powi(2),
        "GIB" => 1024f64.powi(3),
        "TIB" => 1024f64.powi(4),
        _ => return Err(bad()),
    };
    let b = n * each;
    if !(b >= 1.0 && b < u64::MAX as f64) {
        return Err(bad());
    }
    Ok(b as u64)
}

/// Bytes as people read them: "21.3 GB".
fn size_words(b: u64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB", "PB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1000.0 && i < units.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} bytes")
    } else {
        format!("{v:.1} {}", units[i])
    }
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

/// Whether `name` fits `pattern`, or one of its templates split by `;` (`*.zip;*.rar`).
fn fits(pattern: &str, name: &str) -> bool {
    let n: Vec<char> = name.to_lowercase().chars().collect();
    pattern.split(';').any(|t| {
        let p: Vec<char> = t.trim().to_lowercase().chars().collect();
        !p.is_empty() && crate::find::glob(&p, &n)
    })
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
    /// For a name taken: the name, and the file being copied. A network's name.
    pub name: Option<String>,
    pub from: Option<String>,
    /// For files renamed: where each of `paths` was before.
    pub old: Vec<String>,
    /// What happened: "mounted" or "ejected" (a disk), "battery" or "plugged" (power), "joined"
    /// or "left" (a network), "files", "text" or "picture" (copied to the clipboard).
    pub change: Option<String>,
    /// A folder's size (grown), a disk's free space (low-space).
    pub bytes: Option<u64>,
    /// Why a copy failed; the error of the run an `after` rule follows.
    pub error: Option<String>,
    /// The script whose run an `after` rule follows.
    pub after: Option<String>,
    /// The text copied to the clipboard.
    pub text: Option<String>,
    /// The picture copied to the clipboard: its bytes. `name` is one it can be saved under.
    #[serde(skip)]
    pub picture: Option<Arc<[u8]>>,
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
        t.set(
            "old",
            lua.create_sequence_from(e.old.iter().map(String::as_str))?,
        )?;
        t.set("change", e.change.as_deref())?;
        t.set("bytes", e.bytes.map(|b| b.min(i64::MAX as u64) as i64))?;
        t.set("error", e.error.as_deref())?;
        t.set("after", e.after.as_deref())?;
        t.set("text", e.text.as_deref())?;
        if let Some(p) = &e.picture {
            t.set("picture", lua.create_string(p)?)?;
        }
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
    /// What it waits for before it runs: its script's `--@if` lines.
    pub when: Vec<Condition>,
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
            let when: Result<Vec<Condition>, String> =
                s.when.iter().map(|w| Condition::parse(w)).collect();
            let (trigger, when) = match when {
                Ok(when) => (Trigger::parse(on), when),
                Err(e) => (Err(e), vec![]),
            };
            out.push(Rule {
                script: s.clone(),
                on: on.clone(),
                trigger,
                when,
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

/// Whether a rule that runs is about the clipboard: it's looked at only then.
pub fn wants_clipboard() -> bool {
    ACTIVE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|r| matches!(r.trigger, Ok(Trigger::Clipboard { .. })))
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
        Trigger::Removed { folder, pattern } | Trigger::Renamed { folder, pattern } => {
            // Files there stand in for those gone or renamed.
            let mut files: Vec<Entry> = pc
                .listdir(folder)
                .map_err(|e| format!("Can't list {folder}: {e}"))?
                .into_iter()
                .filter(|e| !e.dir && fits(pattern, &e.name))
                .collect();
            files.sort_by_key(|e| std::cmp::Reverse(e.mtime));
            event.paths = files.into_iter().take(3).map(|e| e.path).collect();
            if matches!(trigger, Trigger::Renamed { .. }) {
                event.old = event
                    .paths
                    .iter()
                    .map(|p| device::join(folder, &format!("old {}", device::basename(p))))
                    .collect();
            }
            event.folder = Some(folder.clone());
            dir = folder.clone();
        }
        Trigger::Grown { folder, .. } => {
            event.bytes = folder_bytes(&pc, folder).map(|(b, _)| b);
            event.folder = Some(folder.clone());
            dir = folder.clone();
        }
        Trigger::Stale {
            folder,
            secs,
            pattern,
        } => {
            event.paths = stale_files(&pc, folder, *secs, pattern);
            event.folder = Some(folder.clone());
            dir = folder.clone();
        }
        Trigger::Disk { only, .. } => {
            let (name, at) = crate::platform::drives()
                .into_iter()
                .next()
                .unwrap_or_else(|| ("Example disk".into(), home.clone()));
            event.device = Some(name);
            event.folder = Some(at.clone());
            event.change = Some(only.unwrap_or("mounted").into());
            dir = at;
        }
        Trigger::LowSpace { folder, .. } => {
            event.bytes = crate::platform::free_space(folder).map(|(f, _)| f);
            event.folder = Some(folder.clone());
            dir = folder.clone();
        }
        Trigger::Power { battery } => {
            let now = battery.or(crate::platform::on_battery()).unwrap_or(false);
            event.change = Some(if now { "battery" } else { "plugged" }.into());
        }
        Trigger::Network { only, .. } => {
            event.name = crate::platform::network().filter(|n| !n.is_empty());
            event.change = Some(only.unwrap_or("joined").into());
        }
        Trigger::TransferFailed => {
            event.paths = vec![device::join(&home, "example.txt")];
            event.folder = Some(home.clone());
            event.device = Some(pc.label());
            event.error = Some("An example: the disk is full.".into());
        }
        Trigger::After { script } => {
            event.after = Some(script.clone());
        }
        // An example, never what's on the clipboard now.
        Trigger::Clipboard { only, .. } => match only.unwrap_or("text") {
            "files" => {
                event.change = Some("files".into());
                event.paths = vec![device::join(&home, "example.txt")];
            }
            "picture" => {
                let mut png = std::io::Cursor::new(vec![]);
                image::DynamicImage::new_rgb8(1, 1)
                    .write_to(&mut png, image::ImageFormat::Png)
                    .map_err(|e| e.to_string())?;
                event.change = Some("picture".into());
                event.name = Some("picture.png".into());
                event.picture = Some(png.into_inner().into());
            }
            _ => {
                event.change = Some("text".into());
                event.text = Some("https://example.com/example.txt".into());
            }
        },
        Trigger::Opened { .. } => {
            event.paths = vec![device::join(&home, "example.txt")];
            event.folder = Some(home.clone());
            event.device = Some(pc.label());
        }
        Trigger::Daily { .. }
        | Trigger::Every { .. }
        | Trigger::Cron { .. }
        | Trigger::Start
        | Trigger::Idle { .. }
        | Trigger::Wake
        | Trigger::Indexed
        | Trigger::Quit => {}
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
    run_rule_in(rule, on, event, why, &RULE_STOP, RULE_LIMIT)
}

fn run_rule_in(
    rule: &Rule,
    on: &On,
    event: Event,
    why: String,
    stop: &'static AtomicBool,
    limit: Duration,
) -> Ran {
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
        stop,
        limit,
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

/// As the app quits: its `quit` rules, one after another, within QUIT_LIMIT together (the app
/// waits). A rule whose `--@if` doesn't hold is left out, as it can't wait. What they say is
/// only logged: the window is going.
pub fn at_quit(pc: Arc<Device>) {
    let rules: Vec<Rule> = active()
        .into_iter()
        .filter(|r| matches!(r.trigger, Ok(Trigger::Quit)))
        .collect();
    let start = Instant::now();
    for rule in rules {
        let left = QUIT_LIMIT.saturating_sub(start.elapsed());
        if left.is_zero() {
            break;
        }
        if !rule.when.iter().all(Condition::holds) {
            continue;
        }
        let event = Event {
            kind: "quit".into(),
            rule: rule.on.clone(),
            device: Some(pc.label()),
            ..Default::default()
        };
        let on = On {
            dev: pc.clone(),
            dir: home_dir(),
            items: vec![],
            searched: None,
        };
        let ran = run_rule_in(&rule, &on, event, "Ferry quit".into(), &QUIT_STOP, left);
        if let Some(e) = ran.error {
            eprintln!("Rule {} (at quit): {e}", ran.script);
        }
    }
}

fn home_dir() -> String {
    dirs::home_dir()
        .map(|h| crate::platform::app_path(&h))
        .unwrap_or_else(|| "/".into())
}

/// The bytes in `dir` and the folders in it, and whether that's all of them: fsd's count where it
/// has one, else a walk of up to WALK_MAX entries (a part, then).
fn folder_bytes(pc: &Device, dir: &str) -> Option<(u64, bool)> {
    #[cfg(feature = "fsd")]
    if let Some(f) = crate::fsd::folder_size(dir) {
        // The folders fsd leaves out (`.git`, `node_modules`...) are measured here.
        let mut bytes = f.bytes;
        let mut whole = true;
        for s in &f.skipped {
            let (b, w) = walk_bytes(pc, &crate::platform::app_path(s));
            bytes += b;
            whole &= w;
        }
        return Some((bytes, whole));
    }
    pc.stat(dir).ok().flatten()?;
    Some(walk_bytes(pc, dir))
}

fn walk_bytes(pc: &Device, dir: &str) -> (u64, bool) {
    let (mut bytes, mut seen, mut todo) = (0u64, 0usize, vec![dir.to_string()]);
    while let Some(d) = todo.pop() {
        let Ok(es) = pc.listdir(&d) else {
            continue;
        };
        for e in es {
            seen += 1;
            if seen > WALK_MAX {
                return (bytes, false);
            }
            if e.dir {
                todo.push(e.path);
            } else {
                bytes += e.size;
            }
        }
    }
    (bytes, true)
}

/// The files in `dir` (and the folders in it) whose names fit `pattern`, not changed for `secs`,
/// the oldest first: up to NEW_FOLDER_MAX of them, of WALK_MAX entries looked at.
fn stale_files(pc: &Device, dir: &str, secs: u64, pattern: &str) -> Vec<String> {
    let before = now_secs().saturating_sub(secs.min(i64::MAX as u64) as i64);
    let (mut out, mut seen, mut todo) = (vec![], 0usize, vec![dir.to_string()]);
    'walk: while let Some(d) = todo.pop() {
        let Ok(es) = pc.listdir(&d) else {
            continue;
        };
        for e in es {
            seen += 1;
            if seen > WALK_MAX {
                break 'walk;
            }
            if e.name.starts_with('.') {
                continue;
            }
            if e.dir {
                todo.push(e.path);
            } else if e.mtime < before && !unfinished(&e.name) && fits(pattern, &e.name) {
                out.push((e.mtime, e.path));
            }
        }
    }
    out.sort();
    out.into_iter()
        .take(NEW_FOLDER_MAX)
        .map(|(_, p)| p)
        .collect()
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
                ));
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

/// Everything `entries` (a folder's listing, as `Work::seen` keeps it) holds, as gone from `dir`.
fn gone_of(dir: &str, entries: &HashMap<String, (u64, i64, bool)>) -> Vec<Gone> {
    entries
        .iter()
        .map(|(name, &(size, mtime, dir_))| Gone {
            path: device::join(dir, name),
            size,
            mtime,
            dir: dir_,
        })
        .collect()
}

/// Pairs what's gone with what's new, alike (a file of the same size and time, a folder of the
/// same time), as (old, new) paths: renamed or moved. One of the same name, then one in the same
/// folder, is taken first. A folder paired takes what was in it, which isn't paired again.
/// Leaves in `gone` what wasn't paired.
fn pair_renames(gone: &mut Vec<Gone>, new: &mut Vec<Entry>) -> Vec<(String, String)> {
    gone.sort_by(|a, b| a.path.len().cmp(&b.path.len()).then(a.path.cmp(&b.path)));
    let mut pairs: Vec<(String, String)> = vec![];
    let mut left: Vec<Gone> = vec![];
    let mut taken = vec![false; new.len()];
    let mut moved: Vec<(String, String)> = vec![];
    for g in gone.drain(..) {
        if moved.iter().any(|(old, _)| under(&g.path, old)) {
            continue;
        }
        let alike = |e: &Entry| e.dir == g.dir && e.mtime == g.mtime && (g.dir || e.size == g.size);
        let name = device::basename(&g.path);
        let parent = device::dirname(&g.path);
        let free: Vec<usize> = (0..new.len())
            .filter(|&i| {
                !taken[i]
                    && alike(&new[i])
                    && !moved.iter().any(|(_, now)| under(&new[i].path, now))
            })
            .collect();
        let pick = free
            .iter()
            .find(|&&i| new[i].name == name)
            .or_else(|| {
                free.iter()
                    .find(|&&i| device::dirname(&new[i].path) == parent)
            })
            .or_else(|| free.first())
            .copied();
        match pick {
            Some(i) => {
                taken[i] = true;
                if g.dir {
                    moved.push((g.path.clone(), new[i].path.clone()));
                }
                pairs.push((g.path, new[i].path.clone()));
            }
            None => left.push(g),
        }
    }
    *gone = left;
    let mut i = 0;
    new.retain(|_| {
        i += 1;
        !taken[i - 1]
    });
    pairs
}

/// "30 days", "2 hours", "10 minutes": how long `secs` is, roughly.
fn age_words(secs: u64) -> String {
    let (n, unit) = match secs {
        s if s >= 7 * 86_400 && s % (7 * 86_400) == 0 => (s / (7 * 86_400), "week"),
        s if s >= 86_400 => (s / 86_400, "day"),
        s if s >= 3600 => (s / 3600, "hour"),
        s if s >= 60 => (s / 60, "minute"),
        s => (s, "second"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// What the runner is told.
enum Input {
    /// These folders of the computer changed; None: any may have.
    Folders(Option<Vec<String>>),
    Device(On),
    Copied(On),
    /// A copy or move of `on.items` into `to` failed, or skipped some: why.
    Failed {
        on: On,
        to: String,
        error: String,
    },
    /// The preview shows `on.items[0]`.
    Opened(On),
    Clipboard(Copied),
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

    /// A copy or move of `on.items` (on `on.dev`) into the folder `to` failed or skipped files:
    /// `error` says why.
    pub fn failed(&self, on: On, to: String, error: String) {
        let _ = self.tx.send(Input::Failed { on, to, error });
    }

    /// The preview shows the file `on.items[0]`: `opened` rules take it once it has stayed there
    /// OPEN_SETTLE.
    pub fn opened(&self, on: On) {
        let _ = self.tx.send(Input::Opened(on));
    }

    /// Something was copied to the system's clipboard. Tell it only while `wants_clipboard`, and
    /// never of what its owner marked as private.
    pub fn clipboard(&self, copied: Copied) {
        let _ = self.tx.send(Input::Clipboard(copied));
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

/// A file or folder no longer where it was listed.
#[derive(Clone, Debug)]
struct Gone {
    path: String,
    size: u64,
    mtime: i64,
    dir: bool,
}

/// A rule by its script and line.
type Key = (String, String);

/// What the computer was like when last looked at, for the rules about its changes.
#[derive(Default)]
struct Looks {
    /// When each look is next due, by what it's of (a rule's key for one rule's).
    next: HashMap<String, Instant>,
    disks: Option<Vec<(String, String)>>,
    battery: Option<Option<bool>>,
    network: Option<String>,
    crawl: Option<u64>,
    /// Per rule: whether what it's about held at its last look (grown, low-space, idle), so it
    /// runs as that starts, not each look while it lasts.
    was: HashMap<Key, bool>,
}

impl Looks {
    /// Whether the look `what` is due: it's then next due `every` from now.
    fn due(&mut self, what: &str, every: Duration) -> bool {
        let now = Instant::now();
        if self.next.get(what).is_some_and(|t| *t > now) {
            return false;
        }
        self.next.insert(what.into(), now + every);
        true
    }
}

fn key_text(k: &Key) -> String {
    format!("{}\n{}", k.0, k.1)
}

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
    /// Rules' events waiting for their `--@if` to hold: what each runs on, its event and why.
    held: HashMap<Key, (On, Event, String)>,
    looks: Looks,
    /// The file the preview showed last, and since when, for `opened`.
    opened: Option<(On, Instant)>,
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
            held: HashMap::new(),
            looks: Looks::default(),
            opened: None,
        }
    }

    fn run(mut self, rx: Receiver<Input>) {
        // Read again only once changed: the preview tells of each file the cursor passes.
        let mut stale = true;
        let _held = loop {
            if let Some(f) = hold_runner() {
                break f;
            }
            // Another runs them (fsd's, while the app is closed too): folders, schedules and the
            // computer are its to see, as it looks at the same ones. Only the app sees devices
            // connect, its own copies and its preview, so those rules run here meanwhile.
            let wait = if self.opened.is_some() {
                Duration::from_millis(500)
            } else {
                Duration::from_secs(15)
            };
            match rx.recv_timeout(wait) {
                Ok(Input::Folders(_)) => {}
                Ok(Input::Refresh) => stale = true,
                Ok(input) => {
                    if stale {
                        self.rules = refresh();
                        stale = false;
                    }
                    self.app_input(input);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.opened_settled();
            if !self.held.is_empty() && self.looks.due("held", Duration::from_secs(15)) {
                self.release_held();
            }
        };
        self.refresh();
        for rule in self.rules.clone() {
            if matches!(rule.trigger, Ok(Trigger::Start)) {
                self.fire(&rule, None, "Ferry started".into());
            }
        }
        loop {
            let wait = if self.waiting.is_empty() && self.opened.is_none() {
                Duration::from_secs(15)
            } else {
                Duration::from_millis(500)
            };
            let before = SystemTime::now();
            match rx.recv_timeout(wait) {
                Ok(Input::Folders(dirs)) => self.folders(dirs),
                Ok(Input::Refresh) => self.refresh(),
                Ok(input) => self.app_input(input),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            // The wait's deadline doesn't count time asleep, but the clock does.
            if SystemTime::now()
                .duration_since(before)
                .is_ok_and(|d| d > wait + SLEPT)
            {
                self.woke();
            }
            self.settled();
            self.opened_settled();
            if Instant::now() >= self.next_schedule {
                self.next_schedule = Instant::now() + Duration::from_secs(15);
                self.schedules();
                self.searches();
                self.computer();
                self.release_held();
            }
        }
    }

    /// What only the app tells of.
    fn app_input(&mut self, input: Input) {
        match input {
            Input::Device(on) => self.device(on),
            Input::Copied(on) => self.copied(on),
            Input::Failed { on, to, error } => self.failed(on, to, error),
            Input::Opened(on) => self.opened = Some((on, Instant::now())),
            Input::Clipboard(copied) => self.clipboard(copied),
            Input::Folders(_) | Input::Refresh => {}
        }
    }

    fn refresh(&mut self) {
        self.rules = refresh();
        let keys: HashSet<_> = self.rules.iter().map(Rule::key).collect();
        self.searches.retain(|k, _| keys.contains(k));
        self.held.retain(|k, _| keys.contains(k));
        self.looks.was.retain(|k, _| keys.contains(k));
        self.waiting.retain(|_, w| {
            w.rules.retain(|k| keys.contains(k));
            !w.rules.is_empty()
        });
        // A folder rule's folder is known from the start, so only what comes after is new.
        for f in self.watched() {
            if !self.seen.contains_key(&f) {
                self.relist(&f);
            }
        }
    }

    /// Lists `dir` again, keeping what's in it: what was new or changed since the last listing
    /// (all its files changed after `since`, when it wasn't listed before), and what's gone.
    fn relist(&mut self, dir: &str) -> (Vec<(Entry, bool)>, Vec<Gone>) {
        let old = self.seen.get(dir);
        let Ok(es) = self.pc.listdir(dir) else {
            // The folder itself is gone (or can't be read): so is all it held.
            let gone = old.map(|o| gone_of(dir, o)).unwrap_or_default();
            self.seen.remove(dir);
            return (vec![], gone);
        };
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
        let gone: Vec<Gone> = match old {
            Some(o) => {
                let now: HashSet<&str> = es.iter().map(|e| e.name.as_str()).collect();
                let mut g: Vec<Gone> = gone_of(dir, o)
                    .into_iter()
                    .filter(|g| !now.contains(device::basename(&g.path)))
                    .collect();
                g.sort_by(|a, b| a.path.cmp(&b.path));
                g
            }
            None => vec![],
        };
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
        (out, gone)
    }

    /// What was known in the folder `dir` and the folders in it, now gone with it: forgotten.
    fn forget_under(&mut self, dir: &str) -> Vec<Gone> {
        let keys: Vec<String> = self
            .seen
            .keys()
            .filter(|k| under(k, dir) && !dir.is_empty())
            .cloned()
            .collect();
        let mut out = vec![];
        for k in keys {
            if let Some(o) = self.seen.remove(&k) {
                out.extend(gone_of(&k, &o));
            }
        }
        out
    }

    fn watched(&self) -> Vec<String> {
        self.rules
            .iter()
            .filter_map(|r| r.trigger.as_ref().ok().and_then(Trigger::watches))
            .map(String::from)
            .collect()
    }

    fn folders(&mut self, dirs: Option<Vec<String>>) {
        let watching: Vec<Rule> = self
            .rules
            .iter()
            .filter(|r| r.trigger.as_ref().ok().and_then(Trigger::watches).is_some())
            .cloned()
            .collect();
        if watching.is_empty() {
            return;
        }
        let dirs = dirs.unwrap_or_else(|| self.seen.keys().cloned().collect());
        let (mut new, mut gone): (Vec<Entry>, Vec<Gone>) = (vec![], vec![]);
        // The files seen new or changed, with the rules whose folders hold them.
        let mut files: Vec<(Entry, bool, Vec<&Rule>)> = vec![];
        for dir in dirs {
            let for_dir: Vec<&Rule> = watching
                .iter()
                .filter(|r| {
                    r.trigger
                        .as_ref()
                        .ok()
                        .and_then(Trigger::watches)
                        .is_some_and(|f| under(&dir, f))
                })
                .collect();
            if for_dir.is_empty() {
                continue;
            }
            let (mut found, lost) = self.relist(&dir);
            for g in lost.iter().filter(|g| g.dir) {
                let inside = self.forget_under(&g.path);
                gone.extend(inside);
            }
            gone.extend(lost);
            // A folder moved in brings its files: each is new.
            let mut more = vec![];
            for (e, _) in found.iter().filter(|(e, _)| e.dir) {
                more.extend(self.tree(&e.path));
            }
            found.extend(more.into_iter().map(|e| (e, false)));
            new.extend(
                found
                    .iter()
                    .filter(|(_, changed)| !changed)
                    .map(|(e, _)| e.clone()),
            );
            files.extend(
                found
                    .into_iter()
                    .filter(|(e, _)| !e.dir && !unfinished(&e.name))
                    .map(|(e, changed)| (e, changed, for_dir.clone())),
            );
        }
        // Renames are paired first: a file renamed or moved within a rule's folder isn't new
        // to it (its `renamed` rule has it), though one moved in from elsewhere is.
        let pairs = if gone.is_empty() {
            vec![]
        } else {
            pair_renames(&mut gone, &mut new)
        };
        for (e, changed, for_dir) in files {
            let was = pairs
                .iter()
                .find(|(_, now)| *now == e.path)
                .map(|(old, _)| old.as_str());
            let keys: Vec<(String, String)> = for_dir
                .iter()
                .filter(|r| match &r.trigger {
                    Ok(Trigger::Files {
                        folder,
                        pattern,
                        changed: also,
                    }) => {
                        (*also || !changed)
                            && fits(pattern, &e.name)
                            && !was.is_some_and(|old| under(old, folder))
                    }
                    _ => false,
                })
                .map(|r| r.key())
                .collect();
            if keys.is_empty() {
                continue;
            }
            {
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
        if !gone.is_empty() || !pairs.is_empty() {
            self.gone(gone, pairs);
        }
    }

    /// Runs the `renamed` rules on `pairs` (what was gone and new in the same look, alike:
    /// `pair_renames`), and the `removed` ones on what's `gone` besides.
    fn gone(&mut self, gone: Vec<Gone>, pairs: Vec<(String, String)>) {
        for rule in self.rules.clone() {
            match &rule.trigger {
                Ok(Trigger::Removed { folder, pattern }) => {
                    let paths: Vec<String> = gone
                        .iter()
                        .filter(|g| {
                            under(&g.path, folder) && fits(pattern, device::basename(&g.path))
                        })
                        .map(|g| g.path.clone())
                        .collect();
                    if paths.is_empty() {
                        continue;
                    }
                    let why = match paths.len() {
                        1 => format!("Gone: {}", device::basename(&paths[0])),
                        n => format!("{n} gone from {}", device::basename(folder)),
                    };
                    let event = Event {
                        paths: paths.clone(),
                        folder: Some(folder.clone()),
                        ..self.event(&rule)
                    };
                    let on = self.on(folder, vec![]);
                    self.fire(&rule, Some((on, event)), why);
                }
                Ok(Trigger::Renamed { folder, pattern }) => {
                    let mine: Vec<&(String, String)> = pairs
                        .iter()
                        .filter(|(old, now)| {
                            (under(now, folder) || under(old, folder))
                                && (fits(pattern, device::basename(now))
                                    || fits(pattern, device::basename(old)))
                        })
                        .collect();
                    if mine.is_empty() {
                        continue;
                    }
                    let why = match mine.as_slice() {
                        [(old, now)] => format!(
                            "Renamed: {} to {}",
                            device::basename(old),
                            device::basename(now)
                        ),
                        m => format!("{} renamed in {}", m.len(), device::basename(folder)),
                    };
                    let event = Event {
                        paths: mine.iter().map(|(_, n)| n.clone()).collect(),
                        old: mine.iter().map(|(o, _)| o.clone()).collect(),
                        folder: Some(folder.clone()),
                        ..self.event(&rule)
                    };
                    let on = self.on(folder, event.paths.clone());
                    self.fire(&rule, Some((on, event)), why);
                }
                _ => {}
            }
        }
    }

    /// A rule's event, before what it's about: its kind and line, and the computer.
    fn event(&self, rule: &Rule) -> Event {
        Event {
            kind: rule
                .trigger
                .as_ref()
                .map(Trigger::kind)
                .unwrap_or_default()
                .into(),
            rule: rule.on.clone(),
            device: Some(self.pc.label()),
            ..Default::default()
        }
    }

    /// The computer's folder `dir`, with `items` picked, for a rule to run on.
    fn on(&self, dir: &str, items: Vec<String>) -> On {
        On {
            dev: self.pc.clone(),
            dir: dir.into(),
            items,
            searched: None,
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
                    } else if w.since.elapsed() >= SETTLE
                        && let Some(w) = self.waiting.remove(&p)
                    {
                        ready.push((p, w));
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

    fn failed(&mut self, on: On, to: String, error: String) {
        for rule in self.rules.clone() {
            if !matches!(rule.trigger, Ok(Trigger::TransferFailed)) {
                continue;
            }
            let event = Event {
                paths: on.items.clone(),
                folder: Some(to.clone()),
                device: Some(on.dev.label()),
                error: Some(error.clone()),
                ..self.event(&rule)
            };
            let why = format!("Copy to {} failed", device::basename(&to));
            self.fire(&rule, Some((on.clone(), event)), why);
        }
    }

    /// Runs the `opened` rules once the preview has stayed on a file OPEN_SETTLE.
    fn opened_settled(&mut self) {
        if !self
            .opened
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() >= OPEN_SETTLE)
        {
            return;
        }
        let Some((on, _)) = self.opened.take() else {
            return;
        };
        let Some(path) = on.items.first().cloned() else {
            return;
        };
        let name = device::basename(&path).to_string();
        for rule in self.rules.clone() {
            let Ok(Trigger::Opened { pattern }) = &rule.trigger else {
                continue;
            };
            if !fits(pattern, &name) {
                continue;
            }
            let event = Event {
                paths: vec![path.clone()],
                folder: Some(device::dirname(&path)),
                device: Some(on.dev.label()),
                ..self.event(&rule)
            };
            self.fire(&rule, Some((on.clone(), event)), format!("Opened {name}"));
        }
    }

    /// Runs the `clipboard` rules for what was copied. The runs' log says what kind of thing it
    /// was, never what: it's kept on disk.
    fn clipboard(&mut self, copied: Copied) {
        let copied = match copied {
            Copied::Picture(data, ext) => match crate::files::pasted::usable(data, ext) {
                Ok((data, ext)) => Copied::Picture(data, ext),
                Err(e) => {
                    eprintln!("Clipboard rules: {e}");
                    return;
                }
            },
            c => c,
        };
        let picture: Option<Arc<[u8]>> = match &copied {
            Copied::Picture(data, _) => Some(data.as_slice().into()),
            _ => None,
        };
        for rule in self.rules.clone() {
            let Ok(Trigger::Clipboard { only, pattern }) = &rule.trigger else {
                continue;
            };
            let takes = |kind: &str| only.is_none_or(|o| o == kind);
            let mut event = self.event(&rule);
            let mut on = self.on(&home_dir(), vec![]);
            let why = match &copied {
                Copied::Files(paths) if takes("files") => {
                    let mine: Vec<String> = paths
                        .iter()
                        .filter(|p| fits(pattern, device::basename(p)))
                        .cloned()
                        .collect();
                    let Some(first) = mine.first() else {
                        continue;
                    };
                    on.dir = device::dirname(first);
                    on.items = mine.clone();
                    event.change = Some("files".into());
                    event.folder = Some(on.dir.clone());
                    event.paths = mine;
                    match event.paths.len() {
                        1 => "A file copied to the clipboard".to_string(),
                        n => format!("{n} files copied to the clipboard"),
                    }
                }
                Copied::Text(text) if takes("text") => {
                    let words = text.trim();
                    let short = words.chars().nth(CLIP_PATTERN_MAX).is_none();
                    if words.is_empty() || pattern != "*" && !(short && fits(pattern, words)) {
                        continue;
                    }
                    event.change = Some("text".into());
                    event.text = Some(text.clone());
                    "Text copied to the clipboard".into()
                }
                Copied::Picture(_, ext) if takes("picture") => {
                    event.change = Some("picture".into());
                    event.name = Some(format!("picture.{ext}"));
                    event.picture = picture.clone();
                    "A picture copied to the clipboard".into()
                }
                _ => continue,
            };
            self.fire(&rule, Some((on, event)), why);
        }
    }

    fn woke(&mut self) {
        for rule in self.rules.clone() {
            if matches!(rule.trigger, Ok(Trigger::Wake)) {
                self.fire(&rule, None, "Woke from sleep".into());
            }
        }
    }

    /// The looks at the computer its rules are about, each as often as it's worth.
    fn computer(&mut self) {
        let kinds: HashSet<&'static str> = self
            .rules
            .iter()
            .filter_map(|r| r.trigger.as_ref().ok().map(Trigger::kind))
            .collect();
        if kinds.contains("disk") && self.looks.due("disk", Duration::from_secs(15)) {
            self.disks();
        }
        if kinds.contains("power") && self.looks.due("power", Duration::from_secs(15)) {
            self.power();
        }
        if kinds.contains("network") && self.looks.due("network", Duration::from_secs(30)) {
            self.network();
        }
        if kinds.contains("idle") {
            self.idle();
        }
        if kinds.contains("indexed") && self.looks.due("indexed", Duration::from_secs(60)) {
            self.indexed();
        }
        for rule in self.rules.clone() {
            let every = match &rule.trigger {
                Ok(Trigger::Grown { .. }) => Duration::from_secs(300),
                Ok(Trigger::LowSpace { .. }) => Duration::from_secs(60),
                Ok(Trigger::Stale { .. }) => Duration::from_secs(3600),
                _ => continue,
            };
            if !self.looks.due(&key_text(&rule.key()), every) {
                continue;
            }
            match &rule.trigger {
                Ok(Trigger::Grown { folder, bytes }) => self.grown(&rule, folder, *bytes),
                Ok(Trigger::LowSpace { folder, free }) => self.low_space(&rule, folder, *free),
                Ok(Trigger::Stale {
                    folder,
                    secs,
                    pattern,
                }) => self.stale(&rule, folder, *secs, pattern),
                _ => {}
            }
        }
    }

    fn disks(&mut self) {
        let now = crate::platform::drives();
        let Some(old) = self.looks.disks.replace(now.clone()) else {
            return;
        };
        let mounted = now.iter().filter(|d| !old.iter().any(|o| o.1 == d.1));
        let ejected = old.iter().filter(|o| !now.iter().any(|d| d.1 == o.1));
        let changes: Vec<(&str, (String, String))> = mounted
            .map(|d| ("mounted", d.clone()))
            .chain(ejected.map(|d| ("ejected", d.clone())))
            .collect();
        for (change, (name, at)) in changes {
            for rule in self.rules.clone() {
                let Ok(Trigger::Disk {
                    name: pattern,
                    only,
                }) = &rule.trigger
                else {
                    continue;
                };
                if !fits(pattern, &name) || only.is_some_and(|o| o != change) {
                    continue;
                }
                let event = Event {
                    device: Some(name.clone()),
                    folder: Some(at.clone()),
                    change: Some(change.into()),
                    ..self.event(&rule)
                };
                let dir = if change == "mounted" {
                    at.clone()
                } else {
                    home_dir()
                };
                let on = self.on(&dir, vec![]);
                self.fire(&rule, Some((on, event)), format!("{name} {change}"));
            }
        }
    }

    fn power(&mut self) {
        let now = crate::platform::on_battery();
        let was = self.looks.battery.replace(now);
        let (Some(Some(was)), Some(now)) = (was, now) else {
            return;
        };
        if was == now {
            return;
        }
        for rule in self.rules.clone() {
            let Ok(Trigger::Power { battery }) = &rule.trigger else {
                continue;
            };
            if battery.is_some_and(|b| b != now) {
                continue;
            }
            let event = Event {
                change: Some(if now { "battery" } else { "plugged" }.into()),
                ..self.event(&rule)
            };
            let why = if now { "On battery" } else { "Plugged in" };
            let on = self.on(&home_dir(), vec![]);
            self.fire(&rule, Some((on, event)), why.into());
        }
    }

    fn network(&mut self) {
        let Some(now) = crate::platform::network() else {
            return;
        };
        let Some(was) = self.looks.network.replace(now.clone()) else {
            return;
        };
        if was == now {
            return;
        }
        let mut changes = vec![];
        if !was.is_empty() {
            changes.push(("left", was));
        }
        if !now.is_empty() {
            changes.push(("joined", now));
        }
        for (change, name) in changes {
            for rule in self.rules.clone() {
                let Ok(Trigger::Network {
                    name: pattern,
                    only,
                }) = &rule.trigger
                else {
                    continue;
                };
                if !fits(pattern, &name) || only.is_some_and(|o| o != change) {
                    continue;
                }
                let event = Event {
                    name: Some(name.clone()),
                    change: Some(change.into()),
                    ..self.event(&rule)
                };
                let why = format!(
                    "{} {name}",
                    if change == "left" { "Left" } else { "Joined" }
                );
                let on = self.on(&home_dir(), vec![]);
                self.fire(&rule, Some((on, event)), why);
            }
        }
    }

    fn idle(&mut self) {
        let Some(idle) = crate::platform::idle_secs() else {
            return;
        };
        for rule in self.rules.clone() {
            let Ok(Trigger::Idle { secs }) = &rule.trigger else {
                continue;
            };
            let now = idle >= *secs;
            let was = self.looks.was.insert(rule.key(), now).unwrap_or(false);
            if now && !was {
                let why = format!("Not used for {}", age_words(*secs));
                self.fire(&rule, None, why);
            }
        }
    }

    fn indexed(&mut self) {
        #[cfg(feature = "fsd")]
        {
            let Some(t) = crate::fsd::last_crawl() else {
                return;
            };
            let was = self.looks.crawl.replace(t);
            if !was.is_some_and(|w| t > w) {
                return;
            }
            for rule in self.rules.clone() {
                if matches!(rule.trigger, Ok(Trigger::Indexed)) {
                    self.fire(&rule, None, "Ferry Service finished indexing".into());
                }
            }
        }
        #[cfg(not(feature = "fsd"))]
        {
            // Built without fsd: nothing indexes.
            self.looks.crawl = None;
        }
    }

    fn grown(&mut self, rule: &Rule, folder: &str, limit: u64) {
        let Some((bytes, whole)) = folder_bytes(&self.pc, folder) else {
            return;
        };
        let over = bytes > limit;
        // Part of a folder, under the size, doesn't say whether all of it is.
        if !over && !whole {
            return;
        }
        let key = rule.key();
        // A rule that ran before ran as it grew: it isn't run again at each start for that.
        let first = || {
            read_kept()
                .rules
                .iter()
                .any(|r| r.script == key.0 && r.on == key.1 && r.last.is_some())
        };
        let was = match self.looks.was.insert(key.clone(), over) {
            Some(w) => w,
            None => first(),
        };
        if !over || was {
            return;
        }
        let event = Event {
            folder: Some(folder.into()),
            bytes: Some(bytes),
            ..self.event(rule)
        };
        let why = format!(
            "{} holds {}{}",
            device::basename(folder),
            if whole { "" } else { "over " },
            size_words(bytes)
        );
        let on = self.on(folder, vec![]);
        self.fire(rule, Some((on, event)), why);
    }

    fn low_space(&mut self, rule: &Rule, folder: &str, free: Free) {
        let Some((left, total)) = crate::platform::free_space(folder) else {
            return;
        };
        let low = free.under(left, total);
        let was = self.looks.was.insert(rule.key(), low).unwrap_or(false);
        if !low || was {
            return;
        }
        let event = Event {
            folder: Some(folder.into()),
            bytes: Some(left),
            ..self.event(rule)
        };
        let why = format!("{} free on the disk of {}", size_words(left), folder);
        let on = self.on(folder, vec![]);
        self.fire(rule, Some((on, event)), why);
    }

    /// Hands the files not changed for `secs` to the rule, at most once a day.
    fn stale(&mut self, rule: &Rule, folder: &str, secs: u64, pattern: &str) {
        let key = rule.key();
        let last = read_kept()
            .rules
            .iter()
            .find(|r| r.script == key.0 && r.on == key.1)
            .and_then(|r| r.last);
        if last.is_some_and(|l| now_secs() - l < 86_400) {
            return;
        }
        let paths = stale_files(&self.pc, folder, secs, pattern);
        if paths.is_empty() {
            return;
        }
        let why = format!(
            "{} not changed for {} in {}",
            match paths.len() {
                1 => "1 file".to_string(),
                n => format!("{n} files"),
            },
            age_words(secs),
            device::basename(folder)
        );
        let event = Event {
            paths: paths.clone(),
            folder: Some(folder.into()),
            ..self.event(rule)
        };
        let on = self.on(folder, paths);
        self.fire(rule, Some((on, event)), why);
    }

    /// Runs the rules held whose `--@if` holds now.
    fn release_held(&mut self) {
        let keys: Vec<Key> = self.held.keys().cloned().collect();
        for k in keys {
            let Some(rule) = self.rules.iter().find(|r| r.key() == k).cloned() else {
                self.held.remove(&k);
                continue;
            };
            if !rule.when.iter().all(Condition::holds) {
                continue;
            }
            if let Some((on, event, why)) = self.held.remove(&k) {
                self.fire(&rule, Some((on, event)), why);
            }
        }
    }

    /// Keeps `rule`'s event until its `--@if` holds: one event a rule, with the files of every
    /// one held.
    fn hold(&mut self, rule: &Rule, with: Option<(On, Event)>, why: String) {
        let (on, event) = with.unwrap_or_else(|| self.plain(rule));
        // What's copied takes the place of what was: only the last is on the clipboard.
        if matches!(rule.trigger, Ok(Trigger::Clipboard { .. })) {
            self.held.insert(rule.key(), (on, event, why));
            return;
        }
        match self.held.get_mut(&rule.key()) {
            Some((o, e, w)) => {
                for (i, p) in event.paths.iter().enumerate() {
                    if e.paths.contains(p) {
                        continue;
                    }
                    e.paths.push(p.clone());
                    if let Some(old) = event.old.get(i) {
                        e.old.push(old.clone());
                    }
                    if !o.items.contains(p) {
                        o.items.push(p.clone());
                    }
                }
                *w = why;
            }
            None => {
                self.held.insert(rule.key(), (on, event, why));
            }
        }
    }

    /// The event of a rule that's about no files: a schedule's, the computer's.
    fn plain(&self, rule: &Rule) -> (On, Event) {
        (self.on(&home_dir(), vec![]), self.event(rule))
    }

    /// The `after` rules of `done`'s script, which ran on `on` for `event`.
    fn after(
        &mut self,
        done: &Rule,
        on: &On,
        event: &Event,
        error: Option<String>,
        mut chain: Vec<Key>,
    ) {
        chain.push(done.key());
        if chain.len() > AFTER_DEEP {
            return;
        }
        let name = done.script.full_name();
        for rule in self.rules.clone() {
            let Ok(Trigger::After { script }) = &rule.trigger else {
                continue;
            };
            if !(fits(script, &name) || fits(script, &done.script.name))
                || chain.contains(&rule.key())
            {
                continue;
            }
            let ev = Event {
                paths: event.paths.clone(),
                old: event.old.clone(),
                folder: event.folder.clone(),
                device: event.device.clone(),
                after: Some(name.clone()),
                error: error.clone(),
                ..self.event(&rule)
            };
            self.fire_in(
                &rule,
                Some((on.clone(), ev)),
                format!("After {name}"),
                chain.clone(),
            );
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

    /// Runs `rule`, unless it ran PER_HOUR times in the last hour (or waits for its `--@if`);
    /// then lists the folders it may have changed again, so its own files don't start rules.
    fn fire(&mut self, rule: &Rule, with: Option<(On, Event)>, why: String) {
        self.fire_in(rule, with, why, vec![]);
    }

    /// As `fire`, for a rule started by the runs in `chain` (`after`): those count against the
    /// first one's hourly runs too, so a chain is held as one rule would be.
    fn fire_in(&mut self, rule: &Rule, with: Option<(On, Event)>, why: String, chain: Vec<Key>) {
        if !rule.when.iter().all(Condition::holds) {
            self.hold(rule, with, why);
            return;
        }
        let hour = Duration::from_secs(3600);
        let mut counted = vec![rule.key()];
        counted.extend(chain.first().cloned());
        for k in &counted {
            let (runs, told) = self.runs.entry(k.clone()).or_default();
            while runs.front().is_some_and(|t| t.elapsed() > hour) {
                runs.pop_front();
            }
            if runs.len() < PER_HOUR {
                continue;
            }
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
        for k in &counted {
            let (runs, told) = self.runs.entry(k.clone()).or_default();
            runs.push_back(Instant::now());
            *told = false;
        }
        let (on, event) = with.unwrap_or_else(|| self.plain(rule));
        let ran = run_rule(rule, &on, event.clone(), why);
        if ran.changed > 0 {
            self.since = now_secs() + 1;
            let dirs: Vec<String> = self.seen.keys().cloned().collect();
            for d in dirs {
                self.relist(&d);
            }
        }
        let error = ran.error.clone();
        (self.told)(ran);
        self.after(rule, &on, &event, error, chain);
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
        // A program another test starts holds a copy of the lock between its fork and exec: it
        // lets go within moments (the runner itself tries again every 15 seconds).
        let again = (0..50).any(|_| {
            hold_runner().is_some() || {
                std::thread::sleep(Duration::from_millis(20));
                false
            }
        });
        assert!(again, "and holds them once the first lets go");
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
        assert!(
            Trigger::parse("cron \"61 * * * *\"")
                .unwrap_err()
                .contains("minute 61 isn't between 0 and 59")
        );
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
            when: vec![],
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
                when: vec![],
                column: None,
            },
            on: format!("added {app}/in *.pdf"),
            trigger: Trigger::parse(&format!(r#"added "{app}/in" *.pdf"#)),
            enabled: true,
            status: Status::Tried,
            when: vec![],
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

    fn rule_of(script: &std::path::Path, app: &str, line: &str) -> Rule {
        Rule {
            script: ScriptInfo {
                name: script.file_stem().unwrap().to_string_lossy().into(),
                path: crate::platform::app_path(script),
                about: String::new(),
                folder: String::new(),
                root: app.into(),
                menu: vec![],
                on: vec![],
                when: vec![],
                column: None,
            },
            on: line.into(),
            trigger: Trigger::parse(line),
            enabled: true,
            status: Status::Tried,
            when: vec![],
        }
    }

    #[test]
    fn new_lines_say_their_triggers() {
        let home = crate::platform::app_path(&dirs::home_dir().unwrap());
        let ok = |l: &str| Trigger::parse(l).unwrap();
        assert_eq!(
            ok(r#"removed "~/Docs" *.pdf"#),
            Trigger::Removed {
                folder: format!("{home}/Docs"),
                pattern: "*.pdf".into()
            }
        );
        assert_eq!(
            ok("grown ~/Downloads 20GB"),
            Trigger::Grown {
                folder: format!("{home}/Downloads"),
                bytes: 20_000_000_000
            }
        );
        assert_eq!(
            ok("grown ~ 1.5GiB"),
            Trigger::Grown {
                folder: home.clone(),
                bytes: 3 << 29
            }
        );
        assert_eq!(
            ok("stale ~/Downloads 30d *.dmg"),
            Trigger::Stale {
                folder: format!("{home}/Downloads"),
                secs: 30 * 86_400,
                pattern: "*.dmg".into()
            }
        );
        assert_eq!(
            ok("low-space 10%"),
            Trigger::LowSpace {
                folder: home.clone(),
                free: Free::Percent(10)
            }
        );
        assert_eq!(
            ok("low-space / 20GB"),
            Trigger::LowSpace {
                folder: "/".into(),
                free: Free::Bytes(20_000_000_000)
            }
        );
        assert_eq!(ok("idle 10m"), Trigger::Idle { secs: 600 });
        assert_eq!(
            ok("power battery"),
            Trigger::Power {
                battery: Some(true)
            }
        );
        assert_eq!(ok("power"), Trigger::Power { battery: None });
        assert_eq!(ok("disk").kind(), "disk");
        assert_eq!(ok("network Home*").kind(), "network");
        assert_eq!(
            ok(r#"after "tidy up""#),
            Trigger::After {
                script: "tidy up".into()
            }
        );
        for (l, k) in [
            ("wake", "wake"),
            ("transfer-failed", "transfer-failed"),
            ("indexed", "indexed"),
            ("quit", "quit"),
            ("opened *.epub", "opened"),
            ("clipboard", "clipboard"),
            ("clipboard files *.pdf", "clipboard"),
            ("clipboard text https://*", "clipboard"),
            ("clipboard picture", "clipboard"),
            ("renamed ~", "renamed"),
        ] {
            assert_eq!(ok(l).kind(), k);
        }
        for bad in [
            "grown ~/Downloads",
            "grown ~ lots",
            "low-space 0%",
            "low-space ~ 100%",
            "stale ~ 30x",
            "idle soon",
            "power soon",
            "clipboard *.pdf",
            "clipboard picture *.png",
            "after",
            "removed",
        ] {
            assert!(Trigger::parse(bad).is_err(), "{bad}");
        }
        assert!(Free::Percent(10).under(5, 100));
        assert!(!Free::Percent(10).under(10, 100));
        assert!(Free::Bytes(1000).under(999, 1 << 40));
        assert_eq!(size_words(21_300_000_000), "21.3 GB");
        assert_eq!(age_words(30 * 86_400), "30 days");
        assert_eq!(age_words(600), "10 minutes");
        assert_eq!(age_words(14 * 86_400), "2 weeks");
    }

    #[test]
    fn a_folder_rule_takes_several_templates() {
        let home = crate::platform::app_path(&dirs::home_dir().unwrap());
        let added = |l: &str| match Trigger::parse(l) {
            Ok(Trigger::Files { pattern, .. }) => pattern,
            t => panic!("{t:?}"),
        };
        assert_eq!(added("added ~/Downloads"), "*");
        assert_eq!(added("added ~/Downloads *.zip *.RAR"), "*.zip;*.RAR");
        assert_eq!(
            added(r#"added ~/Downloads "*.zip; *.7z;" "My *.pdf""#),
            "*.zip;*.7z;My *.pdf"
        );
        let p = added("added ~/Downloads *.zip *.rar");
        assert!(fits(&p, "a.zip") && fits(&p, "B.RAR") && !fits(&p, "a.7z"));
        assert!(fits("*", "anything") && !fits(";", "a"));
        assert_eq!(
            Trigger::parse("stale ~/Downloads 30d *.dmg *.pkg"),
            Ok(Trigger::Stale {
                folder: format!("{home}/Downloads"),
                secs: 30 * 86_400,
                pattern: "*.dmg;*.pkg".into()
            })
        );
        assert_eq!(
            Trigger::parse("opened *.epub *.pdf"),
            Ok(Trigger::Opened {
                pattern: "*.epub;*.pdf".into()
            })
        );
    }

    #[test]
    fn shorthands_say_the_same() {
        let home = crate::platform::app_path(&dirs::home_dir().unwrap());
        let ok = |l: &str| Trigger::parse(l).unwrap_or_else(|e| panic!("{l}: {e}"));
        let cron = |l: &str, c: &str| match ok(l) {
            Trigger::Cron { cron, text } => {
                assert_eq!(text, l);
                assert_eq!(cron, crate::cron::Cron::parse(c).unwrap(), "{l}");
            }
            t => panic!("{l}: {t:?}"),
        };
        // Times of day.
        for (l, at) in [
            ("daily", 0),
            ("daily 9", 540),
            ("daily 9am", 540),
            ("daily 9 am", 540),
            ("daily 9:30pm", 1290),
            ("daily 12am", 0),
            ("daily 12pm", 720),
            ("daily noon", 720),
            ("daily 21:05", 1265),
        ] {
            assert_eq!(ok(l), Trigger::Daily { at }, "{l}");
        }
        for bad in ["daily 25:00", "daily 13pm", "daily 9:5", "daily 9 30"] {
            assert!(Trigger::parse(bad).is_err(), "{bad}");
        }
        // Calendars, as cron's.
        cron("hourly", "0 * * * *");
        cron("hourly :15", "15 * * * *");
        cron("weekdays 9am", "0 9 * * mon-fri");
        cron("weekends 10:30", "30 10 * * sat,sun");
        cron("weekly", "@weekly");
        cron("weekly mon", "0 0 * * mon");
        cron("weekly mon,thu 18:00", "0 18 * * mon,thu");
        cron("weekly 9pm", "0 21 * * sun");
        cron("monthly", "@monthly");
        cron("monthly 15th 9am", "0 9 15 * *");
        cron("monthly 8:00", "0 8 1 * *");
        cron("yearly", "@yearly");
        cron("@daily", "0 0 * * *");
        for bad in [
            "hourly 75",
            "weekly 1 9am",
            "monthly 32",
            "weekly mon 9am extra",
            "@often",
        ] {
            assert!(Trigger::parse(bad).is_err(), "{bad}");
        }
        // Amounts: units apart, joined, long or several.
        assert_eq!(ok("every hour"), Trigger::Every { minutes: 60 });
        assert_eq!(ok("every 1h30m"), Trigger::Every { minutes: 90 });
        assert_eq!(ok("every 2 hours"), Trigger::Every { minutes: 120 });
        assert_eq!(ok("every 45"), Trigger::Every { minutes: 45 });
        assert!(Trigger::parse("every 90s").is_err());
        assert_eq!(ok("idle"), Trigger::Idle { secs: 600 });
        assert_eq!(ok("idle 1.5h"), Trigger::Idle { secs: 5400 });
        assert_eq!(ok("idle 10 min"), Trigger::Idle { secs: 600 });
        assert_eq!(
            ok("grown ~/Downloads 20 GB"),
            Trigger::Grown {
                folder: format!("{home}/Downloads"),
                bytes: 20_000_000_000
            }
        );
        assert_eq!(
            ok("stale ~/Downloads 30 days *.dmg"),
            Trigger::Stale {
                folder: format!("{home}/Downloads"),
                secs: 30 * 86_400,
                pattern: "*.dmg".into()
            }
        );
        assert_eq!(
            ok("stale ~/Downloads 2024*.pdf"),
            Trigger::Stale {
                folder: format!("{home}/Downloads"),
                secs: 30 * 86_400,
                pattern: "2024*.pdf".into()
            }
        );
        assert!(Trigger::parse("stale ~/Downloads 30x").is_err());
        assert_eq!(
            ok("low-space"),
            Trigger::LowSpace {
                folder: home.clone(),
                free: Free::Percent(10)
            }
        );
        assert_eq!(
            ok("low-space /Volumes/Backup"),
            Trigger::LowSpace {
                folder: "/Volumes/Backup".into(),
                free: Free::Percent(10)
            }
        );
        assert_eq!(
            ok("low-space 5 %"),
            Trigger::LowSpace {
                folder: home,
                free: Free::Percent(5)
            }
        );
        // Which way.
        assert_eq!(
            ok("mounted Backup*"),
            Trigger::Disk {
                name: "Backup*".into(),
                only: Some("mounted")
            }
        );
        assert_eq!(
            ok("disk ejected"),
            Trigger::Disk {
                name: "*".into(),
                only: Some("ejected")
            }
        );
        assert_eq!(
            ok("disk"),
            Trigger::Disk {
                name: "*".into(),
                only: None
            }
        );
        assert_eq!(
            ok("network left \"Wi-Fi Office\""),
            Trigger::Network {
                name: "Wi-Fi Office".into(),
                only: Some("left")
            }
        );
        assert_eq!(
            ok("battery"),
            Trigger::Power {
                battery: Some(true)
            }
        );
        assert_eq!(
            ok("plugged"),
            Trigger::Power {
                battery: Some(false)
            }
        );
        assert_eq!(Condition::parse("idle"), Ok(Condition::Idle { secs: 600 }));
        assert_eq!(
            Condition::parse("idle 5 min"),
            Ok(Condition::Idle { secs: 300 })
        );
    }

    #[test]
    fn if_lines_say_what_a_rule_waits_for() {
        assert_eq!(Condition::parse("power"), Ok(Condition::Power));
        assert_eq!(
            Condition::parse("idle 5m"),
            Ok(Condition::Idle { secs: 300 })
        );
        assert!(Condition::parse("idle 5m later").is_err());
        assert!(Condition::parse("raining").is_err());
        // Nobody can be idle for no time at all, plugged in or not: it holds.
        assert!(Condition::Idle { secs: 0 }.holds());
    }

    fn entry(path: &str, dir: bool, size: u64, mtime: i64) -> Entry {
        Entry {
            name: device::basename(path).into(),
            path: path.into(),
            dir,
            size,
            mtime,
            hidden: false,
        }
    }

    fn gone(path: &str, dir: bool, size: u64, mtime: i64) -> Gone {
        Gone {
            path: path.into(),
            size,
            mtime,
            dir,
        }
    }

    #[test]
    fn renames_are_paired_by_size_and_time() {
        let mut g = vec![
            gone("/a/x.txt", false, 5, 100),
            gone("/a/y.txt", false, 5, 100),
            gone("/a/lost.txt", false, 9, 100),
            gone("/a/sub", true, 0, 50),
            gone("/a/sub/in.txt", false, 3, 40),
        ];
        let mut n = vec![
            entry("/b/y.txt", false, 5, 100),
            entry("/a/x2.txt", false, 5, 100),
            entry("/a/other", true, 0, 50),
            entry("/a/other/in.txt", false, 3, 40),
            entry("/a/fresh.txt", false, 1, 200),
        ];
        let mut pairs = pair_renames(&mut g, &mut n);
        pairs.sort();
        assert_eq!(
            pairs,
            [
                ("/a/sub".to_string(), "/a/other".to_string()),
                ("/a/x.txt".into(), "/a/x2.txt".into()),
                ("/a/y.txt".into(), "/b/y.txt".into()),
            ]
        );
        // What was in the folder moved with it; what had no match is gone, or new.
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].path, "/a/lost.txt");
        let left: Vec<&str> = n.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(left, ["/a/other/in.txt", "/a/fresh.txt"]);
    }

    #[test]
    fn folder_rules_see_files_go_and_renamed() {
        let (dir, app) = scratch("gone");
        let watched = dir.join("in");
        std::fs::create_dir_all(&watched).unwrap();
        for n in ["a.txt", "b.txt", "c.pdf"] {
            std::fs::write(watched.join(n), n).unwrap();
        }
        let script = dir.join("told.lua");
        std::fs::write(
            &script,
            "for i, p in ipairs(ferry.event.paths) do\n  \
               print(ferry.event.kind .. ' ' .. ferry.basename(p) .. ' ' .. \
                 (ferry.event.old[i] and ferry.basename(ferry.event.old[i]) or '-'))\n\
             end\n",
        )
        .unwrap();
        let ran = Arc::new(Mutex::new(vec![]));
        let r2 = ran.clone();
        let mut w = Work::new(pc(), Box::new(move |r: Ran| r2.lock().unwrap().push(r)));
        w.rules = vec![
            rule_of(&script, &app, &format!(r#"removed "{app}/in" *.txt"#)),
            rule_of(&script, &app, &format!(r#"renamed "{app}/in""#)),
            rule_of(&script, &app, &format!(r#"added "{app}/in""#)),
        ];
        let inside = format!("{app}/in");
        let outside = dir.join("out");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("d.txt"), "d").unwrap();
        let out = format!("{app}/out");
        w.relist(&inside);
        w.relist(&out);
        std::fs::rename(watched.join("a.txt"), watched.join("a2.txt")).unwrap();
        std::fs::remove_file(watched.join("b.txt")).unwrap();
        std::fs::remove_file(watched.join("c.pdf")).unwrap();
        // Moved in from a folder no rule watches: renamed, and new to the folder it came to.
        std::fs::rename(outside.join("d.txt"), watched.join("d.txt")).unwrap();
        w.folders(Some(vec![inside.clone(), out]));
        // The renamed file waits for no `added` rule; the one moved in does.
        let waiting: Vec<&str> = w.waiting.keys().map(|p| device::basename(p)).collect();
        assert_eq!(waiting, ["d.txt"]);
        let ran = ran.lock().unwrap();
        let said: Vec<String> = ran.iter().flat_map(|r| r.output.clone()).collect();
        assert_eq!(said, ["removed b.txt -", "renamed a2.txt a.txt"], "{ran:?}");
        drop(ran);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn after_rules_follow_a_run_but_never_round() {
        let (dir, app) = scratch("after");
        let first = dir.join("first.lua");
        let then = dir.join("then.lua");
        std::fs::write(&first, "print('first ' .. (ferry.event.after or '-'))\n").unwrap();
        std::fs::write(&then, "print('then ' .. ferry.event.after)\n").unwrap();
        let ran = Arc::new(Mutex::new(vec![]));
        let r2 = ran.clone();
        let mut w = Work::new(pc(), Box::new(move |r: Ran| r2.lock().unwrap().push(r)));
        // Each follows the other: one round, then it stops.
        let start = rule_of(&first, &app, "start");
        w.rules = vec![
            start.clone(),
            rule_of(&then, &app, "after first"),
            rule_of(&first, &app, "after then"),
        ];
        w.fire(&start, None, "test".into());
        let said: Vec<String> = ran
            .lock()
            .unwrap()
            .iter()
            .flat_map(|r| r.output.clone())
            .collect();
        assert_eq!(said, ["first -", "then first", "first then"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clipboard_rules_take_what_they_are_about() {
        let (dir, app) = scratch("clipboard");
        let script = dir.join("clip.lua");
        std::fs::write(
            &script,
            r#"local e = ferry.event
print(e.kind, e.change, e.text or "-", #e.paths, e.name or "-", e.picture and #e.picture or 0)
"#,
        )
        .unwrap();
        let ran = Arc::new(Mutex::new(vec![]));
        let r2 = ran.clone();
        let mut w = Work::new(pc(), Box::new(move |r: Ran| r2.lock().unwrap().push(r)));
        let mut said = |on: &str, copied: Copied| -> Vec<(String, String)> {
            let rule = rule_of(&script, &app, on);
            assert!(rule.trigger.as_ref().is_ok_and(Trigger::app_only), "{on}");
            w.rules = vec![rule];
            w.app_input(Input::Clipboard(copied));
            ran.lock()
                .unwrap()
                .drain(..)
                .map(|r| {
                    assert_eq!(r.error, None);
                    (r.output.join("\n").replace('\t', " "), r.why)
                })
                .collect()
        };
        let text = |t: &str| Copied::Text(t.into());
        let files = || Copied::Files(vec!["/x/a.pdf".into(), "/x/b.txt".into()]);

        let got = said("clipboard", text("a secret"));
        assert_eq!(got[0].0, "clipboard text a secret 0 - 0");
        // The log is kept on disk: it doesn't say what was copied.
        assert_eq!(got[0].1, "Text copied to the clipboard");
        assert!(said("clipboard files", text("a.pdf")).is_empty());
        assert!(said("clipboard text", text(" \n")).is_empty());
        assert_eq!(
            said("clipboard text https://*", text("https://a.b/c")).len(),
            1
        );
        assert!(said("clipboard text https://*", text("see https://a.b/c")).is_empty());
        let long = format!("https://{}", "a".repeat(CLIP_PATTERN_MAX));
        assert!(said("clipboard text https://*", text(&long)).is_empty());
        assert_eq!(said("clipboard text", text(&long)).len(), 1);
        assert_eq!(
            said("clipboard files *.PDF", files())[0].0,
            "clipboard files - 1 - 0"
        );
        assert!(said("clipboard files *.zip", files()).is_empty());
        assert_eq!(
            said("clipboard picture", Copied::Picture(vec![1, 2, 3], "png"))[0].0,
            "clipboard picture - 0 picture.png 3"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_clipboard_rule_is_tried_on_an_example() {
        let (dir, app) = scratch("clipboard-try");
        let script = dir.join("clip.lua");
        std::fs::write(
            &script,
            "print(ferry.event.change, #(ferry.event.picture or ''))\n",
        )
        .unwrap();
        for (on, kind) in [
            ("clipboard", "text"),
            ("clipboard files", "files"),
            ("clipboard picture", "picture"),
        ] {
            let r = try_rule(&rule_of(&script, &app, on), pc()).unwrap();
            assert_eq!(r.error, None);
            assert!(r.output[0].starts_with(kind), "{:?}", r.output);
            assert_eq!(r.output[0].ends_with("\t0"), kind != "picture");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_held_clipboard_rule_keeps_the_last_copied() {
        let (dir, app) = scratch("clipboard-held");
        let script = dir.join("clip.lua");
        std::fs::write(&script, "print(ferry.event.text)\n").unwrap();
        let mut w = Work::new(pc(), Box::new(|_| {}));
        let rule = rule_of(&script, &app, "clipboard text");
        for t in ["one", "two"] {
            let event = Event {
                text: Some(t.into()),
                ..w.event(&rule)
            };
            let on = w.on(&app, vec![]);
            w.hold(&rule, Some((on, event)), "copied".into());
        }
        assert_eq!(w.held[&rule.key()].1.text.as_deref(), Some("two"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_held_rule_keeps_its_files_until_it_may_run() {
        let (dir, app) = scratch("held");
        let script = dir.join("held.lua");
        std::fs::write(&script, "print(#ferry.event.paths)\n").unwrap();
        let ran = Arc::new(Mutex::new(vec![]));
        let r2 = ran.clone();
        let mut w = Work::new(pc(), Box::new(move |r: Ran| r2.lock().unwrap().push(r)));
        let mut rule = rule_of(&script, &app, "transfer-failed");
        // Idle for a century: never, so it's held.
        rule.when = vec![Condition::Idle {
            secs: 3_000_000_000,
        }];
        w.rules = vec![rule.clone()];
        let on = |p: &str| On {
            dev: pc(),
            dir: app.clone(),
            items: vec![p.into()],
            searched: None,
        };
        w.failed(on("/x/1"), app.clone(), "full".into());
        w.failed(on("/x/2"), app.clone(), "full".into());
        w.failed(on("/x/1"), app.clone(), "full".into());
        let platform_says = crate::platform::idle_secs().is_some();
        if platform_says {
            assert!(ran.lock().unwrap().is_empty());
            let (o, e, _) = &w.held[&rule.key()];
            assert_eq!(e.paths, ["/x/1", "/x/2"]);
            assert_eq!(o.items, ["/x/1", "/x/2"]);
            // It may run now: it runs once, with them all.
            w.rules[0].when.clear();
            w.release_held();
            assert!(w.held.is_empty());
        }
        let said: Vec<String> = ran
            .lock()
            .unwrap()
            .iter()
            .flat_map(|r| r.output.clone())
            .collect();
        if platform_says {
            assert_eq!(said, ["2"]);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
