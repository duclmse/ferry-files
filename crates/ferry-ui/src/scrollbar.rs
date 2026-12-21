//! Slim scroll bars over anything that scrolls: a div with overflow, a uniform list, a list, or
//! a view that keeps its own position (`custom`).
//!
//! `Scrolled` wraps the scrolling element and takes its place in the layout (it uses the
//! element's own layout node, so the wrapped element is sized as before). Its bars float over the
//! element's edge, show while it scrolls, and fade once it has been still for a moment, as the
//! Mac's do. While shown they can be dragged, or clicked beside the thumb to jump there; while
//! hidden they let the pointer through to what's under them.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    point, px, size, AnyElement, App, Bounds, DispatchPhase, Div, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId, List,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollHandle, Size, Stateful, StatefulInteractiveElement, UniformList, UniformListScrollHandle,
    Window,
};

/// How long the bars stay after the last scroll, then how long they take to fade.
const SHOWN: Duration = Duration::from_millis(900);
const FADE: Duration = Duration::from_millis(250);
/// The thumb's thickness, wider while the pointer is on it, its inset from the edge, the strip
/// the pointer can grab, and the thumb's shortest length.
const THIN: f32 = 4.;
const WIDE: f32 = 7.;
const INSET: f32 = 2.;
const GRAB: f32 = 11.;
const MIN_THUMB: f32 = 24.;

/// What scrolls, and where its scroll position is kept.
enum Body {
    Div(Stateful<Div>, Option<ScrollHandle>),
    // Lists boxed: GPUI 0.3's are hundreds of bytes, a div a fraction of that.
    Uniform(Box<UniformList>, Option<UniformListScrollHandle>),
    List(Box<List>, ListState),
    Custom(AnyElement, Custom),
}

/// Moves a `custom` position.
type SetFn = dyn Fn(Point<Pixels>, &mut App);

/// A position kept by the view itself (a terminal's scrollback, the hex view's top row): where
/// it is, how far it goes, and how to move it.
#[derive(Clone)]
pub struct Custom {
    at: Point<Pixels>,
    max: Size<Pixels>,
    set: Rc<SetFn>,
}

/// Where the bars read and set the scroll position.
#[derive(Clone)]
enum Source {
    Handle(ScrollHandle),
    List(ListState),
    Custom(Custom),
    /// Up and down from the first, sideways from the second: a list whose rows the view moves
    /// sideways itself (the editor's columns).
    Across(Box<Source>, Custom),
}

impl Source {
    /// How far it's scrolled (positive), and how far it can be.
    fn at(&self) -> (Point<Pixels>, Size<Pixels>) {
        match self {
            Source::Handle(h) => (neg(h.offset()), h.max_offset().into()),
            Source::List(l) => (
                neg(l.scroll_px_offset_for_scrollbar()),
                l.max_offset_for_scrollbar().into(),
            ),
            Source::Custom(c) => (c.at, c.max),
            Source::Across(s, c) => {
                let (at, max) = s.at();
                (point(c.at.x, at.y), size(c.max.width, max.height))
            }
        }
    }

    fn set(&self, to: Point<Pixels>, cx: &mut App) {
        match self {
            Source::Handle(h) => h.set_offset(neg(to)),
            Source::List(l) => l.set_offset_from_scrollbar(neg(to)),
            Source::Custom(c) => (c.set)(to, cx),
            Source::Across(s, c) => {
                let (at, _) = s.at();
                if to.y != at.y {
                    s.set(point(at.x, to.y), cx);
                }
                if to.x != c.at.x {
                    (c.set)(to, cx);
                }
            }
        }
    }
}

fn neg(p: Point<Pixels>) -> Point<Pixels> {
    point(-p.x, -p.y)
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Y,
    X,
}

/// The bars' state across frames.
struct Bar {
    handle: ScrollHandle,
    uniform: UniformListScrollHandle,
    /// Where it was scrolled to when last painted (from the end, for `custom`), and when that
    /// last changed.
    last: Cell<Option<Point<Pixels>>>,
    moved: Cell<Option<Instant>>,
    /// The fade's start, once a redraw for it is on the way.
    woken_for: Cell<Option<Instant>>,
    /// Dragged: which bar, and where in the thumb it was taken.
    drag: Cell<Option<(Axis, Pixels)>>,
    hover: Cell<Option<Axis>>,
}

