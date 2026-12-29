//! Notifications: the one panel at the window's bottom right with the work going on and, under
//! it, what was said so far, newest first. It shows itself for a moment when something is said,
//! stays while work goes on, and stays open when the status bar's device is clicked.

use crate::icons::Icon;
use crate::pane::{Again, Named, Pane, Said};
use crate::scrollbar::WheelOnAxis;
use crate::scrollbar::div_with;
use crate::settings::prefs;
use crate::theme::{Theme, theme};
use crate::widgets::{icon_button, word_button};
use gpui::{
    AnyElement, App, Context, DragMoveEvent, ElementId, EntityId, EventEmitter, ScrollHandle,
    SharedString, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use std::collections::VecDeque;
use std::time::Duration;

/// How long the panel shows itself for something said.
const PEEK: Duration = Duration::from_secs(10);

/// The notifications kept in the list, the oldest going first.
const KEPT: usize = 200;

/// The panel's size until it's dragged (its height then is what it holds, up to this), the least
/// it can be, and how far it is from the window's right and bottom edges.
const SIZE: (f32, f32) = (380., 360.);
const LEAST: (f32, f32) = (280., 120.);
const OFF: (f32, f32) = (12., 36.);

/// Its size's keys in `Prefs::sizes`, once dragged.
const WIDTH: &str = "notes-width";
const HEIGHT: &str = "notes-height";

/// The panel's edge being dragged: whether it changes the width and the height.
#[derive(Clone, Copy)]
struct NotesEdge {
    wide: bool,
    tall: bool,
}

/// A size dragged to, or kept from a larger window: at least `least`, but never past `room`.
fn fit(v: f32, least: f32, room: f32) -> f32 {
    v.max(least).min(room)
}

/// The room the panel has in the window.
fn room(window: &Window) -> (f32, f32) {
    let v = window.viewport_size();
    (
        (f32::from(v.width) - 2. * OFF.0).max(0.),
        (f32::from(v.height) - OFF.1 - OFF.0).max(0.),
    )
}

/// Whether the panel shows, and why.
#[derive(Default)]
struct Showing {
    /// Opened by a click: it stays till it's closed.
    open: bool,
    /// Showing itself for the last thing said, by its number, so an earlier one's time running
    /// out doesn't take it away.
    peek: Option<u64>,
    said: u64,
    /// The pointer is on it: it stays till the pointer leaves, then goes if its time is up.
    over: bool,
    due: bool,
    /// Works going on, and whether the panel was closed on them.
    busy: usize,
    shut: bool,
}

impl Showing {
    fn visible(&self) -> bool {
        self.open || self.peek.is_some() || (self.busy > 0 && !self.shut)
    }

    /// Something was said; its number, for `time_up`.
    fn say(&mut self) -> u64 {
        self.said += 1;
        self.due = false;
        self.peek = Some(self.said);
        self.said
    }

    fn time_up(&mut self, n: u64) {
        if self.peek == Some(n) {
            if self.over {
                self.due = true;
            } else {
                self.peek = None;
            }
        }
    }

    fn point(&mut self, over: bool) {
        self.over = over;
        if !over && std::mem::take(&mut self.due) {
            self.peek = None;
        }
    }

    /// `n` works go on now: one more than before shows the panel again.
    fn busy(&mut self, n: usize) {
        if n > self.busy {
            self.shut = false;
        }
        self.busy = n;
    }

    fn close(&mut self) {
        *self = Showing {
            said: self.said,
            busy: self.busy,
            shut: true,
            ..Default::default()
        };
    }

    fn toggle(&mut self) {
        if self.visible() {
            self.close();
        } else {
            self.open = true;
        }
    }
}

/// A notification kept in the list: when (Unix seconds), what it said, where it was, and the
/// pane that said it, for its buttons.
struct Logged {
    at: i64,
    said: Said,
    place: String,
    pane: Option<WeakEntity<Pane>>,
}

/// A copy that stopped or failed is to run again, told about in its pane.
pub(super) struct RetryCopy(pub WeakEntity<Pane>, pub Again);

pub(super) struct Notes {
    showing: Showing,
    /// What was said, newest last.
    history: VecDeque<Logged>,
    /// Work going on that a view told of (`told.rs`): who, and its words.
    working: Vec<(EntityId, String)>,
    /// The window's own rows for work going on, put here each time it's drawn.
    live: Vec<AnyElement>,
    scroll: ScrollHandle,
    _told: Subscription,
}

impl EventEmitter<RetryCopy> for Notes {}

/// The folder a notification names was clicked: to be shown.
pub(super) struct GoTo(pub Named);

impl EventEmitter<GoTo> for Notes {}

impl Notes {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Notes {
            showing: Showing::default(),
            history: VecDeque::new(),
            working: vec![],
            live: vec![],
            scroll: ScrollHandle::new(),
            _told: cx.observe_global::<crate::told::Told>(|this, cx| this.take_told(cx)),
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.showing.toggle();
        cx.notify();
    }

    /// The window's rows for work going on, as it draws itself.
    pub fn set_live(&mut self, rows: Vec<AnyElement>) {
        self.showing.busy(rows.len() + self.working.len());
        self.live = rows;
    }

    /// Adds what was said to the list, and shows the panel for a moment.
    pub fn say(
        &mut self,
        said: Said,
        place: String,
        pane: Option<WeakEntity<Pane>>,
        cx: &mut Context<Self>,
    ) {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        // The newest is at the top: in view, unless the list is being read.
        if !self.showing.visible() {
            self.scroll.set_offset(Default::default());
        }
        self.history.push_back(Logged {
            at,
            said,
            place,
            pane,
        });
        while self.history.len() > KEPT {
            self.history.pop_front();
        }
        let n = self.showing.say();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PEEK).await;
            let _ = this.update(cx, |this, cx| {
                this.showing.time_up(n);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Takes what views told: work going on stays till the view's next note, the rest goes in
    /// the list.
    fn take_told(&mut self, cx: &mut Context<Self>) {
        // Taking them out tells this again: only take them when there are some.
        if cx
            .try_global::<crate::told::Told>()
            .is_none_or(|t| t.queue.is_empty())
        {
            return;
        }
        let queue = std::mem::take(&mut cx.global_mut::<crate::told::Told>().queue);
        for (from, note, place) in queue {
            self.working.retain(|w| w.0 != from);
            let Some(note) = note else {
                continue;
            };
            if crate::told::working(&note) {
                self.working.push((from, note.0));
            } else {
                self.say(Said::new(note.0, note.1), place, None, cx);
            }
        }
        cx.notify();
    }

    fn working_rows(&self, t: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.working
            .iter()
            .enumerate()
            .map(|(i, (from, words))| {
                let from = *from;
                row(t)
                    .id(("working", i))
                    .role(gpui::Role::Status)
                    .aria_label(words.clone())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .text_color(t.muted)
                    .child(div().flex_1().min_w_0().child(words.clone()))
                    .child(icon_button(
                        ("told-dismiss", i),
                        Icon::Close,
                        "Dismiss",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.working.retain(|w| w.0 != from);
                            cx.notify();
                        }),
                    ))
                    .into_any_element()
            })
            .collect()
    }

    /// The buttons of what was said: Retry for a copy, Save for what a search found while it's
    /// still the one shown.
    fn buttons(&self, at: usize, t: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        let Some(l) = self.history.get(at) else {
            return out;
        };
        let Some(pane) = l.pane.clone() else {
            return out;
        };
        if let Some(again) = l.said.again.clone() {
            let pane = pane.clone();
            out.push(
                div()
                    .id(("retry-tip", at))
                    .flex_none()
                    .tooltip(|_, cx| {
                        crate::widgets::Tip::view(
                            "Run it again: files already copied are counted as done".into(),
                            cx,
                        )
                    })
                    .child(word_button(
                        ("retry", at),
                        Some(Icon::Restore),
                        "Retry",
                        false,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            // Once: what comes of it is said anew.
                            if let Some(l) = this.history.get_mut(at) {
                                l.said.again = None;
                            }
                            cx.emit(RetryCopy(pane.clone(), again.clone()));
                            cx.notify();
                        }),
                    ))
                    .into_any_element(),
            );
        }
        #[cfg(feature = "fsd")]
        if let Some(p) = pane
            .upgrade()
            .filter(|p| p.read(cx).shows_search(l.said.found.as_deref()))
        {
            out.push(
                icon_button(
                    ("save-found", at),
                    Icon::Save,
                    "Save everything found as an Everything file list (.efu)…",
                    true,
                    t,
                    cx.listener(move |_, _, _, cx| p.update(cx, |p, cx| p.save_found(cx))),
                )
                .into_any_element(),
            );
        }
        out
    }

    /// What was said so far, newest first.
    fn said_rows(&self, t: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let me = cx.entity().downgrade();
        let go = move |to: &Named, _: &mut Window, cx: &mut App| {
            let _ = me.update(cx, |_, cx| cx.emit(GoTo(to.clone())));
        };
        (0..self.history.len())
            .rev()
            .map(|at| {
                let l = &self.history[at];
                let group = SharedString::from(format!("logged-{at}"));
                row(t)
                    .id(("logged", at))
                    .debug_selector(move || format!("logged-{at}"))
                    .role(if l.said.error {
                        gpui::Role::Alert
                    } else {
                        gpui::Role::Status
                    })
                    .aria_label(l.said.words.clone())
                    .group(group.clone())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(t.subtle)
                                    .child(crate::folder::date(l.at))
                                    .child(div().min_w_0().truncate().child(l.place.clone())),
                            )
                            .child(
                                div()
                                    .text_color(if l.said.error { t.danger } else { t.text })
                                    .child(naming(
                                        ("logged-words", at),
                                        l.said.words.clone(),
                                        l.said.to.as_ref(),
                                        t,
                                        go.clone(),
                                    )),
                            ),
                    )
                    .child(
                        stacked()
                            .children(self.buttons(at, t, cx))
                            // Shown on hovering the row.
                            .child(
                                div()
                                    .flex_none()
                                    .opacity(0.)
                                    .group_hover(group, |s| s.opacity(1.))
                                    .child(icon_button(
                                        ("logged-drop", at),
                                        Icon::Close,
                                        "Remove",
                                        true,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            this.history.remove(at);
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// An edge dragged to the pointer: the panel's bottom right corner stays where it is.
    fn dragged(
        &mut self,
        e: &DragMoveEvent<NotesEdge>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edge = *e.drag(cx);
        let (at, room) = (e.event.position, room(window));
        let mut p = prefs(cx);
        if edge.wide {
            let w = f32::from(e.bounds.right() - at.x);
            p.sizes.insert(WIDTH.into(), fit(w, LEAST.0, room.0));
        }
        if edge.tall {
            let h = f32::from(e.bounds.bottom() - at.y);
            p.sizes.insert(HEIGHT.into(), fit(h, LEAST.1, room.1));
        }
        cx.set_global(p);
        // Being sized, it's wanted: it doesn't go by itself.
        self.showing.open = true;
        cx.notify();
    }

    fn edge(id: &'static str, edge: NotesEdge) -> gpui::Stateful<gpui::Div> {
        crate::split::with_tip(div().id(id))
            .debug_selector(move || id.into())
            .absolute()
            .top_0()
            .left_0()
            // Its size is saved as any drag's is, when the button is let go (`app.rs`).
            .on_drag(edge, |_, _, _, cx| cx.new(|_| gpui::Empty))
            .on_click(move |ev, window, cx| {
                if ev.click_count() < 2 {
                    return;
                }
                let mut p = prefs(cx);
                if edge.wide {
                    p.sizes.remove(WIDTH);
                }
                if edge.tall {
                    p.sizes.remove(HEIGHT);
                }
                cx.set_global(p);
                window.dispatch_action(Box::new(crate::split::Remember), cx);
                window.refresh();
            })
    }
}

impl Render for Notes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = std::mem::take(&mut self.live);
        if !self.showing.visible() {
            return div().absolute().into_any_element();
        }
        let t = theme(cx);
        let room = room(window);
        let w = fit(crate::split::size(WIDTH, SIZE.0, cx), LEAST.0, room.0);
        let tall = crate::split::dragged(HEIGHT, cx);
        let h = fit(tall.unwrap_or(SIZE.1), LEAST.1, room.1);
        let working = self.working_rows(t, cx);
        let said = self.said_rows(t, cx);
        let none_said = said.is_empty();
        let none = none_said && live.is_empty() && working.is_empty();
        div()
            .id("notifications")
            .role(gpui::Role::Group)
            .aria_label("Notifications")
            .debug_selector(|| "notifications".into())
            .absolute()
            .right(px(OFF.0))
            .bottom(px(OFF.1))
            .w(px(w))
            .max_h(px(h))
            .when(tall.is_some(), |d| d.h(px(h)))
            .flex()
            .flex_col()
            .pl_3()
            .py_2()
            .rounded(crate::theme::size::r8())
            .border_1()
            .border_color(t.line)
            .bg(t.overlay)
            .shadow(t.floating())
            .text_sm()
            .occlude()
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.showing.point(*over);
                cx.notify();
            }))
            .on_drag_move(cx.listener(Self::dragged))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .pr_3()
                    .pb_1()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Notifications"),
                    )
                    .child(icon_button(
                        "history-clear",
                        Icon::Clear,
                        "Clear the list",
                        !none_said,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.history.clear();
                            cx.notify();
                        }),
                    ))
                    .child(icon_button(
                        "history-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.showing.close();
                            cx.notify();
                        }),
                    )),
            )
            .child(div_with(
                div()
                    .id("notification-rows")
                    .debug_selector(|| "notification-rows".into())
                    .min_h_0()
                    .when(tall.is_some(), |d| d.flex_1())
                    // The panel's margin is the rows' own: the scroll bar is drawn in it, beside
                    // them, rather than over their words and buttons.
                    .pr_3()
                    .overflow_y_scroll()
                    .wheel_on_axis()
                    // Not a column of flex items, which would be squeezed rather than scrolled.
                    .children(live)
                    .children(working)
                    .children(said)
                    .when(none, |d| {
                        d.child(
                            div()
                                .py_2()
                                .text_color(t.muted)
                                .child("No notifications yet."),
                        )
                    }),
                &self.scroll,
            ))
            .child(
                Self::edge(
                    "notes-top",
                    NotesEdge {
                        wide: false,
                        tall: true,
                    },
                )
                .right_0()
                .h(px(6.))
                .cursor_row_resize(),
            )
            .child(
                Self::edge(
                    "notes-left",
                    NotesEdge {
                        wide: true,
                        tall: false,
                    },
                )
                .bottom_0()
                .w(px(6.))
                .cursor_col_resize(),
            )
            // Over both edges' ends.
            .child(
                Self::edge(
                    "notes-corner",
                    NotesEdge {
                        wide: true,
                        tall: true,
                    },
                )
                .size(px(12.))
                .occlude()
                .cursor(gpui::CursorStyle::ResizeUpLeftDownRight),
            )
            .into_any_element()
    }
}

