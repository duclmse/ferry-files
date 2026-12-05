//! Parts that are dragged to resize: the edge to drag, and the size it leaves, kept in
//! `Prefs::sizes` by the part's key and saved when the edge is let go.
//!
//! Every `on_drag_move` listener for a type hears every drag of that type, wherever the pointer
//! is, so each part's listener checks the edge's key before it changes anything.

use gpui::{div, prelude::*, px, App, Bounds, DragMoveEvent, Pixels, Point, Stateful, Window};

gpui::actions!(ferry, [Remember]);

/// The edge being dragged: which part it resizes.
#[derive(Clone, Copy)]
pub struct Edge(pub &'static str);

/// Where the part sits in the element that listens for its edge, and so how a pointer
/// position becomes its size.
#[derive(Clone, Copy)]
pub enum From {
    /// A column on the left: its width.
    Left,
    /// A strip along the bottom: its height.
    Bottom,
    /// The first of two parts side by side: its share of the width, 0 to 1.
    Share,
}

/// A part that can be resized: its key in `Prefs::sizes`, its side, the least it can be and
/// the least it leaves the rest (px; for `Share`, each side's least, px).
#[derive(Clone, Copy)]
pub struct Part {
    pub key: &'static str,
    pub from: From,
    pub min: f32,
    pub rest: f32,
}

/// The part's size: as last dragged, else `default`.
pub fn size(key: &str, default: f32, cx: &App) -> f32 {
    dragged(key, cx).unwrap_or(default)
}

/// The part's size, if it has been dragged.
pub fn dragged(key: &str, cx: &App) -> Option<f32> {
    crate::settings::prefs_ref(cx).sizes.get(key).copied()
}

/// The size for a pointer at `at` in `bounds`, kept where both the part and the rest stay
/// usable.
pub fn measure(part: &Part, bounds: Bounds<Pixels>, at: Point<Pixels>) -> f32 {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let fit = |v: f32, room: f32| v.min(room - part.rest).max(part.min);
    match part.from {
        From::Left => fit(f32::from(at.x - bounds.left()), w),
        From::Bottom => fit(f32::from(bounds.bottom() - at.y), h),
        From::Share => {
            if w <= 0. {
                return 0.5;
            }
            let lo = (part.min / w).min(0.5);
            (f32::from(at.x - bounds.left()) / w).clamp(lo, 1. - lo)
        }
    }
}

/// The listener for the element the part's edge is dragged across: it follows the pointer.
pub fn follow(part: Part) -> impl Fn(&DragMoveEvent<Edge>, &mut Window, &mut App) + 'static {
    move |e, window, cx| {
        if e.drag(cx).0 != part.key {
            return;
        }
        let v = measure(&part, e.bounds, e.event.position);
        let mut p = crate::settings::prefs(cx);
        if p.sizes.get(part.key) != Some(&v) {
            p.sizes.insert(part.key.to_string(), v);
            cx.set_global(p);
            window.refresh();
        }
    }
}

/// The listener for the edge let go: the sizes are saved with the rest of what's remembered.
pub fn done(_: &Edge, window: &mut Window, cx: &mut App) {
    window.dispatch_action(Box::new(Remember), cx);
}

/// The edge to drag, laid over the part's side (`From::Left`: its right edge, and so on).
/// `Share` gives a handle for the gap between the two parts, to put between them.
pub fn edge(part: &Part) -> Stateful<gpui::Div> {
    let key = part.key;
    let d = div().id(("edge", key_id(key))).flex_none();
    let d = match part.from {
        From::Left => d
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(6.))
            .cursor_col_resize(),
        From::Bottom => d
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .h(px(6.))
            .cursor_row_resize(),
        From::Share => d
            .h_full()
            .w(px(crate::theme::size::inset()))
            .cursor_col_resize(),
    };
    with_tip(d)
        .on_drag(Edge(key), |_, _, _, cx| cx.new(|_| gpui::Empty))
        .on_click(move |ev, window, cx| {
            if ev.click_count() < 2 {
                return;
            }
            let mut p = crate::settings::prefs(cx);
            if p.sizes.remove(key).is_some() {
                cx.set_global(p);
                window.dispatch_action(Box::new(Remember), cx);
                window.refresh();
            }
        })
}

/// An edge's tooltip: how to drag it, and that a double-click puts its own size back.
pub fn with_tip(d: Stateful<gpui::Div>) -> Stateful<gpui::Div> {
    d.tooltip(|_, cx| {
        crate::widgets::Tip::view(
            "Drag to resize; double-click for the size it started at".into(),
            cx,
        )
    })
}

/// A column on the left (`From::Left`) at its dragged width, or `default`, with its edge over
/// its right side: `content` fills it. The edge is outside the content, so it doesn't scroll
/// away with a list.
pub fn column(part: &Part, default: f32, content: impl IntoElement, cx: &App) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .h_full()
        .w(px(size(part.key, default, cx)))
        .child(content)
        .child(edge(part))
}

/// A number for the element id, from the key.
fn key_id(key: &str) -> usize {
    key.bytes()
        .fold(5381usize, |h, b| h.wrapping_mul(33) ^ b as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    fn b() -> Bounds<Pixels> {
        Bounds::new(point(px(100.), px(0.)), size(px(1000.), px(600.)))
    }

    #[test]
    fn a_column_keeps_its_least_and_leaves_the_rest_theirs() {
        let left = Part {
            key: "a",
            from: From::Left,
            min: 150.,
            rest: 300.,
        };
        assert_eq!(measure(&left, b(), point(px(400.), px(0.))), 300.);
        assert_eq!(measure(&left, b(), point(px(150.), px(0.))), 150.);
        assert_eq!(measure(&left, b(), point(px(1050.), px(0.))), 700.);
    }

    #[test]
    fn a_strip_is_measured_from_the_bottom() {
        let p = Part {
            key: "t",
            from: From::Bottom,
            min: 80.,
            rest: 120.,
        };
        assert_eq!(measure(&p, b(), point(px(0.), px(400.))), 200.);
        assert_eq!(measure(&p, b(), point(px(0.), px(590.))), 80.);
        assert_eq!(measure(&p, b(), point(px(0.), px(10.))), 480.);
    }

    #[test]
    fn a_share_stays_between_each_sides_least() {
        let p = Part {
            key: "s",
            from: From::Share,
            min: 250.,
            rest: 0.,
        };
        assert_eq!(measure(&p, b(), point(px(600.), px(0.))), 0.5);
        assert_eq!(measure(&p, b(), point(px(110.), px(0.))), 0.25);
        assert_eq!(measure(&p, b(), point(px(1090.), px(0.))), 0.75);
    }
}
