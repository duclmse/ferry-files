//! The browse dialog: picks files or folders on the computer, or where to save a file, drawn by
//! the app over its window in place of the system's dialog. `paths` and `new_path` answer as
//! GPUI's `prompt_for_paths` and `prompt_for_new_path` do, so their callers read them the same
//! way. The window draws the one asked for last (`showing`); a new ask cancels the one before.

mod edit;
mod list;
mod places;

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{Theme, theme};
use crate::widgets::Named as _;
use crate::widgets::{icon_button, word_button};
use ferry_core::device::{self, Device, Entry};
use ferry_core::platform;
use futures::channel::oneshot;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, ClickEvent, Context, DragMoveEvent, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, px,
};
use list::{View, shown_entries};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

gpui::actions!(
    browse,
    [
        Back,
        Forward,
        Up,
        Into,
        NewFolder,
        ToggleHidden,
        TypePath,
        Rename,
        Trash,
        PutBack,
    ]
);

/// Where the Browse dialog's keys work: not while a field in it is typed in, which has these
/// keys itself. Settings > Keyboard changes them (`keys::COMMANDS`).
pub const KEYS_CONTEXT: &str = "Browse && !TextField";

pub fn bind_keys(cx: &mut gpui::App) {
    let c = Some(KEYS_CONTEXT);
    cx.bind_keys([
        crate::keys::key("secondary-[", Back, c, cx),
        crate::keys::key("secondary-left", Back, c, cx),
        crate::keys::key("secondary-]", Forward, c, cx),
        crate::keys::key("secondary-right", Forward, c, cx),
        crate::keys::key("secondary-up", Up, c, cx),
        crate::keys::key("backspace", Up, c, cx),
        crate::keys::key("secondary-down", Into, c, cx),
        crate::keys::key("secondary-shift-n", NewFolder, c, cx),
        crate::keys::key("secondary-shift-.", ToggleHidden, c, cx),
        // ⇧⌘. on a Mac comes as the character Shift makes.
        crate::keys::key("secondary->", ToggleHidden, c, cx),
        crate::keys::key("secondary-l", TypePath, c, cx),
        crate::keys::key("f2", Rename, c, cx),
        crate::keys::key("secondary-backspace", Trash, c, cx),
        crate::keys::key("secondary-delete", Trash, c, cx),
        crate::keys::key("secondary-z", PutBack, c, cx),
    ]);
}

/// What a pick answers: the paths picked, or None when it was cancelled.
pub type Paths = Result<Option<Vec<PathBuf>>, String>;
/// What a save answers: where to save, or None when it was cancelled.
pub type NewPath = Result<Option<PathBuf>, String>;

/// The dialog on show, if any, for the window to draw over everything.
#[derive(Default)]
pub struct Showing(Option<Entity<Browse>>);

impl gpui::Global for Showing {}

/// The dialog to draw now.
pub fn showing(cx: &App) -> Option<Entity<Browse>> {
    cx.try_global::<Showing>().and_then(|s| s.0.clone())
}

/// The folder each kind of ask was last answered in (`Ask::key`), where its next one starts;
/// "" is the last of any kind, for a kind not asked before.
static LAST_DIR: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
/// The dialog's size, as it was last dragged to.
static SIZE: Mutex<(f32, f32)> = Mutex::new((760., 520.));
/// Hidden items shown, and the order, as last set.
static VIEW: Mutex<View> = Mutex::new(View::START);
/// The sidebar's favourites and the computer's folders shown lately, newest first, for the
/// places list.
static KNOWN: Mutex<(Vec<String>, Vec<String>)> = Mutex::new((Vec::new(), Vec::new()));

/// The app's favourites and recent folders (app paths), for the dialog's places.
pub fn know(favs: &[String], recent: &[String]) {
    if let Ok(mut k) = KNOWN.lock()
        && (k.0 != favs || k.1 != recent)
    {
        *k = (favs.to_vec(), recent.to_vec());
    }
}

/// Files of some kinds alone to be picked: the others are dimmed.
#[derive(Clone, Copy)]
pub struct Kinds {
    /// What they are, said in the dialog ("Pictures").
    pub label: &'static str,
    /// Their extensions, in lower case.
    pub exts: &'static [&'static str],
}

impl Kinds {
    fn fit(&self, name: &str) -> bool {
        let ext = name
            .rsplit_once('.')
            .map(|(_, x)| x.to_ascii_lowercase())
            .unwrap_or_default();
        self.exts.contains(&ext.as_str())
    }
}

pub const PICTURES: Kinds = Kinds {
    label: "Pictures",
    exts: &["jpg", "jpeg", "png", "gif", "webp", "svg"],
};

pub const SCRIPTS: Kinds = Kinds {
    label: "Lua scripts",
    exts: &["lua"],
};