/// A row in the panel.
pub(super) fn row(t: Theme) -> gpui::Div {
    div()
        .w_full()
        .py_1p5()
        .border_t_1()
        .border_color(t.line)
        .hover(|s| s.bg(t.hover))
}

/// A row's buttons, one under another at its right.
pub(super) fn stacked() -> gpui::Div {
    div().flex_none().flex().flex_col().items_end().gap_1()
}

/// A notification's words, the folder `to` they name in the accent colour: a click on it goes
/// there.
pub(super) fn naming(
    id: impl Into<ElementId>,
    words: String,
    to: Option<&Named>,
    t: Theme,
    go: impl Fn(&Named, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let Some((to, at)) = to.and_then(|p| Some((p.clone(), p.within(&words)?))) else {
        return words.into_any_element();
    };
    let look = gpui::HighlightStyle {
        color: Some(t.accent.into()),
        ..Default::default()
    };
    let tip = at.clone();
    gpui::InteractiveText::new(
        id,
        gpui::StyledText::new(words).with_highlights([(at.clone(), look)]),
    )
    .on_click(vec![at], move |_, window, cx| go(&to, window, cx))
    .tooltip(move |i, _, cx| {
        tip.contains(&i)
            .then(|| crate::widgets::Tip::view("Go to this folder".into(), cx))
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, size};

    /// A click on the folder a notification names goes there; on its other words, nowhere.
    #[gpui::test]
    fn a_click_on_the_folder_goes_there(cx: &mut gpui::TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        struct Row(Rc<RefCell<Vec<String>>>);
        impl gpui::Render for Row {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                cx: &mut gpui::Context<Self>,
            ) -> impl gpui::IntoElement {
                use gpui::{ParentElement as _, Styled as _};
                let went = self.0.clone();
                let to = super::Named::new("pc", "/srv/a-folder-with-a-long-name");
                let words = format!("Copied 3 items to {}", to.words);
                let t = crate::theme::theme(cx);
                gpui::div().size_full().child(super::naming(
                    "w",
                    words,
                    Some(&to),
                    t,
                    move |to, _, _| went.borrow_mut().push(to.dir.clone()),
                ))
            }
        }
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
        });
        let went = Rc::new(RefCell::new(vec![]));
        let (_, cx) = cx.add_window_view(|_, _| Row(went.clone()));
        cx.run_until_parked();
        let mut click = |x: f32| {
            let at = gpui::point(gpui::px(x), gpui::px(8.));
            cx.simulate_click(at, Default::default());
            cx.run_until_parked();
        };
        click(10.);
        assert!(went.borrow().is_empty());
        click(260.);
        assert_eq!(*went.borrow(), ["/srv/a-folder-with-a-long-name"]);
    }

    #[test]
    fn it_shows_itself_for_the_last_thing_said() {
        let mut s = Showing::default();
        assert!(!s.visible());
        let a = s.say();
        let b = s.say();
        // The same words or not, the first one's time doesn't take the second away.
        s.time_up(a);
        assert!(s.visible());
        s.time_up(b);
        assert!(!s.visible());
        // Opened by hand, it stays.
        s.toggle();
        let c = s.say();
        s.time_up(c);
        assert!(s.visible());
        s.toggle();
        assert!(!s.visible());
    }

    #[test]
    fn it_stays_under_the_pointer() {
        let mut s = Showing::default();
        let a = s.say();
        s.point(true);
        s.time_up(a);
        assert!(s.visible());
        s.point(false);
        assert!(!s.visible());
        // Left before its time: it stays till then.
        let b = s.say();
        s.point(true);
        s.point(false);
        assert!(s.visible());
        s.time_up(b);
        assert!(!s.visible());
    }

    #[test]
    fn closed_on_work_it_comes_back_for_more() {
        let mut s = Showing::default();
        s.busy(1);
        assert!(s.visible());
        s.close();
        s.busy(1);
        assert!(!s.visible());
        s.busy(2);
        assert!(s.visible());
        s.busy(0);
        assert!(!s.visible());
        s.busy(1);
        assert!(s.visible());
    }

    #[test]
    fn its_size_stays_in_the_window() {
        assert_eq!(fit(50., 280., 900.), 280.);
        assert_eq!(fit(500., 280., 900.), 500.);
        assert_eq!(fit(2000., 280., 900.), 900.);
        // A window smaller than the least: all of the window, not past it.
        assert_eq!(fit(500., 280., 200.), 200.);
    }

    struct Host(Entity<Notes>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().relative().size_full().child(self.0.clone())
        }
    }

    fn host(cx: &mut TestAppContext) -> (Entity<Notes>, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
            cx.set_global(crate::told::Told::default());
        });
        let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(Notes::new)));
        let notes = host.read_with(cx, |h, _| h.0.clone());
        cx.simulate_resize(size(px(1000.), px(800.)));
        (notes, cx)
    }

    fn draw(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    }

    #[gpui::test]
    fn messages_go_in_the_one_list(cx: &mut TestAppContext) {
        let (notes, cx) = host(cx);
        let tell = |cx: &mut VisualTestContext, words: &str| {
            let id = notes.entity_id();
            cx.update(|_, cx| {
                cx.global_mut::<crate::told::Told>().queue.push((
                    id,
                    Some((words.into(), false)),
                    "Book".into(),
                ))
            });
            cx.run_until_parked();
        };
        let visible = |cx: &mut VisualTestContext| notes.read_with(cx, |n, _| n.showing.visible());
        // Work going on isn't kept; what's said after it takes its place.
        tell(cx, "Saving…");
        notes.read_with(cx, |n, _| {
            assert_eq!((n.working.len(), n.history.len()), (1, 0))
        });
        tell(cx, "Saved.");
        notes.read_with(cx, |n, _| {
            assert_eq!((n.working.len(), n.history.len()), (0, 1))
        });
        // The same words 6 s later are listed again, and get their own 10 s.
        cx.executor().advance_clock(Duration::from_secs(6));
        tell(cx, "Saved.");
        notes.read_with(cx, |n, _| assert_eq!(n.history.len(), 2));
        cx.executor().advance_clock(Duration::from_secs(6));
        cx.run_until_parked();
        assert!(visible(cx));
        cx.executor().advance_clock(Duration::from_secs(6));
        cx.run_until_parked();
        assert!(!visible(cx));
    }

    #[gpui::test]
    fn it_scrolls_and_is_dragged_to_another_size(cx: &mut TestAppContext) {
        let (notes, cx) = host(cx);
        notes.update(cx, |n, cx| {
            n.toggle(cx);
            n.say(Said::new("One".into(), false), "Mac".into(), None, cx);
        });
        draw(cx);
        // As tall as what it holds, then no taller than its first size, the rest scrolled to.
        let b = cx.debug_bounds("notifications").unwrap();
        assert_eq!(b.size.width, px(SIZE.0));
        assert!(b.size.height < px(150.), "{b:?}");
        assert!(cx.debug_bounds("notification-rows").unwrap().size.height > px(20.));
        notes.update(cx, |n, cx| {
            for i in 0..40 {
                n.say(Said::new(format!("{i}"), false), "Mac".into(), None, cx);
            }
        });
        draw(cx);
        let b = cx.debug_bounds("notifications").unwrap();
        assert_eq!(b.size.height, px(SIZE.1));
        let rows = cx.debug_bounds("notification-rows").unwrap();
        assert!(rows.bottom() <= b.bottom(), "{rows:?} {b:?}");
        // The scroll bar is beside what's said, not over it.
        let said = cx.debug_bounds("logged-40").unwrap();
        assert!(
            said.right() + px(crate::scrollbar::GRAB) <= rows.right(),
            "{said:?} {rows:?}"
        );
        notes.read_with(cx, |n, _| assert!(n.scroll.max_offset().y > px(500.)));
        // Its corner dragged out: the other corner stays.
        let from = cx.debug_bounds("notes-corner").unwrap().center();
        let to = point(b.right() - px(600.), b.bottom() - px(500.));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(
            from - point(px(10.), px(10.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        draw(cx);
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        draw(cx);
        let now = cx.debug_bounds("notifications").unwrap();
        assert_eq!(now.size, size(px(600.), px(500.)));
        assert_eq!(now.bottom_right(), b.bottom_right());
        cx.update(|_, cx| {
            let sizes = &crate::settings::prefs_ref(cx).sizes;
            assert_eq!((sizes[WIDTH], sizes[HEIGHT]), (600., 500.));
        });
        // A smaller window holds it all.
        cx.simulate_resize(size(px(400.), px(300.)));
        draw(cx);
        let now = cx.debug_bounds("notifications").unwrap();
        assert_eq!(now.size, size(px(376.), px(252.)));
    }
}
