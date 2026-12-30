//! Headings that stay at the top while what's under them scrolls: the sidebar's sections, and in
//! every tree the open folders the rows in view are in. The next heading pushes the one before
//! it out. A click on one that stays scrolls to where it is, so a folder closed there is still in
//! view.
//!
//! [`under`] and [`nest`] are for rows in a scrolling column, [`rows`] for a long tree in one, of
//! which only the rows in view are built, and [`tree`] for a uniform list, which has only those.

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, DispatchPhase, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, InteractiveElement, IntoElement,
    LayoutId, MouseButton, MouseUpEvent, ParentElement, Pixels, Point, Rgba, ScrollHandle,
    ScrollStrategy, Styled, UniformList, UniformListDecoration, UniformListScrollHandle, Window,
    div, fill, point, px, size,
};
use std::cell::Cell;
use std::marker::PhantomData;
use std::ops::Range;
use std::rc::Rc;

/// How many rows stay at most, and they take a third of the view at most.
pub const MOST: usize = 5;

/// What the headings of one scrolling column share: its position, and how low the ones staying
/// reach, for the line under the last of them.
#[derive(Clone, Default)]
pub struct Held {
    pub scroll: ScrollHandle,
    low: Rc<Cell<Pixels>>,
}

impl Held {
    /// Before the column is drawn anew.
    pub fn begin(&self) {
        self.low.set(Pixels::MIN);
    }
}

/// `head` with `body` under it, staying at the top of the view while some of `body` is there;
/// its first `over` (a line above its words) goes out of the view then.
pub fn under(
    head: impl IntoElement,
    body: Vec<AnyElement>,
    over: Pixels,
    held: &Held,
) -> AnyElement {
    if body.is_empty() {
        return head.into_any_element();
    }
    Sticky {
        head: head.into_any_element(),
        body,
        over,
        held: held.clone(),
    }
    .into_any_element()
}

/// The rows of a tree, each with its depth: every one with those under it as [`under`] has them.
pub fn nest(rows: Vec<(usize, AnyElement)>, held: &Held) -> Vec<AnyElement> {
    fn level(
        rows: &mut std::iter::Peekable<std::vec::IntoIter<(usize, AnyElement)>>,
        least: usize,
        held: &Held,
    ) -> Vec<AnyElement> {
        let mut out = vec![];
        while let Some((depth, row)) = rows.next_if(|r| r.0 >= least) {
            let kids = level(rows, depth + 1, held);
            out.push(under(row, kids, px(0.), held));
        }
        out
    }
    level(&mut rows.into_iter().peekable(), 0, held)
}

struct Sticky {
    head: AnyElement,
    body: Vec<AnyElement>,
    over: Pixels,
    held: Held,
}

/// Where the heading was drawn: how far down from its place, when it stays, and there.
struct Stuck {
    by: Pixels,
    head: Bounds<Pixels>,
    hitbox: Hitbox,
}

impl Sticky {
    /// What the rows under a heading that stays are seen through: below it.
    fn below(head: Bounds<Pixels>, window: &Window) -> ContentMask<Pixels> {
        let all = window.content_mask().bounds;
        let top = head.bottom().min(all.bottom()).max(all.top());
        ContentMask {
            bounds: Bounds::from_corners(point(all.left(), top), all.bottom_right()),
        }
    }
}