/// What Ferry opens as folders.
pub const ARCHIVES: Kinds = Kinds {
    label: "Archives",
    exts: &[
        "zip", "apk", "jar", "cbz", "xapk", "ipa", "aar", "war", "whl", "vsix", "nupkg", "rar",
        "cbr", "7z", "cb7", "tar", "cbt", "tgz", "gz", "tbz", "tbz2", "bz2", "tzst", "zst", "iso",
    ],
};

pub const FILE_LISTS: Kinds = Kinds {
    label: "Everything file lists",
    exts: &["efu"],
};

/// Asks for files or folders on the computer, as `prompt_for_paths` does.
pub fn paths(cx: &mut App, o: gpui::PathPromptOptions) -> oneshot::Receiver<Paths> {
    ask_paths(cx, o, None)
}

/// [`paths`] for files of `kinds` alone.
pub fn paths_of(
    cx: &mut App,
    o: gpui::PathPromptOptions,
    kinds: Kinds,
) -> oneshot::Receiver<Paths> {
    ask_paths(cx, o, Some(kinds))
}

fn ask_paths(
    cx: &mut App,
    o: gpui::PathPromptOptions,
    kinds: Option<Kinds>,
) -> oneshot::Receiver<Paths> {
    let (tx, rx) = oneshot::channel();
    let title = o.prompt.map(|p| p.to_string()).unwrap_or_else(|| {
        if o.directories && !o.files {
            "Choose".into()
        } else {
            "Open".into()
        }
    });
    let key = format!("{title}|{}{}", u8::from(o.files), u8::from(o.directories));
    let start = last_dir(&key, true).unwrap_or_else(home);
    let ask = Ask {
        title,
        files: o.files,
        dirs: o.directories,
        multiple: o.multiple,
        save_name: None,
        kinds,
        key,
    };
    show(ask, start, Answer::Paths(tx), cx);
    rx
}

/// Asks where to save a file, starting in `dir` with `name`, as `prompt_for_new_path` does
/// (in the folder the last save went to, when there was one).
pub fn new_path(cx: &mut App, dir: &Path, name: Option<&str>) -> oneshot::Receiver<NewPath> {
    let (tx, rx) = oneshot::channel();
    let key = "save".to_string();
    let start = last_dir(&key, false).unwrap_or_else(|| platform::app_path(dir));
    let ask = Ask {
        title: "Save".into(),
        files: true,
        dirs: false,
        multiple: false,
        save_name: Some(name.unwrap_or_default().to_string()),
        kinds: None,
        key,
    };
    show(ask, start, Answer::Save(tx), cx);
    rx
}

/// Where an ask of kind `key` starts: where the last one was answered (or, with `any`, where
/// any was), if that folder is still there.
fn last_dir(key: &str, any: bool) -> Option<String> {
    let map = LAST_DIR.lock().ok()?;
    let d = map
        .get(key)
        .or_else(|| any.then(|| map.get("")).flatten())?;
    platform::native(d).is_dir().then(|| d.clone())
}

fn home() -> String {
    dirs::home_dir()
        .map(|h| platform::app_path(&h))
        .unwrap_or_else(|| "/".into())
}

fn show(ask: Ask, start: String, answer: Answer, cx: &mut App) {
    // The one before is cancelled: one dialog at a time.
    if let Some(old) = showing(cx) {
        old.update(cx, |b, _| b.answer(None));
    }
    let b = cx.new(|cx| Browse::new(ask, start, answer, cx));
    cx.set_global(Showing(Some(b)));
    cx.refresh_windows();
}

struct Ask {
    title: String,
    files: bool,
    dirs: bool,
    multiple: bool,
    /// Saving: the name to start with.
    save_name: Option<String>,
    kinds: Option<Kinds>,
    /// The kind of ask, for where the next of its kind starts.
    key: String,
}

enum Answer {
    Paths(oneshot::Sender<Paths>),
    Save(oneshot::Sender<NewPath>),
}

/// The dialog's corner, dragged to size it.
struct Corner;

