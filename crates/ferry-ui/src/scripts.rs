//! Run script: the Lua scripts in the scripts folder and the places added, each with Run and Try
//! (which changes nothing and says what it would do). A script run goes in a sheet at the bottom of
//! the pane (`run`).

pub mod run;

use crate::icons::Icon;
use crate::scripts::run::RunOn;
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button};
use ferry_core::scripts::{self, ScriptInfo};
use gpui::{Context, Entity, EventEmitter, Subscription, Window, div, prelude::*, px};

/// The scripts found last (the scripts folder and the places added), for the menus and the
/// Developer view; found again in the background each time one of them is shown.
#[derive(Default)]
pub struct Found(pub Vec<ScriptInfo>);

impl gpui::Global for Found {}

/// The scripts found last.
pub fn found(cx: &gpui::App) -> &[ScriptInfo] {
    cx.try_global::<Found>().map_or(&[], |f| &f.0)
}

/// Finds the scripts again, away from the UI thread; what's shown of them is drawn again if
/// they changed.
pub fn find_again(cx: &mut gpui::App) {
    let p = crate::settings::prefs_ref(cx);
    let (places, folder) = (p.script_places.clone(), p.script_folder.clone());
    crate::rules::places_changed(places.clone(), folder.clone(), cx);
    cx.spawn(async move |cx| {
        let list = cx
            .background_executor()
            .spawn(async move { scripts::list(&places, Some(&folder)).unwrap_or_default() })
            .await;
        cx.update(|cx| {
            let same = found(cx).len() == list.len()
                && found(cx)
                    .iter()
                    .zip(&list)
                    .all(|(a, b)| a.path == b.path && a.name == b.name);
            if !same {
                cx.set_global(Found(list));
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

pub enum ScriptsEvent {
    Close,
    /// Open this file of the computer's in the editor (a script, the guide).
    Edit(String),
    /// The places scripts are taken from, besides the scripts folder, changed.
    Places(Vec<String>),
    /// Run (with `trial`, only try) the script at `path` on what the panel was opened on.
    Run {
        path: String,
        trial: bool,
        on: RunOn,
    },
}

/// What the scripts are run on, and the device's name, for the heading.
struct Target {
    on: RunOn,
    label: String,
}

pub struct ScriptsView {
    target: Target,
    places: Vec<String>,
    /// The scripts folder (an app path; empty: the app's own).
    folder: String,
    found: Option<Result<Vec<ScriptInfo>, String>>,
    name: Entity<TextField>,
    note: Option<(String, bool)>,
    /// Hands the note to the window's notifications as it's drawn (`told.rs`).
    teller: crate::told::Teller,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ScriptsEvent> for ScriptsView {}

impl ScriptsView {
    pub fn new(on: RunOn, cx: &mut Context<Self>) -> Self {
        let p = crate::settings::prefs(cx);
        let (places, folder) = (p.script_places, p.script_folder);
        let name = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("New script's name");
            f
        });
        let sub = cx.subscribe(&name, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Submit(_) = ev {
                this.new_script(cx)
            }
        });
        let label = on.on.dev.label();
        let mut this = ScriptsView {
            target: Target { on, label },
            places,
            folder,
            found: None,
            name,
            note: None,
            teller: Default::default(),
            _subs: vec![sub],
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (places, folder) = (self.places.clone(), self.folder.clone());
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { scripts::list(&places, Some(&folder)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(list) = &found {
                    cx.set_global(Found(list.clone()));
                }
                this.found = Some(found);
                cx.notify();
            });
        })
        .detach();
    }

    fn new_script(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().to_string();
        match scripts::new_script(&name, Some(&self.folder)) {
            Ok(path) => {
                self.name.update(cx, |f, cx| f.set_text("", cx));
                self.load(cx);
                cx.emit(ScriptsEvent::Edit(path));
            }
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
            }
        }
    }

    fn guide(&mut self, cx: &mut Context<Self>) {
        match scripts::guide() {
            Ok(path) => cx.emit(ScriptsEvent::Edit(path)),
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
            }
        }
    }

    /// Takes scripts from the folder shown in the pane too.
    fn add_place(&mut self, cx: &mut Context<Self>) {
        if self.target.on.src != "pc" {
            self.note = Some((
                "Scripts are taken from folders on this computer: open one in the pane first."
                    .into(),
                true,
            ));
            cx.notify();
            return;
        }
        if !self.places.contains(&self.target.on.on.dir) {
            self.places.push(self.target.on.on.dir.clone());
            cx.emit(ScriptsEvent::Places(self.places.clone()));
            self.load(cx);
        }
    }

    fn remove_place(&mut self, p: &str, cx: &mut Context<Self>) {
        self.places.retain(|x| x != p);
        cx.emit(ScriptsEvent::Places(self.places.clone()));
        self.load(cx);
    }

    /// Runs (with `trial`, tries) script `s`: in the pane's sheet for it, the panel closing.
    fn run(&mut self, s: ScriptInfo, trial: bool, cx: &mut Context<Self>) {
        cx.emit(ScriptsEvent::Run {
            path: s.path,
            trial,
            on: self.target.on.clone(),
        });
    }

    fn list(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let found = match &self.found {
            None => {
                return div()
                    .text_color(t.muted)
                    .child("Looking for scripts…")
                    .into_any_element();
            }
            Some(Err(e)) => {
                return div()
                    .text_color(t.danger)
                    .child(e.clone())
                    .into_any_element();
            }
            Some(Ok(v)) => v.clone(),
        };
        let what = &self.target.on.on;
        let n = what.items.len();
        let on = if let Some(s) = &what.searched {
            format!(
                "Runs on {n} result{} of “{}” ({}).",
                if n == 1 { "" } else { "s" },
                s.text,
                self.target.label
            )
        } else if n == 0 {
            format!(
                "Runs on {} ({}); no items picked.",
                what.dir, self.target.label
            )
        } else {
            format!(
                "Runs on the {n} item{} picked in {} ({}).",
                if n == 1 { "" } else { "s" },
                what.dir,
                self.target.label
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_color(t.muted).child(on))
            .when(found.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(t.muted)
                        .child("No scripts yet: make one below."),
                )
            })
            .children(found.into_iter().enumerate().map(|(i, s)| {
                let (s1, s2, s3) = (s.clone(), s.clone(), s.path.clone());
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .px_1()
                    .border_b_1()
                    .border_color(t.line)
                    .hover(|s| s.bg(t.hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(s.full_name())
                            .child(div().text_xs().text_color(t.muted).truncate().child(
                                if s.about.is_empty() {
                                    s.path.clone()
                                } else {
                                    s.about.clone()
                                },
                            )),
                    )
                    .child(icon_button(
                        ("script-edit", i),
                        Icon::Edit,
                        "Edit the script",
                        true,
                        t,
                        cx.listener(move |_, _, _, cx| cx.emit(ScriptsEvent::Edit(s3.clone()))),
                    ))
                    .child(icon_button(
                        ("script-try", i),
                        Icon::Eye,
                        "Try it: show what it would do, changing nothing",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.run(s1.clone(), true, cx)),
                    ))
                    .child(icon_button(
                        ("script-run", i),
                        Icon::Play,
                        "Run",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.run(s2.clone(), false, cx)),
                    ))
            }))
            .into_any_element()
    }
}

