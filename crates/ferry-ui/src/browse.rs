//! The browse dialog: picks files or folders on the computer, or where to save a file, drawn by
//! the app over its window in place of the system's dialog. `paths` and `new_path` answer as
//! GPUI's `prompt_for_paths` and `prompt_for_new_path` do, so their callers read them the same
//! way. The window draws the one asked for last (`showing`); a new ask cancels the one before.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, Theme};
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::device::{self, Device, Entry};
use ferry_core::platform;
use futures::channel::oneshot;
use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, uniform_list, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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

/// The folder the last pick was made in, where the next one starts.
static LAST_DIR: Mutex<Option<String>> = Mutex::new(None);

/// Asks for files or folders on the computer, as `prompt_for_paths` does.
pub fn paths(cx: &mut App, o: gpui::PathPromptOptions) -> oneshot::Receiver<Paths> {
    let (tx, rx) = oneshot::channel();
    let start = LAST_DIR
        .lock()
        .ok()
        .and_then(|d| d.clone())
        .unwrap_or_else(home);
    let title = o.prompt.map(|p| p.to_string()).unwrap_or_else(|| {
        if o.directories && !o.files {
            "Choose".into()
        } else {
            "Open".into()
        }
    });
    let ask = Ask {
        title,
        files: o.files,
        dirs: o.directories,
        multiple: o.multiple,
        save_name: None,
    };
    show(ask, start, Answer::Paths(tx), cx);
    rx
}

/// Asks where to save a file, starting in `dir` with `name`, as `prompt_for_new_path` does.
pub fn new_path(cx: &mut App, dir: &Path, name: Option<&str>) -> oneshot::Receiver<NewPath> {
    let (tx, rx) = oneshot::channel();
    let ask = Ask {
        title: "Save".into(),
        files: true,
        dirs: false,
        multiple: false,
        save_name: Some(name.unwrap_or_default().to_string()),
    };
    show(ask, platform::app_path(dir), Answer::Save(tx), cx);
    rx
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
}

enum Answer {
    Paths(oneshot::Sender<Paths>),
    Save(oneshot::Sender<NewPath>),
}