pub struct Browse {
    /// Show all files, under the pointer: drawn brighter.
    hot: crate::widgets::Hot,
    ask: Ask,
    answer: Option<Answer>,
    dev: Arc<Device>,
    /// The folder shown (an app path), what's in it, and that as shown.
    dir: String,
    listed: Vec<Entry>,
    entries: Vec<Entry>,
    error: Option<String>,
    /// A problem to say once the listing asked for is in (the Trash refused something).
    error_next: Option<String>,
    /// Counts the listings asked for, so only the last one asked is shown.
    asked: u64,
    picked: BTreeSet<usize>,
    /// Where a Shift-click's range starts.
    anchor: Option<usize>,
    /// The folders gone back from and forward from.
    back: Vec<String>,
    fwd: Vec<String>,
    places: Vec<(String, String)>,
    /// The path typed in place of the folders' names.
    typing_path: bool,
    path_field: Entity<TextField>,
    name_field: Option<Entity<TextField>>,
    /// A new folder or a new name being typed, over the list.
    edit: Option<edit::Edit>,
    /// Paths to pick once the listing has them (a folder just made, a file dropped).
    pick_next: Vec<String>,
    /// The menu open, where, and whether for the items picked (or for the folder).
    menu: Option<(Point<Pixels>, bool)>,
    /// What the last Move to Trash took (app paths), for ⌘Z to put back.
    trashed: Vec<String>,
    /// Files of any kind may be picked, though the ask was for some kinds.
    any_kind: bool,
    /// The letters typed to go to a name, and when the last one was.
    jump: (String, Option<Instant>),
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    focus_first: bool,
    _subs: Vec<Subscription>,
}

impl Focusable for Browse {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Browse {
    fn new(ask: Ask, start: String, answer: Answer, cx: &mut Context<Self>) -> Self {
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let mut places = dev.quick_dirs();
        places.push((platform::COMPUTER.to_string(), "/".into()));
        let path_field = cx.new(|cx| TextField::new(&start, 0..0, cx));
        let mut subs = vec![
            cx.subscribe(&path_field, |this, _, ev: &FieldEvent, cx| match ev {
                FieldEvent::Submit(p) => {
                    this.typing_path = false;
                    this.focus_first = true;
                    this.typed_path(p.trim().to_string(), cx)
                }
                FieldEvent::Cancel => {
                    this.typing_path = false;
                    this.focus_first = true;
                    cx.notify();
                }
                FieldEvent::Changed(_) => {}
            }),
        ];
        let name_field = ask.save_name.as_ref().map(|n| {
            // The name picked up to its extension, to be typed over.
            let stem = n.rfind('.').filter(|&i| i > 0).unwrap_or(n.len());
            cx.new(|cx| TextField::new(n, 0..stem, cx))
        });
        if let Some(f) = &name_field {
            subs.push(cx.subscribe(f, |this, _, ev: &FieldEvent, cx| match ev {
                FieldEvent::Submit(_) => this.confirm(cx),
                FieldEvent::Cancel => this.finish(None, cx),
                // The note under it follows the name.
                FieldEvent::Changed(_) => cx.notify(),
            }));
        }
        let mut b = Browse {
            hot: Default::default(),
            ask,
            answer: Some(answer),
            dev,
            dir: String::new(),
            listed: vec![],
            entries: vec![],
            error: None,
            error_next: None,
            asked: 0,
            picked: BTreeSet::new(),
            anchor: None,
            back: vec![],
            fwd: vec![],
            places,
            typing_path: false,
            path_field,
            name_field,
            edit: None,
            pick_next: vec![],
            menu: None,
            trashed: vec![],
            any_kind: false,
            jump: (String::new(), None),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            focus_first: true,
            _subs: subs,
        };
        b.show_dir(start, cx);
        b
    }

    /// Gives the caller its answer (None: cancelled) and goes.
    fn answer(&mut self, picked: Option<Vec<PathBuf>>) {
        match self.answer.take() {
            Some(Answer::Paths(tx)) => {
                let _ = tx.send(Ok(picked));
            }
            Some(Answer::Save(tx)) => {
                let _ = tx.send(Ok(picked.and_then(|p| p.into_iter().next())));
            }
            None => {}
        }
    }

    /// Answers and closes the dialog.
    fn finish(&mut self, picked: Option<Vec<PathBuf>>, cx: &mut Context<Self>) {
        if picked.is_some()
            && let Ok(mut d) = LAST_DIR.lock()
        {
            d.insert(self.ask.key.clone(), self.dir.clone());
            d.insert(String::new(), self.dir.clone());
        }
        self.answer(picked);
        let me = cx.entity_id();
        if showing(cx).is_some_and(|b| b.entity_id() == me) {
            cx.set_global(Showing(None));
        }
        cx.refresh_windows();
    }