impl Bar {
    fn new() -> Self {
        Bar {
            handle: ScrollHandle::new(),
            uniform: UniformListScrollHandle::new(),
            last: Cell::new(None),
            moved: Cell::new(None),
            woken_for: Cell::new(None),
            drag: Cell::new(None),
            hover: Cell::new(None),
        }
    }

    /// How opaque the bars are now: 1 while scrolling, dragged or pointed at, then fading to 0.
    fn alpha(&self, now: Instant) -> f32 {
        if self.drag.get().is_some() {
            return 1.;
        }
        let Some(m) = self.moved.get() else {
            return 0.;
        };
        let idle = now.saturating_duration_since(m);
        if idle <= SHOWN {
            1.
        } else if idle < SHOWN + FADE {
            1. - (idle - SHOWN).as_secs_f32() / FADE.as_secs_f32()
        } else {
            0.
        }
    }
}

/// A scrolling element with its bars.
pub struct Scrolled {
    id: ElementId,
    body: Option<Body>,
    across: Option<Custom>,
}

impl Scrolled {
    /// Sideways, the view keeps the position itself: scrolled `at` of `max` pixels, moved by
    /// `set` (given the new `at`) when the bar is dragged.
    pub fn across(
        mut self,
        at: Pixels,
        max: Pixels,
        set: impl Fn(Pixels, &mut App) + 'static,
    ) -> Self {
        self.across = Some(Custom {
            at: point(at, px(0.)),
            max: size(max, px(0.)),
            set: Rc::new(move |p: Point<Pixels>, cx: &mut App| set(p.x, cx)),
        });
        self
    }
}

/// A div that scrolls (`overflow_*_scroll`), with bars. Its scroll position is kept here.
pub fn div(d: Stateful<Div>) -> Scrolled {
    let id = Element::id(&d).unwrap_or_else(|| "scrolled".into());
    Scrolled {
        id,
        body: Some(Body::Div(d, None)),
        across: None,
    }
}

/// As `div`, its scroll position kept in `h` (when something else scrolls it too).
pub fn div_with(d: Stateful<Div>, h: &ScrollHandle) -> Scrolled {
    let id = Element::id(&d).unwrap_or_else(|| "scrolled".into());
    Scrolled {
        id,
        body: Some(Body::Div(d, Some(h.clone()))),
        across: None,
    }
}

/// A uniform list with a bar. Give `h` when the list already tracks one (it's used, not
/// replaced); else its position is kept here.
pub fn uniform(l: UniformList, h: Option<&UniformListScrollHandle>) -> Scrolled {
    let id = Element::id(&l).unwrap_or_else(|| "scrolled".into());
    Scrolled {
        id,
        body: Some(Body::Uniform(Box::new(l.wheel_on_axis()), h.cloned())),
        across: None,
    }
}

/// A list with a bar, `id` telling it from its neighbours.
pub fn list(id: impl Into<ElementId>, l: List, state: &ListState) -> Scrolled {
    Scrolled {
        id: id.into(),
        body: Some(Body::List(Box::new(l), state.clone())),
        across: None,
    }
}

/// `el` with bars for a position the view keeps itself: scrolled `at` (from the top left) of
/// `max`, both in pixels, and moved by `set` when a bar is dragged.
pub fn custom(
    id: impl Into<ElementId>,
    el: impl IntoElement,
    at: Point<Pixels>,
    max: Size<Pixels>,
    set: impl Fn(Point<Pixels>, &mut App) + 'static,
) -> Scrolled {
    Scrolled {
        id: id.into(),
        body: Some(Body::Custom(
            el.into_any_element(),
            Custom {
                at,
                max,
                set: Rc::new(set),
            },
        )),
        across: None,
    }
}

/// `.wheel_on_axis()`: a wheel or swipe moves what scrolls only along its own axis. GPUI turns a
/// sideways scroll (a mouse's second wheel, Shift and the wheel, a swipe) into up and down for
/// what scrolls only up and down, and the reverse: then a list moves when its row scrolls sideways,
/// and a sideways wheel moves a list it can't move across. A strip that scrolls only sideways and
/// has nothing that scrolls under it (tabs) may leave it off, so the wheel moves it too.
/// (GPUI's `restrict_scroll_to_axis` sets the same, on a div with an id only.)
pub trait WheelOnAxis: gpui::Styled + Sized {
    fn wheel_on_axis(mut self) -> Self {
        self.style().restrict_scroll_to_axis = Some(true);
        self
    }
}