impl Element for Sticky {
    type RequestLayoutState = LayoutId;
    type PrepaintState = Option<Stuck>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, LayoutId) {
        let head = self.head.request_layout(window, cx);
        let mut all = vec![head];
        all.extend(self.body.iter_mut().map(|b| b.request_layout(window, cx)));
        let style = gpui::Style {
            display: gpui::Display::Flex,
            flex_direction: gpui::FlexDirection::Column,
            flex_shrink: 0.,
            ..Default::default()
        };
        (window.request_layout(style, all, cx), head)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        head: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Stuck> {
        let mut head = window.layout_bounds(*head);
        let high = head.size.height;
        let top = window.content_mask().bounds.top();
        // The column's own bounds are last frame's, which only a window changing size makes wrong.
        let view = self.held.scroll.bounds();
        let room = (view.size.height / 3.).min(high * (MOST + 1) as f32);
        let by = (top - self.over - head.top())
            .min(bounds.bottom() - head.bottom())
            .max(px(0.));
        if by <= px(0.) || top + high > view.top() + room {
            self.head.prepaint(window, cx);
            for b in &mut self.body {
                b.prepaint(window, cx);
            }
            return None;
        }
        head.origin.y += by;
        self.held.low.set(self.held.low.get().max(head.bottom()));
        let below = Self::below(head, window);
        window.with_content_mask(Some(below), |window| {
            for b in &mut self.body {
                b.prepaint(window, cx);
            }
        });
        window.with_element_offset(point(px(0.), by), |window| self.head.prepaint(window, cx));
        Some(Stuck {
            by,
            head,
            hitbox: window.insert_hitbox(head, HitboxBehavior::Normal),
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        stuck: &mut Option<Stuck>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(Stuck { by, head, hitbox }) = stuck.take() else {
            self.head.paint(window, cx);
            for b in &mut self.body {
                b.paint(window, cx);
            }
            return;
        };
        let below = Self::below(head, window);
        window.with_content_mask(Some(below), |window| {
            for b in &mut self.body {
                b.paint(window, cx);
            }
        });
        self.head.paint(window, cx);
        self.held.stays(by, head, hitbox, window, cx);
    }
}

/// The rows of a long tree in a scrolling column, all `high`: only those in view are built, and
/// the open ones they're in stay at the top as [`nest`] has them. `depth` tells how deep a row
/// is, and `row` makes it.
pub fn rows(
    id: impl Into<ElementId>,
    count: usize,
    high: Pixels,
    held: &Held,
    depth: impl Fn(usize) -> usize + 'static,
    row: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> Rows {
    Rows {
        id: id.into(),
        count,
        high,
        held: held.clone(),
        depth: Box::new(depth),
        row: Box::new(row),
    }
}

type MakeRow = dyn Fn(usize, &mut Window, &mut App) -> AnyElement;

pub struct Rows {
    id: ElementId,
    count: usize,
    high: Pixels,
    held: Held,
    depth: Box<dyn Fn(usize) -> usize>,
    row: Box<MakeRow>,
}

/// The rows built for a frame: those that stay, each with what it's seen through, and those
/// scrolled, seen below them.
pub struct Built {
    stuck: Vec<(AnyElement, ContentMask<Pixels>, Stuck)>,
    rows: Vec<AnyElement>,
    below: ContentMask<Pixels>,
}

impl Rows {
    /// Row `i`, laid out with its top left at `at`.
    fn build(
        &self,
        i: usize,
        at: Point<Pixels>,
        wide: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        // In a box, for a row with margins.
        let mut row = div()
            .w_full()
            .h(self.high)
            .flex()
            .flex_col()
            .child((self.row)(i, window, cx))
            .into_any_element();
        let room = size(
            AvailableSpace::Definite(wide),
            AvailableSpace::Definite(self.high),
        );
        row.prepaint_as_root(at, room, window, cx);
        row
    }
}

impl Element for Rows {
    type RequestLayoutState = ();
    type PrepaintState = Built;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = gpui::Style {
            size: size(
                gpui::relative(1.).into(),
                (self.high * self.count as f32).into(),
            ),
            flex_shrink: 0.,
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Built {
        let (high, wide) = (self.high, bounds.size.width);
        // What's in view is below the headings over this tree that stay.
        let seen = window.content_mask().bounds;
        let top = seen.top() - bounds.top();
        let mut built = Built {
            stuck: vec![],
            rows: vec![],
            below: window.content_mask(),
        };
        if top > px(0.) {
            let view = self.held.scroll.bounds();
            let room = (view.size.height / 3.).min(high * (MOST + 1) as f32);
            let most = ((view.top() + room - seen.top()) / high).max(0.) as usize;
            for (i, y) in stuck(top / high, most, self.count, &self.depth) {
                let head = Bounds::new(
                    point(bounds.left(), seen.top() + high * y),
                    size(wide, high),
                );
                let mask = built.below;
                let row = window.with_content_mask(Some(mask), |window| {
                    self.build(i, head.origin, wide, window, cx)
                });
                built.below = Sticky::below(head, window);
                self.held.low.set(self.held.low.get().max(head.bottom()));
                let stays = Stuck {
                    by: head.top() - (bounds.top() + high * i as f32),
                    head,
                    hitbox: window.insert_hitbox(head, HitboxBehavior::Normal),
                };
                built.stuck.push((row, mask, stays));
            }
        }
        let from = (built.below.bounds.top() - bounds.top()) / high;
        let to = (seen.bottom() - bounds.top()) / high;
        // A float below 0 is 0 as a usize.
        let shown = from.floor() as usize..(to.ceil() as usize).min(self.count);
        built.rows = window.with_content_mask(Some(built.below), |window| {
            shown
                .map(|i| {
                    let at = point(bounds.left(), bounds.top() + high * i as f32);
                    self.build(i, at, wide, window, cx)
                })
                .collect()
        });
        built
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        built: &mut Built,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(built.below), |window| {
            for r in &mut built.rows {
                r.paint(window, cx);
            }
        });
        for (mut row, mask, Stuck { by, head, hitbox }) in built.stuck.drain(..) {
            window.with_content_mask(Some(mask), |window| row.paint(window, cx));
            self.held.stays(by, head, hitbox, window, cx);
        }
    }
}

impl Held {
    /// For a heading painted at `head`, `by` further down than its place: the line under it when
    /// it's the last of those staying, and a click on it going to its place.
    fn stays(
        &self,
        by: Pixels,
        head: Bounds<Pixels>,
        hitbox: Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.low.get() <= head.bottom() {
            let line = Bounds::new(
                point(head.left(), head.bottom()),
                size(head.size.width, px(1.)),
            );
            window.paint_quad(fill(line, crate::theme::theme(cx).line));
        }
        let (scroll, view) = (self.scroll.clone(), window.current_view());
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture
                && ev.button == MouseButton::Left
                && !cx.has_active_drag()
                && hitbox.is_hovered(window)
            {
                let at = scroll.offset();
                scroll.set_offset(point(at.x, (at.y + by).min(px(0.))));
                cx.notify(view);
            }
        });
    }
}

/// Which rows stay at the top of a tree of `count` rows scrolled `top` rows down, `most` of them
/// at most, and where each is drawn, in rows from the view's top: the open folders the rows
/// under them are in, outermost first. `depth` tells how deep a row is.
pub fn stuck(
    top: f32,
    most: usize,
    count: usize,
    depth: impl Fn(usize) -> usize,
) -> Vec<(usize, f32)> {
    let mut out = vec![];
    for k in 0..most {
        // The row that would be seen in this place.
        let under = (top + k as f32).max(0.).floor() as usize;
        if under >= count || depth(under) < k {
            break;
        }
        let Some(row) = (0..=under).rev().find(|&i| depth(i) == k) else {
            break;
        };
        let has_rows = row + 1 < count && depth(row + 1) > k;
        if !has_rows || row as f32 >= top + k as f32 {
            break;
        }
        // The last row in it leaving the view takes it along.
        let last = under + 1 >= count || depth(under + 1) <= k;
        let y = if last { under as f32 - top } else { k as f32 };
        out.push((row, y.min(k as f32)));
    }
    out
}

/// A uniform list of a tree's rows, with those that [`stuck`] tells staying at its top, on `bg`.
/// `at` calls it with the tree: given how far down the list is, in rows, and how many may stay.
pub fn tree<E: IntoElement + 'static>(
    id: &'static str,
    count: usize,
    scroll: &UniformListScrollHandle,
    bg: Rgba,
    at: impl Fn(f32, usize, &App) -> Vec<(usize, f32)> + 'static,
    rows: impl Fn(Range<usize>, &mut Window, &mut App) -> Vec<E> + 'static,
) -> UniformList {
    let rows = Rc::new(rows);
    let drawn = rows.clone();
    gpui::uniform_list(id, count, move |range, window, cx| drawn(range, window, cx))
        .track_scroll(scroll)
        .with_decoration(Top {
            at,
            rows,
            scroll: scroll.clone(),
            bg,
            row: PhantomData,
        })
}