    /// Goes to the folder `dir`, for Back to come back.
    fn open(&mut self, dir: String, cx: &mut Context<Self>) {
        if dir != self.dir {
            self.back.push(std::mem::take(&mut self.dir));
            self.fwd.clear();
        }
        self.show_dir(dir, cx);
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.back.pop() {
            self.fwd.push(std::mem::take(&mut self.dir));
            self.show_dir(d, cx);
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.fwd.pop() {
            self.back.push(std::mem::take(&mut self.dir));
            self.show_dir(d, cx);
        }
    }

    /// Lists the folder `dir`.
    fn show_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        if dir != self.dir {
            self.edit = None;
            self.typing_path = false;
        }
        self.dir = dir.clone();
        self.picked.clear();
        self.anchor = None;
        self.menu = None;
        let dev = self.dev.clone();
        cx.spawn(async move |this, cx| {
            let listed = cx
                .background_executor()
                .spawn(async move { dev.listdir(&dir).map_err(|e| e.to_string()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                match listed {
                    Ok(es) => {
                        this.listed = es;
                        this.entries = shown_entries(this.listed.clone(), view());
                        this.error = this.error_next.take();
                    }
                    Err(e) => {
                        this.listed.clear();
                        this.entries.clear();
                        this.error = Some(e);
                    }
                }
                this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                // A folder just made, or a file dropped: picked, so the button takes it.
                let next = std::mem::take(&mut this.pick_next);
                let found: BTreeSet<usize> = next
                    .iter()
                    .filter_map(|p| this.entries.iter().position(|e| e.path == *p))
                    .collect();
                if let Some(&first) = found.iter().next() {
                    this.pick_one(first, cx);
                    this.picked = found;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Lists the folder shown again.
    fn relist(&mut self, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        self.show_dir(dir, cx);
    }

    /// The order or hidden items changed: the listing shown again, what's picked kept.
    fn set_view(&mut self, f: impl FnOnce(&mut View), cx: &mut Context<Self>) {
        let mut v = view();
        f(&mut v);
        if let Ok(mut at) = VIEW.lock() {
            *at = v;
        }
        let picked: Vec<String> = self
            .picked
            .iter()
            .filter_map(|&i| self.entries.get(i).map(|e| e.path.clone()))
            .collect();
        self.entries = shown_entries(self.listed.clone(), v);
        self.picked = picked
            .iter()
            .filter_map(|p| self.entries.iter().position(|e| e.path == *p))
            .collect();
        self.anchor = self.picked.iter().next().copied();
        self.menu = None;
        cx.notify();
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if self.dir != "/" {
            let up = device::dirname(&self.dir);
            let from = self.dir.clone();
            self.pick_next = vec![from];
            self.open(if up.is_empty() { "/".into() } else { up }, cx);
        }
    }

    /// Picks the item `i` alone and shows it; saving, a file gives its name.
    fn pick_one(&mut self, i: usize, cx: &mut Context<Self>) {
        self.picked = BTreeSet::from([i]);
        self.anchor = Some(i);
        self.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center);
        if let (Some(f), Some(e)) = (&self.name_field, self.entries.get(i))
            && !e.dir
        {
            let name = e.name.clone();
            f.update(cx, |f, cx| f.set_text(&name, cx));
        }
        cx.notify();
    }

    /// Whether the item can be picked: a folder, or a file of the kinds asked for.
    fn can_pick(&self, e: &Entry) -> bool {
        e.dir
            || (self.ask.files && (self.any_kind || self.ask.kinds.is_none_or(|k| k.fit(&e.name))))
    }

    /// The path to be typed in place of the folders' names, starting with `with` (or the
    /// folder's, chosen to be typed over).
    fn type_path(&mut self, with: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let (text, all) = match with {
            Some(w) => (w.to_string(), false),
            None => (platform::shown(&self.dir), true),
        };
        self.path_field.update(cx, |f, cx| {
            f.set_text(&text, cx);
            if all {
                f.choose_all(cx);
            }
        });
        window.focus(&self.path_field.focus_handle(cx), cx);
        self.typing_path = true;
        self.menu = None;
        cx.notify();
    }

    /// A path typed: a folder is shown, a file is picked (or named, saving).
    fn typed_path(&mut self, p: String, cx: &mut Context<Self>) {
        if p.is_empty() {
            return;
        }
        let p = match p.strip_prefix('~') {
            Some(rest) => format!("{}{rest}", platform::native(&home()).display()),
            None => p,
        };
        let native = PathBuf::from(&p);
        let app = if native.is_absolute() {
            platform::app_path(&native)
        } else {
            device::join(&self.dir, &p)
        };
        let real = platform::native(&app);
        if real.is_dir() {
            self.open(app, cx);
        } else if real.is_file() && self.ask.files {
            if let Some(f) = &self.name_field {
                let name = device::basename(&app).to_string();
                f.update(cx, |f, cx| f.set_text(&name, cx));
                self.open(device::dirname(&app), cx);
            } else {
                self.finish(Some(vec![real]), cx);
            }
        } else {
            self.error = Some(format!("{p} isn't there."));
            cx.notify();
        }
    }

    /// Files or folders dropped from elsewhere: a folder is gone to, files are picked where
    /// they are (saving, the file gives its name).
    fn dropped(&mut self, paths: &gpui::ExternalPaths, cx: &mut Context<Self>) {
        let paths: Vec<&PathBuf> = paths.paths().iter().collect();
        let Some(first) = paths.first() else {
            return;
        };
        let app = platform::app_path(first);
        if first.is_dir() && paths.len() == 1 {
            self.open(app, cx);
            return;
        }
        let dir = device::dirname(&app);
        if let Some(f) = &self.name_field {
            let name = device::basename(&app).to_string();
            f.update(cx, |f, cx| f.set_text(&name, cx));
        }
        let take = if self.ask.multiple { paths.len() } else { 1 };
        self.pick_next = paths
            .iter()
            .take(take)
            .map(|p| platform::app_path(p))
            .filter(|p| device::dirname(p) == dir)
            .collect();
        if dir == self.dir {
            self.relist(cx);
        } else {
            self.open(dir, cx);
        }
    }

    /// A row clicked: picked (with Ctrl or Shift, more of them), and on a double click, a folder
    /// opened or a file taken.
    fn row_click(&mut self, i: usize, ev: &ClickEvent, cx: &mut Context<Self>) {
        let Some(e) = self.entries.get(i).cloned() else {
            return;
        };
        if ev.click_count() >= 2 {
            if e.dir {
                self.open(e.path, cx);
            } else {
                self.picked = BTreeSet::from([i]);
                self.confirm(cx);
            }
            return;
        }
        let m = ev.modifiers();
        if self.ask.multiple && m.shift {
            let from = self.anchor.unwrap_or(i);
            self.picked = (from.min(i)..=from.max(i))
                .filter(|&j| self.entries.get(j).is_some_and(|e| self.can_pick(e)))
                .collect();
        } else if self.ask.multiple && m.secondary(cx) {
            if !self.picked.remove(&i) {
                self.picked.insert(i);
            }
            self.anchor = Some(i);
        } else {
            self.picked = BTreeSet::from([i]);
            self.anchor = Some(i);
        }
        // Saving: a file picked gives its name.
        if let (Some(f), false) = (&self.name_field, e.dir) {
            f.update(cx, |f, cx| f.set_text(&e.name, cx));
        }
        cx.notify();
    }

    /// The main button: what's picked is taken (a folder alone is opened, picking files), or,
    /// saving, the name in this folder.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = &self.name_field {
            let name = f.read(cx).text().trim().to_string();
            match save_target(&self.dir, &name) {
                Err(why) => {
                    self.error = Some(why);
                    cx.notify();
                }
                Ok(to) if to.is_dir() => {
                    self.error = Some(format!("“{name}” is a folder."));
                    cx.notify();
                }
                Ok(to) if to.exists() => {
                    let me = cx.entity().downgrade();
                    crate::ask::Ask::new(
                        format!("Replace “{name}”?"),
                        "A file with this name is already in this folder. Saving replaces it.",
                        "Replace",
                        move |_, cx| {
                            let _ =
                                me.update(cx, |this, cx| this.finish(Some(vec![to.clone()]), cx));
                        },
                    )
                    .danger()
                    .show(cx);
                }
                Ok(to) => self.finish(Some(vec![to]), cx),
            }
            return;
        }
        let chosen: Vec<Entry> = self
            .picked
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .filter(|e| self.can_pick(e))
            .cloned()
            .collect();
        match pick_of(&chosen, self.ask.files, self.ask.dirs) {
            Pick::Open(dir) => self.open(dir, cx),
            Pick::Take(paths) => {
                let paths = paths.iter().map(|p| platform::native(p)).collect();
                self.finish(Some(paths), cx)
            }
            Pick::Here if self.ask.dirs => {
                let here = platform::native(&self.dir);
                self.finish(Some(vec![here]), cx)
            }
            Pick::Here => {}
        }
    }

    /// Goes into the folder picked, when one folder alone is.
    fn open_picked(&mut self, cx: &mut Context<Self>) {
        let one = self.picked.iter().next().and_then(|&i| self.entries.get(i));
        if let Some(e) = one.filter(|e| e.dir).cloned() {
            self.open(e.path, cx);
        }
    }

    fn keys(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A field being typed in has these keys itself (Enter and Esc come as its events).
        let typing = self.path_field.read(cx).focused(window)
            || self
                .edit
                .as_ref()
                .is_some_and(|e| e.field.read(cx).focused(window))
            || self
                .name_field
                .as_ref()
                .is_some_and(|f| f.read(cx).focused(window));
        if typing {
            return;
        }
        let k = &ev.keystroke;
        let m = &k.modifiers;
        let cmd = m.secondary(cx);
        let key = k.key.as_str();
        match key {
            "escape" if self.menu.is_some() => {
                self.menu = None;
                cx.notify();
            }
            "escape" => self.finish(None, cx),
            "enter" => self.confirm(cx),
            // The keys Settings > Keyboard changes are actions (`bind_keys`), matched first.
            "up" | "down" if !cmd && !self.entries.is_empty() => {
                let last = self.entries.len() - 1;
                let at = self.picked.iter().next().copied();
                let i = match (key, at) {
                    ("up", Some(i)) => i.saturating_sub(1),
                    ("down", Some(i)) => (i + 1).min(last),
                    ("up", None) => last,
                    _ => 0,
                };
                self.pick_one(i, cx);
            }
            _ => {
                let ch = k.key_char.as_deref().filter(|c| {
                    !cmd && !m.control && !m.alt && c.chars().count() == 1 && !c.trim().is_empty()
                });
                match ch {
                    // A path typed from the start.
                    Some(c @ ("/" | "~")) => {
                        let c = c.to_string();
                        self.type_path(Some(&c), window, cx)
                    }
                    Some(c) => {
                        let c = c.to_string();
                        self.jump_to(&c, cx)
                    }
                    None => return,
                }
            }
        }
        cx.stop_propagation();
    }

    /// A letter typed with the list in hand: the first name starting with the letters typed
    /// lately is picked.
    fn jump_to(&mut self, c: &str, cx: &mut Context<Self>) {
        let now = Instant::now();
        let stale = self
            .jump
            .1
            .is_none_or(|t| now.duration_since(t).as_millis() > 1000);
        if stale {
            self.jump.0.clear();
        }
        self.jump.0.push_str(c);
        self.jump.1 = Some(now);
        if let Some(i) = list::starting_with(&self.entries, &self.jump.0) {
            self.pick_one(i, cx);
        }
    }

    /// What the main button says.
    fn button_words(&self) -> String {
        if self.name_field.is_some() {
            return "Save".into();
        }
        let chosen: Vec<&Entry> = self
            .picked
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .collect();
        match chosen.as_slice() {
            // A folder alone, picking files: Open goes into it.
            [e] if e.dir && !self.ask.dirs => "Open".into(),
            _ => self.ask.title.clone(),
        }
    }

    /// The note by the buttons: what went wrong, or, saving, what the name typed would do.
    fn note(&self, t: Theme, cx: &App) -> Option<(String, gpui::Rgba)> {
        if let Some(e) = self.error.clone().filter(|_| !self.entries.is_empty()) {
            return Some((e, t.danger));
        }
        let f = self.name_field.as_ref()?;
        let name = f.read(cx).text().trim();
        let there = (!name.is_empty() && !name.contains(['/', '\\']))
            .then(|| platform::native(&device::join(&self.dir, name)))
            .filter(|p| p.exists())
            .map(|p| p.is_dir());
        save_note(name, self.ask.save_name.as_deref().unwrap_or(""), there).map(|n| (n, t.warn))
    }

    fn toolbar(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hidden = view().hidden;
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(icon_button(
                "browse-back",
                Icon::Left,
                "Back (⌘[)",
                !self.back.is_empty(),
                t,
                cx.listener(|this, _, _, cx| this.go_back(cx)),
            ))
            .child(icon_button(
                "browse-forward",
                Icon::Right,
                "Forward (⌘])",
                !self.fwd.is_empty(),
                t,
                cx.listener(|this, _, _, cx| this.go_forward(cx)),
            ))
            .child(icon_button(
                "browse-up",
                Icon::ArrowUp,
                "The folder it's in (Backspace)",
                self.dir != "/",
                t,
                cx.listener(|this, _, _, cx| this.up(cx)),
            ))
            .child(div().flex_1().min_w_0().child(if self.typing_path {
                self.path_field.clone().into_any_element()
            } else {
                self.crumbs(t, cx).into_any_element()
            }))
            .child(
                div()
                    .rounded(crate::theme::size::r8())
                    .when(hidden, |d| d.bg(t.hover_strong))
                    .child(icon_button(
                        "browse-hidden",
                        Icon::Eye,
                        if hidden {
                            "Hide hidden files (⇧⌘.)"
                        } else {
                            "Show hidden files (⇧⌘.)"
                        },
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.set_view(|v| v.hidden = !v.hidden, cx)),
                    )),
            )
            .child(icon_button(
                "browse-new-folder",
                Icon::FolderPlus,
                "New folder (⇧⌘N)",
                self.dir != "/",
                t,
                cx.listener(|this, _, window, cx| this.start_new_folder(window, cx)),
            ))
    }
}

/// Hidden items shown, and the order, as last set.
fn view() -> View {
    VIEW.lock().map(|v| *v).unwrap_or(View::START)
}

impl Render for Browse {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if std::mem::take(&mut self.focus_first) {
            match &self.name_field {
                Some(f) => window.focus(&f.focus_handle(cx), cx),
                None => window.focus(&self.focus, cx),
            }
        }
        let only = self.ask.kinds.map(|k| k.label);
        let what = match (self.ask.files, self.ask.dirs, self.ask.multiple) {
            _ if self.name_field.is_some() => "Where to save it".to_string(),
            (true, false, false) => match only {
                Some(l) => format!("Pick a file: {l}"),
                None => "Pick a file".into(),
            },
            (true, false, true) => match only {
                Some(l) => format!("Pick files: {l} (Ctrl or Shift for more)"),
                None => "Pick files (Ctrl or Shift for more)".into(),
            },
            (false, true, false) => "Pick a folder, or go into it and press the button".into(),
            (false, true, true) => "Pick folders".into(),
            _ => "Pick files or folders".into(),
        };
        let note = self.note(t, cx);
        let words = self.button_words();
        let (w, h) = SIZE.lock().map(|s| *s).unwrap_or((760., 520.));
        div()
            .id("browse")
            .relative()
            .track_focus(&self.focus)
            .key_context("Browse")
            .on_action(cx.listener(|this, _: &Back, _, cx| this.go_back(cx)))
            .on_action(cx.listener(|this, _: &Forward, _, cx| this.go_forward(cx)))
            .on_action(cx.listener(|this, _: &Up, _, cx| this.up(cx)))
            .on_action(cx.listener(|this, _: &Into, _, cx| this.open_picked(cx)))
            .on_action(cx.listener(|this, _: &NewFolder, w, cx| this.start_new_folder(w, cx)))
            .on_action(cx.listener(|this, _: &ToggleHidden, _, cx| {
                this.set_view(|v| v.hidden = !v.hidden, cx)
            }))
            .on_action(cx.listener(|this, _: &TypePath, w, cx| this.type_path(None, w, cx)))
            .on_action(cx.listener(|this, _: &Rename, w, cx| this.start_rename(w, cx)))
            .on_action(cx.listener(|this, _: &Trash, _, cx| this.trash_picked(cx)))
            .on_action(cx.listener(|this, _: &PutBack, _, cx| this.put_back(cx)))
            .on_key_down(cx.listener(Self::keys))
            .w(px(w))
            .h(px(h))
            .max_w_full()
            .max_h_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .bg(t.overlay)
            .text_color(t.text)
            .rounded(crate::theme::size::r12())
            .border_2()
            .border_color(gpui::transparent_black())
            .shadow(t.dialog())
            .drag_over::<gpui::ExternalPaths>(|s, _, _, cx| s.border_color(theme(cx).accent))
            .on_drop(
                cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| this.dropped(paths, cx)),
            )
            // A column's edge let go.
            .on_drop(crate::split::done)
            // The corner dragged: the dialog, kept in the middle, grows on both sides.
            .on_drag_move(cx.listener(|_, e: &DragMoveEvent<Corner>, window, cx| {
                let mid = e.bounds.center();
                let room = window.viewport_size();
                let w = (2. * f32::from(e.event.position.x - mid.x))
                    .clamp(560., (f32::from(room.width) - 40.).max(560.));
                let h = (2. * f32::from(e.event.position.y - mid.y))
                    .clamp(380., (f32::from(room.height) - 40.).max(380.));
                if let Ok(mut s) = SIZE.lock() {
                    *s = (w, h);
                }
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.ask.title.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(t.muted)
                            .child(what),
                    )
                    .when(self.ask.kinds.is_some(), |d| {
                        d.child(
                            div()
                                .id("browse-any-kind")
                                .check_named("Show all files", self.any_kind)
                                .flex_none()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1p5()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(if self.hot.is(&"browse-any-kind".into()) {
                                    t.text
                                } else {
                                    t.muted
                                })
                                .on_hover(cx.listener(|this, on: &bool, _, cx| {
                                    if this.hot.follow("browse-any-kind".into(), *on) {
                                        cx.notify()
                                    }
                                }))
                                .child(crate::widgets::check_box(self.any_kind, t))
                                .child("Show all files")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.any_kind = !this.any_kind;
                                    // What's picked that can't be any more isn't.
                                    let keep: BTreeSet<usize> = this
                                        .picked
                                        .iter()
                                        .copied()
                                        .filter(|&i| {
                                            this.entries.get(i).is_some_and(|e| this.can_pick(e))
                                        })
                                        .collect();
                                    this.picked = keep;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(self.toolbar(t, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .child(self.places_list(t, cx))
                    .child(self.list_box(t, cx)),
            )
            .when_some(self.name_field.clone(), |d, f| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(50.)).text_color(t.muted).child("Name"))
                        .child(div().flex_1().child(f)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .children(note.map(|(n, c)| div().text_color(c).child(n))),
                    )
                    .child(word_button(
                        "browse-cancel",
                        None,
                        "Cancel",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.finish(None, cx)),
                    ))
                    .child(word_button(
                        "browse-ok",
                        None,
                        SharedString::from(words),
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.confirm(cx)),
                    )),
            )
            .child(
                div()
                    .id("browse-corner")
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(px(14.))
                    .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
                    .on_drag(Corner, |_, _, _, cx| cx.new(|_| gpui::Empty)),
            )
            .children(self.menu_view(t, cx))
    }
}

impl Drop for Browse {
    /// Gone without an answer (the window closed): the caller hears it was cancelled.
    fn drop(&mut self) {
        self.answer(None);
    }
}

/// Where saving `name` in the folder `dir` writes, or why it can't.
fn save_target(dir: &str, name: &str) -> Result<PathBuf, String> {
    if name.is_empty() {
        return Err("Type a name for the file.".into());
    }
    if name.contains(['/', '\\']) || name == "." || name == ".." {
        return Err("A name can't have / or \\ in it.".into());
    }
    if dir == "/" && cfg!(windows) {
        return Err("Pick a drive or a folder to save in.".into());
    }
    Ok(platform::native(&device::join(dir, name)))
}

/// What saving as `name` would do, said before Save is pressed: `there` is what's in the folder
/// by that name already (true: a folder), `start` the name asked with.
fn save_note(name: &str, start: &str, there: Option<bool>) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    if name.contains(['/', '\\']) {
        return Some("A name can't have / or \\ in it.".into());
    }
    match there {
        Some(true) => return Some(format!("“{name}” is a folder: give the file another name.")),
        Some(false) => return Some(format!("“{name}” is here already: saving replaces it.")),
        None => {}
    }
    let ext = |n: &str| {
        n.rfind('.')
            .filter(|&i| i > 0)
            .map(|i| n[i + 1..].to_ascii_lowercase())
    };
    let want = ext(start)?;
    match ext(name) {
        Some(got) if got == want => None,
        Some(got) => Some(format!("It ends .{got}, not .{want}.")),
        None => Some(format!("It has no .{want} at the end.")),
    }
}

/// What the main button does with the items `chosen`.
#[derive(Debug, PartialEq)]
enum Pick {
    /// Goes into this folder (picking files, a folder alone was picked).
    Open(String),
    /// Takes these (app paths).
    Take(Vec<String>),
    /// Nothing picked: the folder shown, when folders are picked.
    Here,
}

fn pick_of(chosen: &[Entry], files: bool, dirs: bool) -> Pick {
    if let [e] = chosen
        && e.dir
        && !dirs
    {
        return Pick::Open(e.path.clone());
    }
    let took: Vec<String> = chosen
        .iter()
        .filter(|e| if e.dir { dirs } else { files })
        .map(|e| e.path.clone())
        .collect();
    if took.is_empty() {
        Pick::Here
    } else {
        Pick::Take(took)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn e(name: &str, dir: bool) -> Entry {
        Entry {
            name: name.into(),
            path: format!("/x/{name}"),
            dir,
            size: 0,
            mtime: 0,
            hidden: false,
        }
    }

    #[test]
    fn the_button_takes_what_can_be_picked() {
        // Picking files, a folder alone is gone into.
        assert_eq!(
            pick_of(&[e("d", true)], true, false),
            Pick::Open("/x/d".into())
        );
        assert_eq!(
            pick_of(&[e("a", false), e("d", true)], true, false),
            Pick::Take(vec!["/x/a".into()])
        );
        // Picking folders, nothing picked is the folder shown.
        assert_eq!(pick_of(&[], false, true), Pick::Here);
        assert_eq!(
            pick_of(&[e("d", true)], false, true),
            Pick::Take(vec!["/x/d".into()])
        );
    }

    #[test]
    fn a_name_to_save_is_checked() {
        assert!(save_target("/x", "").is_err());
        assert!(save_target("/x", "a/b").is_err());
        assert!(save_target("/x", "..").is_err());
        assert!(save_target("/x", "a.txt").is_ok());
    }

    #[test]
    fn the_name_to_save_is_told_about_as_it_is_typed() {
        assert_eq!(save_note("", "a.txt", None), None);
        assert_eq!(save_note("b.txt", "a.txt", None), None);
        assert_eq!(save_note("b.TXT", "a.txt", None), None);
        assert!(
            save_note("b.md", "a.txt", None)
                .unwrap()
                .contains(".md, not .txt")
        );
        assert!(save_note("b", "a.txt", None).unwrap().contains("no .txt"));
        assert!(save_note("b", "notes", None).is_none());
        assert!(
            save_note("b.txt", "a.txt", Some(false))
                .unwrap()
                .contains("replaces")
        );
        assert!(
            save_note("b.txt", "a.txt", Some(true))
                .unwrap()
                .contains("folder")
        );
    }

    #[test]
    fn kinds_go_by_the_extension() {
        assert!(PICTURES.fit("a.JPG"));
        assert!(!PICTURES.fit("a.txt"));
        assert!(!PICTURES.fit("png"));
    }
}
