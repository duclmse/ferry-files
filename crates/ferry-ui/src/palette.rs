//! The command palette (⇧⌘P). With nothing typed it lists its modes, each chosen by a prefix
//! (`MODES`): `>` every action for the active pane and the window, `@` the places to go
//! (favourites, the computer's folders and disks, devices and servers, recent folders), `#`
//! what's saved (workspaces, database connections, sync pairs), `:` files and folders on the
//! computer in fsd's index, `/` and `~` a folder by its path, `!` a script to run on what's
//! selected, and `?` fsd's words for finding files. Without a prefix it finds places, what's
//! saved and files, but not commands. Files are found in fsd's search syntax, a page at a time,
//! with Match case, Whole word and Regular expression (`ferry_core::fsd_query`), or the words
//! inside files; the button at the box's right end shows them in a new tab. Tab and ⇧Tab go
//! from one choice to the next.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::Named as _;
use crate::widgets::{icon_button, toggle_button};
use ferry_core::device::{Device, Entry};
use ferry_core::find::FindOpts;
use gpui::{
    Action, App, Context, Entity, EventEmitter, Focusable, SharedString, Subscription,
    UniformListScrollHandle, Window, actions, div, prelude::*, px, uniform_list,
};
use std::sync::Mutex;

const CONTEXT: &str = "Palette";
/// How many files fsd is asked for at a time.
const FIND_PAGE: u32 = 100;

/// The file search's options (Match case, Whole word, Regular expression; inside files), kept
/// while the app runs.
static OPTS: Mutex<(FindOpts, bool)> = Mutex::new((
    FindOpts {
        case: false,
        word: false,
        regex: false,
    },
    false,
));

actions!(palette, [PalUp, PalDown, PalNext, PalPrev, PalOpenTab]);

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        crate::keys::key("up", PalUp, c, cx),
        crate::keys::key("down", PalDown, c, cx),
        crate::keys::key("secondary-enter", PalOpenTab, c, cx),
        crate::keys::key("tab", PalNext, c, cx),
        crate::keys::key("shift-tab", PalPrev, c, cx),
    ]);
}

/// What a choice does.
pub enum Cmd {
    /// An action, sent to the active pane (and from there to the window).
    Act(Box<dyn Action>),
    /// Show this folder on this device in the active pane.
    Go(String, String),
    /// Show this file of the computer's, selected, in its folder.
    #[cfg_attr(not(feature = "fsd"), allow(dead_code))]
    Show(String),
    /// Open this file on this device in the active pane (quick open).
    Open(String, Entry),
    /// Run the script at this path on what's selected in the active pane.
    Script(String),
    /// Open Settings at its page and do this there.
    Settings(crate::settings::SettingsDo),
}

pub struct Choice {
    pub group: &'static str,
    pub label: String,
    pub keys: &'static str,
    pub cmd: Cmd,
}

pub enum PaletteEvent {
    Close,
    Run(Cmd),
    /// Show what fsd found in a tab of its own: its query, what's found so far, and where the
    /// rest starts.
    #[cfg_attr(not(feature = "fsd"), allow(dead_code))]
    OpenTab {
        query: String,
        found: Vec<Entry>,
        /// Where fsd's next page starts; None when it's all there.
        next: Option<u32>,
        /// How long fsd took for what's found.
        took: std::time::Duration,
    },
}

pub struct PaletteView {
    field: Entity<TextField>,
    all: Vec<Choice>,
    /// Indexes into `all` (or `found`, while finding files) of what's shown.
    shown: Vec<usize>,
    /// While finding files, the commands and places that match too, listed above them.
    cmds: Vec<usize>,
    /// The query fsd was last sent, while files are shown in place of the commands.
    files: Option<String>,
    /// What fsd found, and why there's nothing when it says.
    found: Vec<Entry>,
    finding: Option<String>,
    asked: u64,
    /// Where fsd's next page starts, and whether it's being asked for.
    next: Option<u32>,
    more_busy: bool,
    /// How long fsd took for the pages shown, all together.
    took: std::time::Duration,
    opts: FindOpts,
    inside: bool,
    at: usize,
    scroll: UniformListScrollHandle,
    /// Quick open: the files of a folder, by name, in place of the commands; whether they're
    /// still being read.
    quick: Option<bool>,
    /// What's listed in place of the choices: the modes, folders by path, or fsd's words.
    special: Option<Special>,
    /// What the word being typed can become in fsd's syntax (`size:`, `dm:lastweek`): a click
    /// puts one in.
    hints: Option<ferry_core::fsd_query::Completion>,
    _sub: Subscription,
}