struct Top<A, R, E> {
    at: A,
    rows: Rc<R>,
    scroll: UniformListScrollHandle,
    bg: Rgba,
    row: PhantomData<E>,
}

impl<A, R, E> UniformListDecoration for Top<A, R, E>
where
    A: Fn(f32, usize, &App) -> Vec<(usize, f32)> + 'static,
    R: Fn(Range<usize>, &mut Window, &mut App) -> Vec<E> + 'static,
    E: IntoElement + 'static,
{
    fn compute(
        &self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        scroll: Point<Pixels>,
        high: Pixels,
        _: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if high <= px(0.) {
            return gpui::Empty.into_any_element();
        }
        let most = ((bounds.size.height / high / 3.) as usize).min(MOST);
        let stuck = (self.at)(-scroll.y / high, most, cx);
        // This is drawn as far up as the list is scrolled.
        let from = -scroll.y;
        let mut out = vec![];
        if let Some((_, y)) = stuck.last() {
            let line = div()
                .absolute()
                .left_0()
                .w_full()
                .top(from + high * (y + 1.))
                .h(px(1.))
                .bg(crate::theme::theme(cx).line);
            out.push(line.into_any_element());
        }
        // The outermost over the others, which go up behind it.
        for (k, (i, y)) in stuck.into_iter().enumerate().rev() {
            let scroll = self.scroll.clone();
            let row = div()
                .id(("stuck", i))
                .debug_selector(move || format!("stuck-{i}"))
                .absolute()
                .left_0()
                .w_full()
                .top(from + high * y)
                .h(high)
                .bg(self.bg)
                .block_mouse_except_scroll()
                .children((self.rows)(i..i + 1, window, cx))
                .capture_any_mouse_up(move |ev, window, cx| {
                    if ev.button == MouseButton::Left && !cx.has_active_drag() {
                        scroll.scroll_to_item_strict_with_offset(i, ScrollStrategy::Top, k);
                        window.refresh();
                    }
                });
            out.push(row.into_any_element());
        }
        div()
            .relative()
            .size_full()
            .children(out)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, StatefulInteractiveElement};
    use std::cell::RefCell;

    /// a { b { c d } e } f
    const DEPTHS: [usize; 6] = [0, 1, 2, 2, 1, 0];

    fn at(top: f32) -> Vec<(usize, f32)> {
        stuck(top, 5, DEPTHS.len(), |i| DEPTHS[i])
    }

    #[test]
    fn open_folders_stay_and_the_next_row_pushes_them_out() {
        assert_eq!(at(0.), []);
        // b is seen under a, where it is; a little further and it stays too.
        assert_eq!(at(0.5), [(0, 0.), (1, 1.)]);
        assert_eq!(at(1.5), [(0, 0.), (1, 1.)]);
        // d is the last in b, and takes it along.
        assert_eq!(at(2.5), [(0, 0.), (1, 0.5)]);
        // Under a is e, which isn't in b.
        assert_eq!(at(3.), [(0, 0.)]);
        // a goes as f comes.
        assert_eq!(at(4.25), [(0, -0.25)]);
        assert_eq!(at(5.), []);
    }

    #[test]
    fn no_more_stay_than_fit_and_a_flat_list_has_none() {
        assert_eq!(stuck(0.5, 1, 6, |i| DEPTHS[i]), [(0, 0.)]);
        assert_eq!(stuck(0.5, 0, 6, |i| DEPTHS[i]), []);
        assert_eq!(stuck(3.5, 5, 100, |_| 0), []);
        assert_eq!(stuck(0., 5, 0, |_| 0), []);
        // A list scrolled past its end, as rows go.
        assert_eq!(stuck(9., 5, 6, |i| DEPTHS[i]), []);
    }

    /// A column with a heading and a tree of 200 folders under it, each with 49 rows.
    struct Column(Held, Rc<RefCell<Vec<usize>>>, Rc<Cell<usize>>);

    impl Render for Column {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.begin();
            self.1.borrow_mut().clear();
            let (built, clicked) = (self.1.clone(), self.2.clone());
            let tree = rows(
                "tree",
                10_000,
                px(20.),
                &self.0,
                |i| usize::from(i % 50 > 0),
                move |i, _, _| {
                    built.borrow_mut().push(i);
                    let clicked = clicked.clone();
                    div()
                        .id(i)
                        .debug_selector(move || format!("row-{i}"))
                        .h(px(20.))
                        .mx_1()
                        .on_click(move |_, _, _| clicked.set(i))
                        .into_any_element()
                },
            );
            let head = div().h(px(20.)).flex_none();
            div()
                .id("column")
                .size_full()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&self.0.scroll)
                .child(under(head, vec![tree.into_any_element()], px(0.), &self.0))
                .child(
                    div()
                        .debug_selector(|| "after".into())
                        .h(px(500.))
                        .flex_none(),
                )
        }
    }

    #[gpui::test]
    fn a_long_tree_in_a_column_builds_the_rows_in_view(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ))
        });
        let (held, built, clicked) = (Held::default(), Rc::default(), Rc::default());
        let column = Column(held.clone(), Rc::clone(&built), Rc::clone(&clicked));
        let (v, cx) = cx.add_window_view(|_, _| column);
        cx.simulate_resize(size(px(300.), px(400.)));
        let to = |y: f32, cx: &mut gpui::VisualTestContext| {
            held.scroll.set_offset(point(px(0.), px(-y)));
            v.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            built.borrow().clone()
        };
        assert_eq!(to(0., cx), (0..19).collect::<Vec<_>>());
        let row = cx.debug_bounds("row-3").unwrap();
        assert_eq!(row.origin, point(px(4.), px(80.)));
        assert_eq!(row.size, size(px(292.), px(20.)));
        // Row 1010 is at the top, under the heading and row 1000, the folder it's in: that one
        // is built once, though it's far above.
        let rows = to(20. * 1009., cx);
        assert_eq!(rows[0], 1000);
        assert_eq!(rows[1..], (1010..1028).collect::<Vec<_>>());
        assert_eq!(cx.debug_bounds("row-1000").unwrap().top(), px(20.));
        assert_eq!(cx.debug_bounds("row-1010").unwrap().top(), px(40.));
        // The last row in it takes it along, and the next folder comes.
        to(20. * 1049.5, cx);
        assert_eq!(cx.debug_bounds("row-1000").unwrap().top(), px(10.));
        assert_eq!(cx.debug_bounds("row-1050").unwrap().top(), px(30.));
        // A click on the one that stays goes to it, and is a click on it.
        to(20. * 1009., cx);
        let at = cx.debug_bounds("row-1000").unwrap().center();
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(clicked.get(), 1000);
        assert_eq!(held.scroll.offset().y, px(-20. * 1000.));
        assert_eq!(cx.debug_bounds("row-1000").unwrap().top(), px(20.));
        // Past the tree: none of it.
        assert!(to(20. * 10_001., cx).is_empty());
        assert_eq!(cx.debug_bounds("after").unwrap().top(), px(0.));
    }
}