impl<T: gpui::Styled> WheelOnAxis for T {}

/// `.scrollbars()`, for a scrolling div or uniform list whose position isn't kept elsewhere.
pub trait Scrollbars {
    fn scrollbars(self) -> Scrolled;
}

impl Scrollbars for Stateful<Div> {
    fn scrollbars(self) -> Scrolled {
        div(self)
    }
}

impl Scrollbars for UniformList {
    fn scrollbars(self) -> Scrolled {
        uniform(self, None)
    }
}

pub struct Layout {
    child: AnyElement,
    bar: Rc<Bar>,
    source: Source,
}

/// A bar laid out: its axis, the strip it's in, and its thumb.
#[derive(Clone)]
pub struct Shown {
    axis: Axis,
    strip: Bounds<Pixels>,
    thumb: Bounds<Pixels>,
    hitbox: Option<Hitbox>,
}

pub struct Painted {
    bars: Vec<Shown>,
    alpha: f32,
}

impl Element for Scrolled {
    type RequestLayoutState = Layout;
    type PrepaintState = Painted;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Layout) {
        let bar = match id {
            Some(id) => window.with_element_state(id, |s: Option<Rc<Bar>>, _| {
                let b = s.unwrap_or_else(|| Rc::new(Bar::new()));
                (b.clone(), b)
            }),
            None => Rc::new(Bar::new()),
        };
        let (mut child, source) = match self.body.take() {
            Some(Body::Div(d, h)) => {
                let h = h.unwrap_or_else(|| bar.handle.clone());
                (d.track_scroll(&h).into_any_element(), Source::Handle(h))
            }
            Some(Body::Uniform(l, h)) => {
                let (l, h) = match h {
                    Some(h) => (*l, h),
                    None => (l.track_scroll(&bar.uniform), bar.uniform.clone()),
                };
                let base = h.0.borrow().base_handle.clone();
                (l.into_any_element(), Source::Handle(base))
            }
            Some(Body::List(l, s)) => (l.into_any_element(), Source::List(s)),
            Some(Body::Custom(el, c)) => (el, Source::Custom(c)),
            None => (
                gpui::Empty.into_any_element(),
                Source::Handle(bar.handle.clone()),
            ),
        };
        let source = match self.across.take() {
            Some(c) => Source::Across(Box::new(source), c),
            None => source,
        };
        let layout = child.request_layout(window, cx);
        (layout, Layout { child, bar, source })
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        l: &mut Layout,
        window: &mut Window,
        cx: &mut App,
    ) -> Painted {
        l.child.prepaint(window, cx);
        let (at, max) = l.source.at();
        let now = Instant::now();
        // Scrolled since the last frame (not the first look): show the bars. A view's own
        // position counts from its end, so a terminal's new lines don't show them.
        let mark = match l.source {
            Source::Custom(_) => point(max.width - at.x, max.height - at.y),
            _ => at,
        };
        if l.bar.last.get().is_some_and(|p| p != mark) {
            l.bar.moved.set(Some(now));
        }
        l.bar.last.set(Some(mark));
        // Kept while the pointer is on a shown bar.
        if l.bar.hover.get().is_some() && l.bar.alpha(now) > 0. {
            l.bar.moved.set(Some(now));
        }
        let alpha = l.bar.alpha(now);
        let mut bars = vec![];
        let both = max.height > px(0.5) && max.width > px(0.5);
        let end = if both { px(GRAB) } else { px(0.) };
        if max.height > px(0.5) {
            let strip = Bounds::new(
                point(bounds.right() - px(GRAB), bounds.top()),
                size(px(GRAB), bounds.size.height - end),
            );
            bars.push(shown(Axis::Y, strip, at.y, max.height, bounds.size.height));
        }
        if max.width > px(0.5) {
            let strip = Bounds::new(
                point(bounds.left(), bounds.bottom() - px(GRAB)),
                size(bounds.size.width - end, px(GRAB)),
            );
            bars.push(shown(Axis::X, strip, at.x, max.width, bounds.size.width));
        }
        // Shown bars take the pointer; hidden ones let it through.
        for b in &mut bars {
            let behavior = if alpha > 0. {
                HitboxBehavior::BlockMouseExceptScroll
            } else {
                HitboxBehavior::Normal
            };
            b.hitbox = Some(window.insert_hitbox(b.strip, behavior));
        }
        Painted { bars, alpha }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        l: &mut Layout,
        p: &mut Painted,
        window: &mut Window,
        cx: &mut App,
    ) {
        l.child.paint(window, cx);
        let bar = l.bar.clone();
        let view = window.current_view();
        let now = Instant::now();

        // Fading: a frame at a time. Shown: one redraw when the fade is due.
        if p.alpha > 0. && p.alpha < 1. {
            window.request_animation_frame();
        } else if p.alpha >= 1. && bar.drag.get().is_none() {
            if let Some(m) = bar.moved.get() {
                if bar.woken_for.get() != Some(m) {
                    bar.woken_for.set(Some(m));
                    let wait = (m + SHOWN).saturating_duration_since(now);
                    window
                        .spawn(cx, async move |cx| {
                            cx.background_executor().timer(wait).await;
                            let _ = cx.update(|_, cx| cx.notify(view));
                        })
                        .detach();
                }
            }
        }

        if p.alpha > 0. {
            let t = crate::theme::theme(cx);
            for b in &p.bars {
                let on = bar.drag.get().is_some_and(|d| d.0 == b.axis)
                    || bar.hover.get() == Some(b.axis);
                let thick = px(if on { WIDE } else { THIN });
                let thumb = match b.axis {
                    Axis::Y => Bounds::new(
                        point(b.strip.right() - px(INSET) - thick, b.thumb.top()),
                        size(thick, b.thumb.size.height),
                    ),
                    Axis::X => Bounds::new(
                        point(b.thumb.left(), b.strip.bottom() - px(INSET) - thick),
                        size(b.thumb.size.width, thick),
                    ),
                };
                let mut c = t.muted;
                c.a *= p.alpha * if on { 0.75 } else { 0.5 };
                window.paint_quad(gpui::fill(thumb, c).corner_radii(thick / 2.));
            }
        }

        let bars = p.bars.clone();
        let shown = p.alpha > 0.;
        let source = l.source.clone();

        // Pressed on a shown bar: on the thumb it's taken where pressed; beside it, the thumb
        // jumps there first.
        {
            let (bar, bars, source) = (bar.clone(), bars.clone(), source.clone());
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left || !shown {
                    return;
                }
                let Some(b) = bars
                    .iter()
                    .find(|b| b.hitbox.as_ref().is_some_and(|h| h.is_hovered(window)))
                else {
                    return;
                };
                cx.stop_propagation();
                let (along, start, len) = along(b, ev.position);
                let grab = if along >= start && along <= start + len {
                    along - start
                } else {
                    len / 2.
                };
                bar.drag.set(Some((b.axis, grab)));
                if let Source::List(l) = &source {
                    l.scrollbar_drag_started();
                }
                drag_to(b, &source, ev.position, grab, cx);
                bar.moved.set(Some(Instant::now()));
                cx.notify(view);
            });
        }
        {
            let (bar, bars, source) = (bar.clone(), bars.clone(), source.clone());
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if let Some((axis, grab)) = bar.drag.get() {
                    if !ev.dragging() {
                        bar.drag.set(None);
                    } else if let Some(b) = bars.iter().find(|b| b.axis == axis) {
                        drag_to(b, &source, ev.position, grab, cx);
                        bar.moved.set(Some(Instant::now()));
                    }
                    cx.notify(view);
                    return;
                }
                let over = bars
                    .iter()
                    .find(|b| shown && b.hitbox.as_ref().is_some_and(|h| h.is_hovered(window)))
                    .map(|b| b.axis);
                if over != bar.hover.get() {
                    bar.hover.set(over);
                    cx.notify(view);
                }
            });
        }
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble
                && ev.button == MouseButton::Left
                && bar.drag.take().is_some()
            {
                if let Source::List(l) = &source {
                    l.scrollbar_drag_ended();
                }
                bar.moved.set(Some(Instant::now()));
                cx.notify(view);
            }
        });
    }
}