/// Folders quick open doesn't go into: what tools make, big, and not looked in by name.
const SKIPPED: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".build",
    "__pycache__",
    ".venv",
];
/// How many files and folders quick open reads at most, so a big folder (a disk's top) stays
/// quick.
const QUICK_FILES: usize = 20_000;
const QUICK_DIRS: usize = 2_000;

/// The files in `root` and the folders in it, for quick open, the nearest first; and whether
/// that's all of them.
pub fn files_under(dev: &Device, root: &str, hidden: bool) -> (Vec<Entry>, bool) {
    let mut out = vec![];
    let mut dirs = std::collections::VecDeque::from([root.to_string()]);
    let mut read = 0;
    while let Some(dir) = dirs.pop_front() {
        if read >= QUICK_DIRS || out.len() >= QUICK_FILES {
            return (out, false);
        }
        read += 1;
        for e in crate::folder::read_with(dev, &dir, hidden).unwrap_or_default() {
            if e.dir {
                if !SKIPPED.contains(&e.name.as_str()) {
                    dirs.push_back(e.path);
                }
            } else {
                out.push(e);
            }
        }
    }
    (out, true)
}

/// How well `path` (in lowercase) fits the words typed, the best first: each in its name,
/// each in its path, or each in its path with letters between; None when not at all.
fn quick_rank(path: &str, words: &[String]) -> Option<u8> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if words.iter().all(|w| name.contains(w.as_str())) {
        return Some(0);
    }
    if words.iter().all(|w| path.contains(w.as_str())) {
        return Some(1);
    }
    let spread = |w: &str| {
        let mut rest = path.chars();
        w.chars().all(|c| rest.any(|p| p == c))
    };
    words.iter().all(|w| spread(w)).then_some(2)
}

impl EventEmitter<PaletteEvent> for PaletteView {}

/// Whether `label` has each of the typed words in it, in any case.
fn fits(label: &str, words: &[String]) -> bool {
    let l = label.to_lowercase();
    words.iter().all(|w| l.contains(w.as_str()))
}

/// The palette's modes, each chosen by the prefix typed first; with nothing typed, they're
/// listed. Without one, places, what's saved (`#`) and files are found, not commands.
const MODES: &[(&str, &str)] = &[
    (">", "Commands"),
    (
        "@",
        "Places to go: favourites, disks, devices and recent folders",
    ),
    ("#", "Workspaces, database connections and sync pairs"),
    (":", "Files and folders only"),
    ("/", "A folder by its path"),
    ("~", "A folder in your home folder, by its path"),
    ("!", "Run a script on what's selected"),
    (
        "?",
        "What the words for finding files do: ext:, size:, dm: and more",
    ),
];

/// The groups of what's saved, listed after `#` rather than among the commands.
const SAVED: &[&str] = &["Database", "Workspace", "Sync pair"];

/// Which mode's prefix a choice is found after: `>` a command, `@` a place, `#` something
/// saved, `!` a script.
fn mode_of(c: &Choice) -> char {
    match c.cmd {
        Cmd::Go(..) | Cmd::Show(_) | Cmd::Open(..) => '@',
        Cmd::Script(_) => '!',
        Cmd::Act(_) if SAVED.contains(&c.group) => '#',
        Cmd::Act(_) | Cmd::Settings(_) => '>',
    }
}

/// What's listed instead of choices.
enum Special {
    /// Nothing typed: `MODES`.
    Modes,
    /// `/` or `~`: the folders the path typed can become.
    Folders(Vec<String>),
    /// `?`: fsd's words for finding files, and what each does.
    Words(Vec<(&'static str, &'static str)>),
}

