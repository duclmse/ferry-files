//! The window's one view: places on the left, a folder's files on the right, with back, forward,
//! up and refresh above them.

use crate::folder::{self, Entry, Sort, SortKey};
use crate::icons::Icon;
use crate::places::{self, Place};
use crate::theme::Theme;
use ferry_core::device::{dirname, Device};
use ferry_core::platform;
use ferry_core::state::AppState;
use gpui::{
    actions, div, prelude::*, px, svg, uniform_list, AnyView, App, ClickEvent, Context,
    FocusHandle, KeyBinding, MouseButton, ScrollStrategy, SharedString, Subscription,
    UniformListScrollHandle, Window,
};
use std::sync::Arc;

actions!(
    browser,
    [Back, Forward, Up, Refresh, Open, SelectNext, SelectPrev]
);

const CONTEXT: &str = "Browser";
const ROW_H: f32 = 24.0;
/// The widths of the kind, date and size columns; the name takes the rest.
const KIND_W: f32 = 110.0;
const DATE_W: f32 = 150.0;
const SIZE_W: f32 = 90.0;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-left", Back, Some(CONTEXT)),
        KeyBinding::new("secondary-[", Back, Some(CONTEXT)),
        KeyBinding::new("alt-right", Forward, Some(CONTEXT)),
        KeyBinding::new("secondary-]", Forward, Some(CONTEXT)),
        KeyBinding::new("alt-up", Up, Some(CONTEXT)),
        KeyBinding::new("backspace", Up, Some(CONTEXT)),
        KeyBinding::new("f5", Refresh, Some(CONTEXT)),
        KeyBinding::new("secondary-r", Refresh, Some(CONTEXT)),
        KeyBinding::new("enter", Open, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("up", SelectPrev, Some(CONTEXT)),
    ]);
}

pub struct Browser {
    /// The computer's files (`AppState::mac`); phones and servers aren't connected yet.
    dev: Arc<Device>,
    /// The folder shown, as an app path.
    path: String,
    back: Vec<String>,
    forward: Vec<String>,
    entries: Vec<Entry>,
    sort: Sort,
    selected: Option<usize>,
    error: Option<String>,
    loading: bool,
    /// Counts the folders asked for, so a slow folder's files don't replace a later one's.
    asked: u64,
    places: Vec<Place>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    theme: Theme,
    _appearance: Subscription,
}