/// A bar in `strip`: its thumb sized to what's seen of `view + max`, placed at `at`.
fn shown(axis: Axis, strip: Bounds<Pixels>, at: Pixels, max: Pixels, view: Pixels) -> Shown {
    let track = match axis {
        Axis::Y => strip.size.height,
        Axis::X => strip.size.width,
    } - px(INSET * 2.);
    let len = (track * (view / (view + max)))
        .max(px(MIN_THUMB))
        .min(track);
    let start = px(INSET) + (track - len) * (at / max).clamp(0., 1.);
    let thumb = match axis {
        Axis::Y => Bounds::new(
            point(strip.left(), strip.top() + start),
            size(strip.size.width, len),
        ),
        Axis::X => Bounds::new(
            point(strip.left() + start, strip.top()),
            size(len, strip.size.height),
        ),
    };
    Shown {
        axis,
        strip,
        thumb,
        hitbox: None,
    }
}

/// Where `pos` is along bar `b`, and its thumb's start and length, all from the strip's start.
fn along(b: &Shown, pos: Point<Pixels>) -> (Pixels, Pixels, Pixels) {
    match b.axis {
        Axis::Y => (
            pos.y - b.strip.top(),
            b.thumb.top() - b.strip.top(),
            b.thumb.size.height,
        ),
        Axis::X => (
            pos.x - b.strip.left(),
            b.thumb.left() - b.strip.left(),
            b.thumb.size.width,
        ),
    }
}