pub struct Browse {
    ask: Ask,
    answer: Option<Answer>,
    dev: Arc<Device>,
    /// The folder shown (an app path) and what's in it, as shown.
    dir: String,
    entries: Vec<Entry>,
    error: Option<String>,
    /// Counts the listings asked for, so only the last one asked is shown.
    asked: u64,
    picked: BTreeSet<usize>,
    /// Where a Shift-click's range starts.
    anchor: Option<usize>,
    places: Vec<(String, String)>,
    path_field: Entity<TextField>,
    name_field: Option<Entity<TextField>>,
    /// A new folder's name being typed, over the list.
    new_folder: Option<(Entity<TextField>, Subscription)>,
    /// A folder just made, picked once the listing has it.
    pick_next: Option<String>,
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
                FieldEvent::Submit(p) => this.typed_path(p.trim().to_string(), cx),
                FieldEvent::Cancel => this.finish(None, cx),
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
                FieldEvent::Changed(_) => {}
            }));
        }
        let mut b = Browse {
            ask,
            answer: Some(answer),
            dev,
            dir: String::new(),
            entries: vec![],
            error: None,
            asked: 0,
            picked: BTreeSet::new(),
            anchor: None,
            places,
            path_field,
            name_field,
            new_folder: None,
            pick_next: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            focus_first: true,
            _subs: subs,
        };
        b.open(start, cx);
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
        if picked.is_some() {
            if let Ok(mut d) = LAST_DIR.lock() {
                *d = Some(self.dir.clone());
            }
        }
        self.answer(picked);
        let me = cx.entity_id();
        if showing(cx).is_some_and(|b| b.entity_id() == me) {
            cx.set_global(Showing(None));
        }
        cx.refresh_windows();
    }

    /// Lists the folder `dir`.
    fn open(&mut self, dir: String, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        self.dir = dir.clone();
        self.picked.clear();
        self.anchor = None;
        self.new_folder = None;
        let shown = platform::shown(&dir);
        self.path_field.update(cx, |f, cx| f.set_text(&shown, cx));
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
                        this.entries = shown_entries(es);
                        this.error = None;
                        // A folder just made: picked, so the button takes it (or goes in).
                        if let Some(p) = this.pick_next.take() {
                            if let Some(i) = this.entries.iter().position(|e| e.path == p) {
                                this.picked = BTreeSet::from([i]);
                                this.anchor = Some(i);
                                this.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center);
                                cx.notify();
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.error = Some(e);
                    }
                }
                this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// New folder: a name to type over the list, "New folder" picked to be typed over.
    fn start_new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = "New folder";
        let field = cx.new(|cx| {
            let mut f = TextField::new(name, 0..name.len(), cx);
            f.set_hint("The new folder's name");
            f
        });
        let sub = cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(n) => this.make_folder(n.trim().to_string(), cx),
            FieldEvent::Cancel => {
                this.new_folder = None;
                this.focus_first = true;
                cx.notify();
            }
            FieldEvent::Changed(_) => {}
        });
        window.focus(&field.focus_handle(cx));
        self.new_folder = Some((field, sub));
        cx.notify();
    }

    /// Makes folder `name` in the folder shown, and picks it.
    fn make_folder(&mut self, name: String, cx: &mut Context<Self>) {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            self.error = Some("Give the folder a name, without “/”.".into());
            cx.notify();
            return;
        }
        let path = device::join(&self.dir, &name);
        if platform::native(&path).exists() {
            self.error = Some(format!("“{name}” is here already."));
            cx.notify();
            return;
        }
        match self.dev.mkdir(&path) {
            Ok(()) => {
                self.new_folder = None;
                self.error = None;
                self.focus_first = true;
                self.pick_next = Some(path);
                let dir = self.dir.clone();
                self.open(dir, cx);
            }
            Err(e) => {
                self.error = Some(format!("Couldn't make “{name}”: {e}"));
                cx.notify();
            }
        }
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if self.dir != "/" {
            let up = device::dirname(&self.dir);
            self.open(if up.is_empty() { "/".into() } else { up }, cx);
        }
    }

    /// A path typed: a folder is shown, a file is picked (or named, saving).
    fn typed_path(&mut self, p: String, cx: &mut Context<Self>) {
        if p.is_empty() {
            return;
        }
        let native = PathBuf::from(&p);
        let app = if native.is_absolute() {
            platform::app_path(&native)
        } else {
            p.clone()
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
            self.picked = (from.min(i)..=from.max(i)).collect();
        } else if self.ask.multiple && m.secondary() {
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
            .filter_map(|&i| self.entries.get(i).cloned())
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

    fn keys(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A field being typed in has these keys itself (Enter and Esc come as its events).
        let typing = self.path_field.read(cx).focused(window)
            || self
                .new_folder
                .as_ref()
                .is_some_and(|(f, _)| f.read(cx).focused(window))
            || self
                .name_field
                .as_ref()
                .is_some_and(|f| f.read(cx).focused(window));
        if typing {
            return;
        }
        let m = &ev.keystroke.modifiers;
        if ev.keystroke.key == "n" && m.secondary() && m.shift && self.dir != "/" {
            self.start_new_folder(window, cx);
            cx.stop_propagation();
            return;
        }
        match ev.keystroke.key.as_str() {
            "escape" => self.finish(None, cx),
            "enter" => self.confirm(cx),
            "backspace" => self.up(cx),
            "up" | "down" if !self.entries.is_empty() => {
                let last = self.entries.len() - 1;
                let at = self.picked.iter().next().copied();
                let i = match (ev.keystroke.key.as_str(), at) {
                    ("up", Some(i)) => i.saturating_sub(1),
                    ("down", Some(i)) => (i + 1).min(last),
                    ("up", None) => last,
                    _ => 0,
                };
                self.picked = BTreeSet::from([i]);
                self.anchor = Some(i);
                self.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center);
                if let (Some(f), Some(e)) = (&self.name_field, self.entries.get(i)) {
                    if !e.dir {
                        let name = e.name.clone();
                        f.update(cx, |f, cx| f.set_text(&name, cx));
                    }
                }
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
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

    fn places_list(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(150.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_0p5()
            .children(self.places.iter().enumerate().map(|(n, (label, path))| {
                let on = *path == self.dir;
                let p = path.clone();
                div()
                    .id(("browse-place", n))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(crate::theme::size::CTL_SM))
                    .rounded(crate::theme::size::r6())
                    .when(on, |d| d.bg(t.selected))
                    .hover(|s| s.bg(t.hover_strong))
                    .child(icon(
                        if p == "/" { Icon::Drive } else { Icon::Folder },
                        t.muted,
                    ))
                    .child(div().truncate().child(label.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.open(p.clone(), cx)))
            }))
    }

    fn rows(&self, t: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(e) = &self.error {
            if self.entries.is_empty() {
                return div()
                    .p_3()
                    .text_color(t.danger)
                    .child(e.clone())
                    .into_any_element();
            }
        }
        if self.entries.is_empty() {
            return div()
                .p_3()
                .text_color(t.subtle)
                .child("Empty")
                .into_any_element();
        }
        uniform_list(
            "browse-rows",
            self.entries.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let t = theme(cx);
                range
                    .filter_map(|i| this.entries.get(i).map(|e| (i, e.clone())))
                    .map(|(i, e)| {
                        let on = this.picked.contains(&i);
                        // A file that can't be picked here (picking folders) is shown dimmed.
                        let dim = !e.dir && !this.ask.files;
                        div()
                            .id(("browse-row", i))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .h(px(crate::theme::size::CTL_SM))
                            .rounded(crate::theme::size::r6())
                            .when(on, |d| d.bg(t.selected))
                            .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                            .when(dim, |d| d.text_color(t.disabled))
                            .child(icon(
                                if e.dir { Icon::Folder } else { Icon::File },
                                if dim { t.disabled } else { t.muted },
                            ))
                            .child(div().flex_1().min_w_0().truncate().child(e.name.clone()))
                            .child(div().flex_none().text_xs().text_color(t.subtle).child(
                                if e.dir {
                                    String::new()
                                } else {
                                    crate::folder::human_size(e.size)
                                },
                            ))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(120.))
                                    .text_xs()
                                    .text_color(t.subtle)
                                    .child(crate::folder::date(e.mtime)),
                            )
                            .when(!dim, |d| {
                                d.on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                    this.row_click(i, ev, cx)
                                }))
                            })
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full()
        .into_any_element()
    }
}

impl Render for Browse {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if std::mem::take(&mut self.focus_first) {
            match &self.name_field {
                Some(f) => window.focus(&f.focus_handle(cx)),
                None => window.focus(&self.focus),
            }
        }
        let what = match (self.ask.files, self.ask.dirs, self.ask.multiple) {
            _ if self.name_field.is_some() => "Where to save it",
            (true, false, false) => "Pick a file",
            (true, false, true) => "Pick files (Ctrl or Shift for more)",
            (false, true, false) => "Pick a folder, or go into it and press the button",
            (false, true, true) => "Pick folders",
            _ => "Pick files or folders",
        };
        let note = self.error.clone().filter(|_| !self.entries.is_empty());
        let words = self.button_words();
        div()
            .id("browse")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::keys))
            .w(px(760.))
            .h(px(520.))
            .max_w_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .bg(t.overlay)
            .text_color(t.text)
            .rounded(crate::theme::size::r12())
            .shadow(t.dialog())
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
                    .child(div().text_xs().text_color(t.muted).child(what)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(icon_button(
                        "browse-up",
                        Icon::Up,
                        "The folder it's in (Backspace)",
                        self.dir != "/",
                        t,
                        cx.listener(|this, _, _, cx| this.up(cx)),
                    ))
                    .child(div().flex_1().min_w_0().child(self.path_field.clone()))
                    .child(icon_button(
                        "browse-new-folder",
                        Icon::FolderPlus,
                        "New folder (⇧⌘N)",
                        self.dir != "/",
                        t,
                        cx.listener(|this, _, window, cx| this.start_new_folder(window, cx)),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .child(self.places_list(t, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .rounded(crate::theme::size::r8())
                            .border_1()
                            .border_color(t.line)
                            .bg(t.bg)
                            .p_1()
                            .flex()
                            .flex_col()
                            .children(self.new_folder.as_ref().map(|(f, _)| {
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .px_2()
                                    .py_0p5()
                                    .child(icon(Icon::FolderPlus, t.accent))
                                    .child(div().flex_1().min_w_0().child(f.clone()))
                            }))
                            .child(div().flex_1().min_h_0().child(self.rows(t, cx))),
                    ),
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
                            .text_color(t.danger)
                            .children(note),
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
    }
}

impl Drop for Browse {
    /// Gone without an answer (the window closed): the caller hears it was cancelled.
    fn drop(&mut self) {
        self.answer(None);
    }
}

/// A folder's items as the dialog lists them: no hidden ones, folders first, then by name. Files
/// stay when only folders are picked, shown dimmed, so the folder is known by them.
fn shown_entries(mut es: Vec<Entry>) -> Vec<Entry> {
    es.retain(|e| !e.is_hidden());
    es.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| ferry_core::device::name_order(&a.name, &b.name))
    });
    es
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
    if let [e] = chosen {
        if e.dir && !dirs {
            return Pick::Open(e.path.clone());
        }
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

    fn e(name: &str, dir: bool) -> Entry {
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
    fn folders_come_first_and_hidden_ones_go() {
        let got = shown_entries(vec![e("b.txt", false), e(".git", true), e("A", true)]);
        let names: Vec<_> = got.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["A", "b.txt"]);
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
}