/// What's typed, read: nothing yet, the words of what a prefix finds (its mode, and the
/// words), files (`:`), a path (`/`, `~`), or, with no prefix, places and files.
#[derive(Debug, PartialEq)]
enum Typed<'a> {
    Modes,
    Choices(char, Vec<String>),
    Files(&'a str),
    Path(&'a str),
    Words(Vec<String>),
    PlacesAndFiles(Vec<String>, &'a str),
}

fn read_typed(text: &str) -> Typed<'_> {
    let words = |t: &str| t.split_whitespace().map(str::to_lowercase).collect();
    let Some(first) = text.chars().next() else {
        return Typed::Modes;
    };
    let rest = &text[first.len_utf8()..];
    match first {
        ':' => Typed::Files(rest.trim()),
        '>' | '@' | '#' | '!' => Typed::Choices(first, words(rest)),
        '/' | '~' => Typed::Path(text.trim()),
        '?' => Typed::Words(words(rest)),
        _ if text.trim().is_empty() => Typed::Modes,
        _ => Typed::PlacesAndFiles(words(text), text.trim()),
    }
}

/// The folder a typed path (`/a/b`, `~/a`) is in, and the start of the name being typed:
/// `~/Doc` is the home folder and "Doc"; `/a/b/` is `/a/b` and "".
fn split_path(typed: &str, home: &str) -> (String, String) {
    let full = match typed.strip_prefix('~') {
        Some(rest) => format!("{}{rest}", home.trim_end_matches('/')),
        None => typed.to_string(),
    };
    let full = if full.is_empty() { "/".into() } else { full };
    match full.rfind('/') {
        Some(0) => ("/".into(), full[1..].to_string()),
        Some(i) => (full[..i].to_string(), full[i + 1..].to_string()),
        None => (full, String::new()),
    }
}

/// The folders in `dir` whose names start with `stem`, any case, by name; hidden ones only
/// when `stem` starts with a dot. `dir` first when it's what's typed and is a folder.
fn folders_in(dir: &str, stem: &str) -> Vec<String> {
    const MOST: usize = 200;
    let stem = stem.to_lowercase();
    let mut names: Vec<String> = std::fs::read_dir(ferry_core::platform::native(dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.to_lowercase().starts_with(&stem))
        .filter(|n| stem.starts_with('.') || !n.starts_with('.'))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.truncate(MOST);
    names
        .into_iter()
        .map(|n| match dir {
            "/" => format!("/{n}"),
            d => format!("{d}/{n}"),
        })
        .collect()
}

impl PaletteView {
    pub fn new(all: Vec<Choice>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("A place or files to find (> for commands, @ for places, : for files)");
            f.set_bare();
            f
        });
        let sub = cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Changed(t) => this.filter(t, cx),
            FieldEvent::Submit(_) => this.run(cx),
            FieldEvent::Cancel => cx.emit(PaletteEvent::Close),
        });
        window.focus(&field.read(cx).focus_handle(cx), cx);
        let (opts, inside) = OPTS.lock().map(|o| *o).unwrap_or_default();
        let mut this = PaletteView {
            field,
            shown: (0..all.len()).collect(),
            cmds: vec![],
            all,
            files: None,
            found: vec![],
            finding: None,
            asked: 0,
            next: None,
            more_busy: false,
            took: Default::default(),
            opts,
            inside,
            at: 0,
            scroll: UniformListScrollHandle::new(),
            quick: None,
            special: None,
            hints: None,
            _sub: sub,
        };
        this.filter("", cx);
        this
    }

    /// Quick open: the palette finding a file of a folder by its name, `hint` saying which
    /// folder. Its files come with [`set_quick`](Self::set_quick).
    pub fn quick(hint: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(vec![], window, cx);
        this.field.update(cx, |f, _| f.set_hint(&hint));
        this.quick = Some(true);
        this.special = None;
        this.finding = Some("Reading the folder…".into());
        this
    }

    /// Quick open's files, read; `all` false when there were more than it reads.
    pub fn set_quick(&mut self, files: Vec<Choice>, all: bool, cx: &mut Context<Self>) {
        self.all = files;
        self.quick = Some(false);
        let text = self.field.read(cx).text().to_string();
        self.filter(&text, cx);
        if !all && self.finding.is_none() {
            self.finding = Some(format!(
                "Only the first {} files are looked through.",
                self.all.len()
            ));
        }
    }

    fn filter_quick(&mut self, text: &str, cx: &mut Context<Self>) {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let mut ranked: Vec<(u8, usize, usize)> = self
            .all
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let label = c.label.to_lowercase();
                quick_rank(&label, &words).map(|r| (r, label.len(), i))
            })
            .collect();
        ranked.sort_unstable();
        self.shown = ranked.into_iter().map(|(_, _, i)| i).collect();
        self.finding = match self.quick {
            Some(true) => Some("Reading the folder…".into()),
            _ if self.shown.is_empty() && !words.is_empty() => Some("Nothing matches.".into()),
            _ if self.all.is_empty() => Some("No files here.".into()),
            _ => None,
        };
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    fn filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.at = 0;
        self.special = None;
        // Only where fsd is asked: not quick open, a mode of choices, folders or words (a
        // prefix but `:`), or words inside files.
        self.hints = (cfg!(feature = "fsd")
            && self.quick.is_none()
            && !self.inside
            && !text.starts_with(['>', '@', '#', '!', '/', '~', '?']))
        .then(|| ferry_core::fsd_query::complete(text))
        .flatten();
        if self.quick.is_some() {
            return self.filter_quick(text, cx);
        }
        // The choices of the modes `modes` whose words have all of `words`.
        let matching = |all: &[Choice], modes: &[char], words: &[String]| -> Vec<usize> {
            all.iter()
                .enumerate()
                .filter(|(_, c)| modes.contains(&mode_of(c)))
                .filter(|(_, c)| fits(&format!("{} {}", c.group, c.label), words))
                .map(|(i, _)| i)
                .collect()
        };
        let q = match read_typed(text) {
            Typed::Modes => {
                self.show_commands(vec![], true, cx);
                self.special = Some(Special::Modes);
                return;
            }
            Typed::Choices(mode, words) => {
                let shown = matching(&self.all, &[mode], &words);
                self.show_commands(shown, words.is_empty(), cx);
                if mode == '!' && self.all.iter().all(|c| mode_of(c) != '!') {
                    self.finding = Some("No scripts yet.".into());
                }
                return;
            }
            Typed::Path(typed) => {
                self.show_commands(vec![], true, cx);
                self.list_folders(typed.to_string(), cx);
                return;
            }
            Typed::Words(words) => {
                self.show_commands(vec![], true, cx);
                let listed: Vec<_> = ferry_core::fsd_query::params()
                    .filter(|(name, about)| fits(&format!("{name} {about}"), &words))
                    .collect();
                if listed.is_empty() {
                    self.finding = Some("Nothing matches.".into());
                }
                self.special = Some(Special::Words(listed));
                return;
            }
            Typed::Files(q) => {
                self.cmds.clear();
                q
            }
            Typed::PlacesAndFiles(words, typed) => {
                let shown = matching(&self.all, &['@', '#'], &words);
                // What's typed is looked for among the computer's files too, listed under the
                // places that match, so what's found can open in a tab of its own. A letter or
                // two that a place has is only the places.
                let files =
                    cfg!(feature = "fsd") && (shown.is_empty() || typed.chars().count() >= 3);
                if files {
                    self.cmds = shown;
                    typed
                } else {
                    self.show_commands(shown, false, cx);
                    return;
                }
            }
        };
        let q = if self.inside {
            ferry_core::fsd_query::content_query(q)
        } else {
            ferry_core::fsd_query::fsd_query(q, self.opts)
        };
        self.find(q, cx);
    }

    /// Shows the commands and places at `shown`; what fsd was asked for is dropped, and its
    /// answer with it.
    fn show_commands(&mut self, shown: Vec<usize>, blank: bool, cx: &mut Context<Self>) {
        self.asked += 1;
        self.files = None;
        self.cmds.clear();
        self.found.clear();
        self.next = None;
        self.more_busy = false;
        self.finding = (shown.is_empty() && !blank).then(|| "Nothing matches.".into());
        self.shown = shown;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    /// Lists the folders the path `typed` can become, read in the background (a slow disk
    /// doesn't hold up typing); only the newest list is shown.
    fn list_folders(&mut self, typed: String, cx: &mut Context<Self>) {
        let asked = self.asked;
        self.special = Some(Special::Folders(vec![]));
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let (dir, stem) = split_path(&typed, &crate::places::home());
                    let mut found = folders_in(&dir, &stem);
                    // What's typed, when it's a folder itself, comes first.
                    let whole = match stem.as_str() {
                        "" => dir.clone(),
                        _ => match dir.as_str() {
                            "/" => format!("/{stem}"),
                            d => format!("{d}/{stem}"),
                        },
                    };
                    if ferry_core::platform::native(&whole).is_dir() && !found.contains(&whole) {
                        found.insert(0, whole);
                    }
                    found
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.finding = found.is_empty().then(|| "No folder there.".into());
                this.special = Some(Special::Folders(found));
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks fsd for `q`, in the background; only the newest answer is shown.
    fn find(&mut self, q: String, cx: &mut Context<Self>) {
        if self.files.as_ref() == Some(&q) && self.finding.is_none() {
            cx.notify();
            return;
        }
        self.asked += 1;
        let asked = self.asked;
        self.found.clear();
        self.shown.clear();
        self.next = None;
        self.more_busy = false;
        self.files = Some(q.clone());
        self.finding = (!q.is_empty() && self.cmds.is_empty()).then(|| "Finding…".into());
        cx.notify();
        if q.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { timed(|| find(&q, 0)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                match got {
                    Ok(((found, next), took)) => {
                        this.took = took;
                        // Commands listed, an empty find says nothing.
                        this.finding = (found.is_empty() && this.cmds.is_empty())
                            .then(|| "Nothing found.".to_string());
                        this.found = found;
                        this.next = next;
                        this.shown = (0..this.found.len()).collect();
                        this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                    }
                    Err(e) => this.finding = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The next page of what fsd found, after what's shown.
    fn more(&mut self, cx: &mut Context<Self>) {
        let (Some(offset), false, Some(q)) = (self.next, self.more_busy, self.files.clone()) else {
            return;
        };
        self.more_busy = true;
        cx.notify();
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { timed(|| find(&q, offset)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.more_busy = false;
                match got {
                    Ok(((found, next), took)) => {
                        this.took += took;
                        this.found.extend(found);
                        this.next = next;
                        this.shown = (0..this.found.len()).collect();
                    }
                    Err(e) => {
                        this.next = None;
                        this.finding = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What's found so far, in a tab of its own.
    fn open_tab(&mut self, cx: &mut Context<Self>) {
        let (Some(query), false) = (self.files.clone(), self.found.is_empty()) else {
            return;
        };
        cx.emit(PaletteEvent::OpenTab {
            query,
            found: std::mem::take(&mut self.found),
            next: self.next,
            took: self.took,
        });
    }

    /// Turns a file search option on or off, and finds again.
    fn flip(&mut self, f: fn(&mut FindOpts, &mut bool), cx: &mut Context<Self>) {
        f(&mut self.opts, &mut self.inside);
        if let Ok(mut o) = OPTS.lock() {
            *o = (self.opts, self.inside);
        }
        // Asked again even when the query reads the same.
        self.files = None;
        let text = self.field.read(cx).text().to_string();
        self.filter(&text, cx);
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        match &self.special {
            // A mode picked: its prefix goes in, and what it finds is listed.
            Some(Special::Modes) => {
                if let Some((prefix, _)) = MODES.get(self.at) {
                    self.field.update(cx, |f, cx| f.set_text(prefix, cx));
                    self.filter(prefix, cx);
                }
                return;
            }
            Some(Special::Folders(found)) => {
                if let Some(path) = found.get(self.at) {
                    cx.emit(PaletteEvent::Run(Cmd::Go("pc".into(), path.clone())));
                }
                return;
            }
            // A word picked: put in to find files with, the rest to type.
            Some(Special::Words(listed)) => {
                if let Some((name, _)) = listed.get(self.at) {
                    let text = format!(":{name}");
                    self.field.update(cx, |f, cx| f.set_text(&text, cx));
                    self.filter(&text, cx);
                }
                return;
            }
            None => {}
        }
        // The commands listed above what's found come first.
        let c = self.cmds.len();
        if self.at < c && self.files.is_some() {
            let i = self.cmds[self.at];
            if i < self.all.len() {
                let c = self.all.swap_remove(i);
                cx.emit(PaletteEvent::Run(c.cmd));
            }
            return;
        }
        let Some(&i) = self
            .shown
            .get(self.at - if self.files.is_some() { c } else { 0 })
        else {
            return;
        };
        if self.files.is_some() {
            let Some(e) = self.found.get(i) else {
                return;
            };
            cx.emit(PaletteEvent::Run(if e.dir {
                Cmd::Go("pc".into(), e.path.clone())
            } else {
                Cmd::Show(e.path.clone())
            }));
            return;
        }
        if i >= self.all.len() {
            return;
        }
        let c = self.all.swap_remove(i);
        cx.emit(PaletteEvent::Run(c.cmd));
    }

    /// Puts hint `i` in place of the word being typed.
    fn take_hint(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.hints.clone() else {
            return;
        };
        let Some(h) = c.hints.get(i) else {
            return;
        };
        let text = self.field.read(cx).text().to_string();
        let done = ferry_core::fsd_query::apply_hint(&text, &c, h);
        self.field.update(cx, |f, cx| f.set_text(&done, cx));
        window.focus(&self.field.read(cx).focus_handle(cx), cx);
        self.filter(&done, cx);
    }

    /// Tab: the next choice, round to the first after the last.
    fn next(&mut self, _: &PalNext, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.rows().len();
        if n > 0 {
            self.at = (self.at + 1) % n;
            self.scroll
                .scroll_to_item(self.at, gpui::ScrollStrategy::Top);
            cx.notify();
        }
    }

    /// ⇧Tab: the choice before, round to the last from the first.
    fn prev(&mut self, _: &PalPrev, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.rows().len();
        if n > 0 {
            self.at = (self.at + n - 1) % n;
            self.scroll
                .scroll_to_item(self.at, gpui::ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn up(&mut self, _: &PalUp, _: &mut Window, cx: &mut Context<Self>) {
        self.at = self.at.saturating_sub(1);
        self.scroll
            .scroll_to_item(self.at, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    fn down(&mut self, _: &PalDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.at + 1 < self.rows().len() {
            self.at += 1;
        }
        self.scroll
            .scroll_to_item(self.at, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    /// The rows shown: group, label and keys.
    fn rows(&self) -> Vec<(SharedString, SharedString, &'static str)> {
        match &self.special {
            Some(Special::Modes) => {
                return MODES
                    .iter()
                    .map(|(prefix, what)| ((*prefix).into(), (*what).into(), ""))
                    .collect();
            }
            Some(Special::Folders(found)) => {
                return found
                    .iter()
                    .map(|p| ("Folder".into(), ferry_core::platform::shown(p).into(), ""))
                    .collect();
            }
            Some(Special::Words(listed)) => {
                return listed
                    .iter()
                    .map(|(name, about)| ((*name).into(), (*about).into(), ""))
                    .collect();
            }
            None => {}
        }
        if self.files.is_some() {
            let cmds = self
                .cmds
                .iter()
                .filter_map(|&i| self.all.get(i))
                .map(|c| (c.group.into(), c.label.clone().into(), c.keys));
            let files = self
                .shown
                .iter()
                .filter_map(|&i| self.found.get(i))
                .map(|e| {
                    let group = if e.dir { "Folder" } else { "File" };
                    (
                        group.into(),
                        ferry_core::platform::shown(&e.path).into(),
                        "",
                    )
                });
            cmds.chain(files).collect()
        } else {
            self.shown
                .iter()
                .filter_map(|&i| self.all.get(i))
                .map(|c| (c.group.into(), c.label.clone().into(), c.keys))
                .collect()
        }
    }
}

/// What `f` found and how long it took: a search's time, shown beside its results.
pub(crate) fn timed<T, E>(f: impl FnOnce() -> Result<T, E>) -> Result<(T, std::time::Duration), E> {
    let start = std::time::Instant::now();
    f().map(|r| (r, start.elapsed()))
}

/// A page of what fsd finds for `q`, from its `offset`th, and where the next one starts.
#[cfg(feature = "fsd")]
fn find(q: &str, offset: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    let found = ferry_core::fsd::find(q, offset, FIND_PAGE)?;
    Ok((found.entries, found.next))
}

#[cfg(not(feature = "fsd"))]
fn find(_: &str, _: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    let _ = FIND_PAGE;
    Err("This build can't search with Ferry Service: build it with --features fsd.".into())
}

impl Render for PaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let rows = self.rows();
        let n = rows.len();
        let at = self.at;
        let (o, inside) = (self.opts, self.inside);
        let opt = |id: &'static str,
                   glyph: &'static str,
                   label: &'static str,
                   on: bool,
                   f: fn(&mut FindOpts, &mut bool),
                   cx: &mut Context<Self>| {
            toggle_button(
                id,
                glyph,
                label,
                on,
                t,
                cx.listener(move |this, _, _, cx| this.flip(f, cx)),
            )
            .into_any_element()
        };
        let has_found = self.files.is_some() && !self.found.is_empty();
        // The field, with the file search's options inside its box; quick open has none.
        let field_box = crate::widgets::search_box(&self.field, false, window, cx).flex_none();
        let field_box = if self.quick.is_some() {
            field_box
        } else {
            field_box
                .child(opt(
                    "pal-inside",
                    "≡",
                    "Find the words inside files instead of in names",
                    inside,
                    |_, i| *i = !*i,
                    cx,
                ))
                .child(opt(
                    "pal-case",
                    "Aa",
                    "Match case, finding files",
                    o.case && !inside,
                    |o, _| o.case = !o.case,
                    cx,
                ))
                .child(opt(
                    "pal-word",
                    "ab",
                    "Match whole word, finding files",
                    o.word && !inside,
                    |o, _| o.word = !o.word,
                    cx,
                ))
                .child(opt(
                    "pal-regex",
                    ".*",
                    "Use regular expression, finding files",
                    o.regex && !inside,
                    |o, _| o.regex = !o.regex,
                    cx,
                ))
                .child(div().w_px().h(px(16.)).mx_0p5().bg(t.line))
                .child(icon_button(
                    "pal-tab",
                    Icon::NewTab,
                    "Open in new tab",
                    has_found,
                    t,
                    cx.listener(|this, _, _, cx| this.open_tab(cx)),
                ))
        };
        // Below what fsd found: the rest of it.
        let files_row =
            (self.files.is_some() && self.next.is_some()).then(|| {
                div().flex().flex_row().items_center().px_1().child(
                    crate::widgets::wide_word_button(
                        "pal-more",
                        if self.more_busy {
                            "Loading more…".to_string()
                        } else {
                            format!("Load {FIND_PAGE} more")
                        },
                        t,
                        cx.listener(|this, _, _, cx| this.more(cx)),
                    ),
                )
            });
        // Under the field: what the word being typed can become, the first taken with Tab.
        let hints_row = self.hints.as_ref().map(|c| {
            div()
                .px_1()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1()
                .children(c.hints.iter().take(12).enumerate().map(|(i, h)| {
                    let about: SharedString = h.about.into();
                    div()
                        .id(("pal-hint", i))
                        .named(gpui::Role::Button, h.word.to_string())
                        .reached()
                        .px_1p5()
                        .py_0p5()
                        .rounded(crate::theme::size::r6())
                        .border_1()
                        .border_color(if i == 0 { t.accent } else { t.line_strong })
                        .when(i == 0, |d| d.bg(t.selected))
                        .hover(|d| d.bg(t.hover))
                        .cursor_pointer()
                        .text_xs()
                        .font_family(crate::theme::MONO)
                        .child(h.word.clone())
                        .tooltip(move |_, cx| crate::widgets::Tip::view(about.clone(), cx))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.take_hint(i, window, cx)),
                        )
                }))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.subtle)
                        .child("Click to put in"),
                )
        });
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::next))
            .on_action(cx.listener(Self::prev))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(|this, _: &PalOpenTab, _, cx| this.open_tab(cx)))
            .w(px(620.))
            .max_w_full()
            .h(px(440.))
            .flex()
            .flex_col()
            .bg(t.overlay)
            .rounded(crate::theme::size::r12())
            .shadow(t.dialog())
            .p_2()
            .gap_2()
            .child(field_box)
            .children(hints_row)
            .when_some(self.finding.clone(), |d, w| {
                d.child(div().px_2().text_color(t.muted).child(w))
            })
            .child(crate::scrollbar::uniform(
                uniform_list(
                    "palette",
                    n,
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        range
                            .map(|i| {
                                let (group, label, keys) = rows[i].clone();
                                div()
                                    .id(("pal", i))
                                    .named(gpui::Role::ListBoxOption, format!("{label}, {group}"))
                                    .aria_selected(i == at)
                                    .aria_position_in_set(i + 1)
                                    .aria_size_of_set(n)
                                    .w_full()
                                    .h(px(crate::theme::size::CTL_MD))
                                    .px_2()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .rounded(crate::theme::size::r8())
                                    .when(i == at, |d| d.bg(t.selected))
                                    .when(i != at, |d| d.hover(|s| s.bg(t.hover)))
                                    .child(
                                        div()
                                            .w(px(80.))
                                            .flex_none()
                                            .text_xs()
                                            .text_color(t.subtle)
                                            .child(group),
                                    )
                                    .child(div().flex_1().min_w_0().truncate().child(label))
                                    .child(div().text_xs().text_color(t.subtle).child(keys))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.at = i;
                                        this.run(cx)
                                    }))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1(),
                Some(&self.scroll),
            ))
            .children(files_row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_open_ranks_names_then_paths_then_spread_letters() {
        let w = |s: &str| {
            s.split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        };
        assert_eq!(quick_rank("src/pane/code.rs", &w("code")), Some(0));
        assert_eq!(quick_rank("src/pane/code.rs", &w("pane code")), Some(1));
        assert_eq!(quick_rank("src/pane/code.rs", &w("pncd")), Some(2));
        assert_eq!(quick_rank("src/pane/code.rs", &w("xyz")), None);
    }

    #[test]
    fn every_word_typed_is_in_it() {
        let w = |s: &str| {
            s.split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        };
        assert!(fits("Here New folder…", &w("new fol")));
        assert!(fits("Favourite Photos on PC", &w("pho")));
        assert!(!fits("Here Rename…", &w("new")));
    }

    #[test]
    fn a_prefix_picks_the_mode_and_none_finds_places_and_files() {
        assert_eq!(read_typed(": ext:pdf "), Typed::Files("ext:pdf"));
        assert_eq!(
            read_typed(">new  Fol"),
            Typed::Choices('>', vec!["new".into(), "fol".into()])
        );
        assert_eq!(read_typed("@ Pho"), Typed::Choices('@', vec!["pho".into()]));
        assert_eq!(read_typed(">"), Typed::Choices('>', vec![]));
        assert_eq!(
            read_typed("#work"),
            Typed::Choices('#', vec!["work".into()])
        );
        assert_eq!(
            read_typed("!tidy"),
            Typed::Choices('!', vec!["tidy".into()])
        );
        assert_eq!(read_typed("/usr/lo"), Typed::Path("/usr/lo"));
        assert_eq!(read_typed("~/Doc"), Typed::Path("~/Doc"));
        assert_eq!(read_typed("?si"), Typed::Words(vec!["si".into()]));
        // Every mode listed is one read.
        for (prefix, _) in MODES {
            assert_ne!(read_typed(prefix), Typed::Modes, "{prefix}");
        }
        assert_eq!(read_typed(""), Typed::Modes);
        assert_eq!(read_typed("  "), Typed::Modes);
        assert_eq!(
            read_typed(" new fol "),
            Typed::PlacesAndFiles(vec!["new".into(), "fol".into()], "new fol")
        );
    }

    #[test]
    fn a_path_typed_is_its_folder_and_the_start_of_a_name() {
        let home = "/Users/me";
        assert_eq!(
            split_path("~/Doc", home),
            ("/Users/me".into(), "Doc".into())
        );
        assert_eq!(split_path("~", home), ("/Users".into(), "me".into()));
        assert_eq!(split_path("/usr/lo", home), ("/usr".into(), "lo".into()));
        assert_eq!(split_path("/usr/", home), ("/usr".into(), "".into()));
        assert_eq!(split_path("/", home), ("/".into(), "".into()));
        assert_eq!(split_path("/Us", home), ("/".into(), "Us".into()));
    }

    #[cfg(unix)]
    #[test]
    fn folders_starting_with_what_is_typed_are_listed() {
        let dir = std::env::temp_dir().join(format!("ferry-pal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["Docs", "downloads", "Music", ".hidden"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("dog.txt"), b"").unwrap();
        let at = dir.to_string_lossy().into_owned();
        let names = |stem: &str| -> Vec<String> {
            folders_in(&at, stem)
                .into_iter()
                .map(|p| p.rsplit('/').next().unwrap().to_string())
                .collect()
        };
        assert_eq!(names("do"), ["Docs", "downloads"]);
        assert_eq!(names(""), ["Docs", "downloads", "Music"]);
        assert_eq!(names("."), [".hidden"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