/// Scrolls so that bar `b`'s thumb, held `grab` into it, is under `pos`.
fn drag_to(b: &Shown, source: &Source, pos: Point<Pixels>, grab: Pixels, cx: &mut App) {
    let (along, _, len) = along(b, pos);
    let track = match b.axis {
        Axis::Y => b.strip.size.height,
        Axis::X => b.strip.size.width,
    } - px(INSET * 2.);
    let room = track - len;
    if room <= px(0.) {
        return;
    }
    let frac = ((along - grab - px(INSET)) / room).clamp(0., 1.);
    let (at, max) = source.at();
    let to = match b.axis {
        Axis::Y => point(at.x, max.height * frac),
        Axis::X => point(max.width * frac, at.y),
    };
    source.set(to, cx);
}

#[cfg(test)]
mod tests {
    use super::{uniform, WheelOnAxis};
    use gpui::{div, prelude::*, px, uniform_list, Context, ScrollHandle, UniformListScrollHandle};

    /// A list and a column that scroll up and down, side by side.
    struct Both {
        list: UniformListScrollHandle,
        column: ScrollHandle,
    }

    impl Render for Both {
        fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
            let row = |i: usize| div().h(px(20.)).child(format!("row {i}"));
            div()
                .size_full()
                .flex()
                .flex_row()
                .child(
                    div().w(px(100.)).h_full().child(uniform(
                        uniform_list("rows", 100, move |r, _, _| r.map(row).collect())
                            .track_scroll(&self.list)
                            .size_full(),
                        Some(&self.list),
                    )),
                )
                .child(super::div_with(
                    div()
                        .id("column")
                        .w(px(100.))
                        .h_full()
                        .overflow_y_scroll()
                        .wheel_on_axis()
                        .track_scroll(&self.column)
                        .children((0..100).map(row)),
                    &self.column,
                ))
        }
    }

    /// A sideways wheel (a mouse's second wheel) moves neither; the wheel moves each.
    #[gpui::test]
    fn a_sideways_wheel_moves_no_list_up_or_down(cx: &mut gpui::TestAppContext) {
        let (list, column) = (UniformListScrollHandle::new(), ScrollHandle::new());
        let (l, c) = (list.clone(), column.clone());
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ))
        });
        let (_, cx) = cx.add_window_view(|_, _| Both { list: l, column: c });
        cx.simulate_resize(gpui::size(px(200.), px(200.)));
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        };
        draw(cx);
        draw(cx);
        let wheel = |x: f32, y: f32, at: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: gpui::point(px(at), px(50.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(x), px(y))),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
            });
            draw(cx);
        };
        let at = |cx: &mut gpui::VisualTestContext| {
            let _ = cx;
            (
                f32::from(list.0.borrow().base_handle.offset().y),
                f32::from(column.offset().y),
            )
        };
        wheel(-60., 0., 50., cx);
        wheel(-60., 0., 150., cx);
        assert_eq!(at(cx), (0., 0.));
        wheel(0., -60., 50., cx);
        wheel(0., -60., 150., cx);
        let (l, c) = at(cx);
        assert!(l < -30. && c < -30., "{l} {c}");
    }
}