impl Render for ScriptsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, place) = (cx.entity_id(), "Scripts".to_string());
        self.teller.hand_on(id, &mut self.note, &place, cx);
        let t = theme(cx);
        let body: gpui::AnyElement = div()
            .id("scripts-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .wheel_on_axis()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.list(cx))
            .child(div().pt_2().child("New script"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().flex().flex_col().child(self.name.clone()))
                    .child(icon_button(
                        "script-new",
                        Icon::Plus,
                        "New script",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.new_script(cx)),
                    )),
            )
            .child(div().pt_2().child("Also take scripts from"))
            .children(self.places.iter().enumerate().map(|(i, p)| {
                let gone = p.clone();
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().truncate().child(p.clone()))
                    .child(icon_button(
                        ("place-remove", i),
                        Icon::Close,
                        "Don't take scripts from here",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.remove_place(&gone, cx)),
                    ))
            }))
            .child(div().flex().flex_row().gap_2().child(icon_button(
                "place-add",
                Icon::FolderPlus,
                "Add the pane's folder",
                true,
                t,
                cx.listener(|this, _, _, cx| this.add_place(cx)),
            )))
            .scrollbars()
            .into_any_element();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::FileText, t.muted))
                    .child(div().text_base().child("Run script"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child("Lua scripts; each change is checked and backed up."),
                    )
                    .child(div().flex_1())
                    .child(icon_button(
                        "scripts-guide",
                        Icon::FileText,
                        "Scripting guide",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.guide(cx)),
                    ))
                    .child(icon_button(
                        "scripts-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(ScriptsEvent::Close)),
                    )),
            )
            .child(div().flex_1().min_h_0().p_4().flex().flex_col().child(body))
    }
}