impl Browser {
    pub fn new(state: &AppState, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let places = places::list();
        let start = places
            .first()
            .map(|p| p.path.clone())
            .unwrap_or_else(|| "/".into());
        let focus = cx.focus_handle();
        window.focus(&focus);
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.theme = Theme::for_appearance(window.appearance());
            cx.notify();
        });
        let mut this = Browser {
            dev: state.mac.clone(),
            path: start,
            back: Vec::new(),
            forward: Vec::new(),
            entries: Vec::new(),
            sort: Sort::default(),
            selected: None,
            error: None,
            loading: false,
            asked: 0,
            places,
            scroll: UniformListScrollHandle::new(),
            focus,
            theme: Theme::for_appearance(window.appearance()),
            _appearance: appearance,
        };
        this.load(cx);
        this
    }

    /// Reads the folder shown, away from the UI thread.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        let (dev, path) = (self.dev.clone(), self.path.clone());
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { folder::read(&dev, &path) })
                .await;
            this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.loading = false;
                match read {
                    Ok(mut entries) => {
                        folder::sort(&mut entries, this.sort);
                        this.entries = entries;
                        this.error = None;
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.error = Some(e);
                    }
                }
                this.selected = None;
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            })
        })
        .detach();
    }

    fn go(&mut self, path: String, cx: &mut Context<Self>) {
        if path == self.path {
            return;
        }
        self.back.push(std::mem::replace(&mut self.path, path));
        self.forward.clear();
        self.load(cx);
    }

    fn back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.back.pop() {
            self.forward.push(std::mem::replace(&mut self.path, p));
            self.load(cx);
        }
    }

    fn forward(&mut self, _: &Forward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.forward.pop() {
            self.back.push(std::mem::replace(&mut self.path, p));
            self.load(cx);
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.path != "/" {
            self.go(dirname(&self.path), cx);
        }
    }

    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.load(cx);
    }

    /// Opens the selected file: a folder here, anything else in its own app.
    fn open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.selected {
            self.open_entry(ix, cx);
        }
    }

    fn open_entry(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(e) = self.entries.get(ix) else {
            return;
        };
        if e.dir {
            let p = e.path.clone();
            self.go(p, cx);
        } else {
            // As the Tauri app opens it (ferry-core's `platform::open`).
            if let Err(why) = platform::open(&platform::native(&e.path)) {
                self.error = Some(why);
                cx.notify();
            }
        }
    }

    /// Selects the file at `ix`, scrolled into view (if it isn't) at the side `side` says.
    fn select(&mut self, ix: usize, side: ScrollStrategy, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let ix = ix.min(self.entries.len() - 1);
        self.selected = Some(ix);
        self.scroll.scroll_to_item(ix, side);
        cx.notify();
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.select(
            self.selected.map_or(0, |i| i + 1),
            ScrollStrategy::Bottom,
            cx,
        );
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.select(
            self.selected.map_or(0, |i| i.saturating_sub(1)),
            ScrollStrategy::Top,
            cx,
        );
    }

    fn sort_by(&mut self, key: SortKey, cx: &mut Context<Self>) {
        let chosen = self.selected.map(|i| self.entries[i].path.clone());
        self.sort = self.sort.clicked(key);
        folder::sort(&mut self.entries, self.sort);
        // The same file stays selected wherever it's moved to.
        self.selected = chosen.and_then(|p| self.entries.iter().position(|e| e.path == p));
        if let Some(ix) = self.selected {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let has_parent = self.path != "/";
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(36.))
            .border_b_1()
            .border_color(t.line)
            .child(tool_button(
                "back",
                Icon::Back,
                "Back",
                !self.back.is_empty(),
                t,
                cx.listener(|this, _: &ClickEvent, w, cx| this.back(&Back, w, cx)),
            ))
            .child(tool_button(
                "forward",
                Icon::Forward,
                "Forward",
                !self.forward.is_empty(),
                t,
                cx.listener(|this, _: &ClickEvent, w, cx| this.forward(&Forward, w, cx)),
            ))
            .child(tool_button(
                "up",
                Icon::Up,
                "Up to the folder holding this one",
                has_parent,
                t,
                cx.listener(|this, _: &ClickEvent, w, cx| this.up(&Up, w, cx)),
            ))
            .child(tool_button(
                "refresh",
                Icon::Refresh,
                "Refresh",
                true,
                t,
                cx.listener(|this, _: &ClickEvent, w, cx| this.refresh(&Refresh, w, cx)),
            ))
            .child(
                div()
                    .flex_1()
                    .ml_2()
                    .truncate()
                    .text_color(t.muted)
                    .child(shown_path(&self.path)),
            )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .id("places")
            .flex()
            .flex_col()
            .w(px(180.))
            .h_full()
            .py_2()
            .bg(t.side)
            .border_r_1()
            .border_color(t.line)
            .overflow_y_scroll()
            .children(self.places.iter().enumerate().map(|(ix, place)| {
                let here = place.path == self.path;
                let path = place.path.clone();
                let drive = place.drive;
                div()
                    .id(("place", ix))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .mx_1()
                    .px_2()
                    .h(px(26.))
                    .rounded_md()
                    .when(here, |d| d.bg(t.selected))
                    .when(!here, |d| d.hover(|s| s.bg(t.hover)))
                    .child(icon(
                        if drive { Icon::Drive } else { Icon::Folder },
                        t.muted,
                    ))
                    .child(div().truncate().child(place.name.clone()))
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.go(path.clone(), cx)),
                    )
            }))
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let column = |key: SortKey, label: &'static str, cx: &mut Context<Self>| {
            let arrow = match (self.sort.key == key, self.sort.down) {
                (false, _) => "",
                (true, false) => " ▲",
                (true, true) => " ▼",
            };
            div()
                .id(label)
                .px_2()
                .truncate()
                .hover(|s| s.text_color(t.text))
                .child(format!("{label}{arrow}"))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.sort_by(key, cx)))
        };
        div()
            .flex()
            .flex_row()
            .h(px(ROW_H + 2.))
            .items_center()
            .text_color(t.muted)
            .border_b_1()
            .border_color(t.line)
            .child(column(SortKey::Name, "Name", cx).flex_1().pl(px(32.)))
            .child(column(SortKey::Kind, "Kind", cx).w(px(KIND_W)))
            .child(column(SortKey::Date, "Modified", cx).w(px(DATE_W)))
            .child(column(SortKey::Size, "Size", cx).w(px(SIZE_W)))
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        if let Some(e) = &self.error {
            return note(e.clone(), t.danger).into_any_element();
        }
        if self.entries.is_empty() {
            let words = if self.loading {
                "Reading the folder…"
            } else {
                "This folder is empty."
            };
            return note(words.into(), t.muted).into_any_element();
        }
        uniform_list(
            "files",
            self.entries.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                let t = this.theme;
                range
                    .map(|ix| {
                        let e = &this.entries[ix];
                        let chosen = this.selected == Some(ix);
                        div()
                            .id(ix)
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .h(px(ROW_H))
                            .when(chosen, |d| d.bg(t.selected))
                            .when(!chosen && ix % 2 == 1, |d| d.bg(t.stripe))
                            .when(!chosen, |d| d.hover(|s| s.bg(t.hover)))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .flex_1()
                                    .min_w_0()
                                    .px_2()
                                    .child(icon(
                                        if e.dir { Icon::Folder } else { Icon::File },
                                        if e.dir { t.accent } else { t.muted },
                                    ))
                                    .child(div().truncate().child(e.name.clone())),
                            )
                            .child(cell(folder::kind(e), KIND_W, t))
                            .child(cell(folder::date(e.mtime), DATE_W, t))
                            .child(cell(
                                if e.dir {
                                    String::new()
                                } else {
                                    folder::human_size(e.size)
                                },
                                SIZE_W,
                                t,
                            ))
                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                this.selected = Some(ix);
                                cx.notify();
                                if ev.click_count() >= 2 {
                                    this.open_entry(ix, cx);
                                }
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .flex_1()
        .into_any_element()
    }

    fn status(&self) -> impl IntoElement {
        let t = self.theme;
        let n = self.entries.len();
        let words = match n {
            1 => "1 item".to_string(),
            n => format!("{n} items"),
        };
        div()
            .px_3()
            .h(px(24.))
            .flex()
            .items_center()
            .text_xs()
            .text_color(t.muted)
            .border_t_1()
            .border_color(t.line)
            .child(words)
    }
}

impl Render for Browser {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::forward))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            // The mouse's back and forward buttons.
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _, w, cx| this.back(&Back, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|this, _, w, cx| this.forward(&Forward, w, cx)),
            )
            .size_full()
            .flex()
            .flex_row()
            .bg(t.bg)
            .text_color(t.text)
            .text_sm()
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.toolbar(cx))
                    .child(self.header(cx))
                    .child(self.list(cx))
                    .child(self.status()),
            )
    }
}

/// The folder as the computer writes it ("C:\Users" on Windows); "/" there holds the drives.
fn shown_path(path: &str) -> String {
    if cfg!(windows) && path == "/" {
        return platform::COMPUTER.into();
    }
    platform::native(path).display().to_string()
}

fn icon(i: Icon, color: gpui::Rgba) -> impl IntoElement {
    svg()
        .path(i.path())
        .size(px(16.))
        .flex_none()
        .text_color(color)
}

fn cell(text: String, w: f32, t: Theme) -> impl IntoElement {
    div()
        .w(px(w))
        .flex_none()
        .px_2()
        .truncate()
        .text_color(t.muted)
        .child(text)
}

fn note(text: String, color: gpui::Rgba) -> impl IntoElement {
    div().flex_1().p_4().text_color(color).child(text)
}

/// A toolbar button: an icon, with what it does shown when the pointer rests on it.
fn tool_button(
    id: &'static str,
    i: Icon,
    label: &'static str,
    enabled: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded_md()
        .child(icon(i, if enabled { t.text } else { t.line }))
        .tooltip(move |_, cx| Tip::view(label, t, cx))
        .when(enabled, |d| d.hover(|s| s.bg(t.hover)).on_click(on_click))
}

struct Tip {
    text: SharedString,
    theme: Theme,
}

impl Tip {
    fn view(text: &'static str, theme: Theme, cx: &mut App) -> AnyView {
        cx.new(|_| Tip {
            text: text.into(),
            theme,
        })
        .into()
    }
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .text_xs()
            .bg(t.side)
            .text_color(t.text)
            .border_1()
            .border_color(t.line)
            .child(self.text.clone())
    }
}
