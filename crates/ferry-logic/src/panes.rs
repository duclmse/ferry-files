//! Panes that share a tab: a tree whose leaves are the panes and whose splits put two parts beside
//! or over each other. Leaves and splits are counted in reading order: left before right, top
//! before bottom, a split before those inside it.

use serde::{Deserialize, Serialize};

/// The least part of a split either half can have.
const LEAST: f32 = 0.05;

/// A pane this many px or less, across or down, is too small to use: nothing makes one.
const TOO_SMALL: f32 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    /// Beside each other.
    Row,
    /// One over the other.
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

impl Side {
    pub fn axis(self) -> Axis {
        match self {
            Side::Left | Side::Right => Axis::Row,
            Side::Up | Side::Down => Axis::Column,
        }
    }

    /// Whether what goes on this side comes first in reading order.
    fn first(self) -> bool {
        matches!(self, Side::Left | Side::Up)
    }

    /// The side of a `w` by `h` rectangle nearest to a point in it: where a tab dropped there goes.
    pub fn nearest(x: f32, y: f32, w: f32, h: f32) -> Side {
        let (x, y) = (x / w.max(1.0), y / h.max(1.0));
        [
            (x, Side::Left),
            (1.0 - x, Side::Right),
            (y, Side::Up),
            (1.0 - y, Side::Down),
        ]
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(Side::Right, |(_, s)| s)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Node<L> {
    Leaf(L),
    Split {
        axis: Axis,
        /// The part of the room `a` has, from 0 to 1.
        share: f32,
        a: Box<Node<L>>,
        b: Box<Node<L>>,
    },
}

/// Where a pane is in its tab, whose sides are 1 long.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// `share` kept where both halves show; a half for one that isn't a number.
pub fn fair(share: f32) -> f32 {
    if share.is_finite() {
        share.clamp(LEAST, 1.0 - LEAST)
    } else {
        0.5
    }
}

impl<L> Node<L> {
    /// `a` with `b` on its `side`, half each.
    pub fn joined(a: Node<L>, b: Node<L>, side: Side) -> Node<L> {
        let (a, b) = if side.first() { (b, a) } else { (a, b) };
        Node::Split {
            axis: side.axis(),
            share: 0.5,
            a: Box::new(a),
            b: Box::new(b),
        }
    }

    pub fn leaves(&self) -> Vec<&L> {
        let mut out = vec![];
        self.each(&mut |l| out.push(l));
        out
    }

    fn each<'a>(&'a self, f: &mut impl FnMut(&'a L)) {
        match self {
            Node::Leaf(l) => f(l),
            Node::Split { a, b, .. } => {
                a.each(f);
                b.each(f);
            }
        }
    }

    pub fn count(&self) -> usize {
        match self {
            Node::Leaf(_) => 1,
            Node::Split { a, b, .. } => a.count() + b.count(),
        }
    }

    /// Puts `new` on the `side` of leaf `at`, the two sharing its room; at the end when there's no
    /// such leaf.
    pub fn insert(self, at: usize, side: Side, new: Node<L>) -> Node<L> {
        match self {
            Node::Leaf(_) => Node::joined(self, new, side),
            Node::Split { axis, share, a, b } => {
                let n = a.count();
                let (a, b) = if at < n {
                    (Box::new(a.insert(at, side, new)), b)
                } else {
                    (a, Box::new(b.insert(at - n, side, new)))
                };
                Node::Split { axis, share, a, b }
            }
        }
    }

    /// The tree with each leaf `f` keeps turned into another; a split left with one half becomes
    /// that half. `None` when nothing is left. `f` is asked in reading order.
    pub fn filter_map<M>(self, f: &mut impl FnMut(L) -> Option<M>) -> Option<Node<M>> {
        match self {
            Node::Leaf(l) => f(l).map(Node::Leaf),
            Node::Split { axis, share, a, b } => match (a.filter_map(f), b.filter_map(f)) {
                (Some(a), Some(b)) => Some(Node::Split {
                    axis,
                    share: fair(share),
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (a, b) => a.or(b),
            },
        }
    }

    /// The tree without leaf `at`, whose room goes to what it shared a split with, and that leaf.
    pub fn remove(self, at: usize) -> (Option<Node<L>>, Option<L>) {
        let (mut i, mut gone) = (0, None);
        let left = self.filter_map(&mut |l| {
            let here = i == at;
            i += 1;
            if here {
                gone = Some(l);
                return None;
            }
            Some(l)
        });
        (left, gone)
    }

    /// The tree with leaf `from` put on the `side` of leaf `to`, sharing its room, and which leaf
    /// it is then; as it was when they're the same one, or either isn't there.
    pub fn moved(self, from: usize, to: usize, side: Side) -> (Node<L>, usize) {
        let n = self.count();
        if from == to || from >= n || to >= n {
            return (self, from);
        }
        let (Some(left), Some(gone)) = self.remove(from) else {
            unreachable!("two leaves, and `from` is one of them");
        };
        let to = to - usize::from(from < to);
        let at = to + usize::from(matches!(side, Side::Right | Side::Down));
        (left.insert(to, side, Node::Leaf(gone)), at)
    }

    /// Each leaf's place, in reading order.
    pub fn places(&self) -> Vec<Place> {
        fn go<L>(n: &Node<L>, p: Place, out: &mut Vec<Place>) {
            match n {
                Node::Leaf(_) => out.push(p),
                Node::Split { axis, share, a, b } => {
                    let s = fair(*share);
                    let (mut one, mut two) = (p, p);
                    match axis {
                        Axis::Row => {
                            one.w = p.w * s;
                            two.x = p.x + one.w;
                            two.w = p.w - one.w;
                        }
                        Axis::Column => {
                            one.h = p.h * s;
                            two.y = p.y + one.h;
                            two.h = p.h - one.h;
                        }
                    }
                    go(a, one, out);
                    go(b, two, out);
                }
            }
        }
        let mut out = vec![];
        let whole = Place {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        };
        go(self, whole, &mut out);
        out
    }

    /// Each leaf's width and height in reading order, in a tab of `room` with `gap` between panes.
    pub fn sizes(&self, room: (f32, f32), gap: f32) -> Vec<(f32, f32)> {
        fn go<L>(n: &Node<L>, (w, h): (f32, f32), gap: f32, out: &mut Vec<(f32, f32)>) {
            match n {
                Node::Leaf(_) => out.push((w, h)),
                Node::Split { axis, share, a, b } => {
                    let s = fair(*share);
                    let (one, two) = match axis {
                        Axis::Row => {
                            let w = (w - gap).max(0.0);
                            ((w * s, h), (w * (1.0 - s), h))
                        }
                        Axis::Column => {
                            let h = (h - gap).max(0.0);
                            ((w, h * s), (w, h * (1.0 - s)))
                        }
                    };
                    go(a, one, gap, out);
                    go(b, two, gap, out);
                }
            }
        }
        let mut out = vec![];
        go(self, room, gap, &mut out);
        out
    }

    /// Whether changing this tree to `new` makes a pane too small to use, in a tab of `room` with
    /// `gap` between panes. One that was already, in a window made smaller since, may stay so.
    pub fn cramps(&self, new: &Node<L>, room: (f32, f32), gap: f32) -> bool
    where
        L: PartialEq,
    {
        // The same size worked out another way can differ a little.
        const NEAR: f32 = 0.5;
        let (was, sizes) = (self.leaves(), self.sizes(room, gap));
        new.leaves()
            .into_iter()
            .zip(new.sizes(room, gap))
            .any(|(l, (w, h))| {
                let old = was.iter().position(|o| *o == l).map(|i| sizes[i]);
                let small = |now: f32, old: Option<f32>| {
                    now <= TOO_SMALL && old.is_none_or(|o| now < o - NEAR)
                };
                small(w, old.map(|o| o.0)) || small(h, old.map(|o| o.1))
            })
    }

    /// The leaf next to leaf `from` on `side`: of those that touch it there, the one level with
    /// its top left corner, or the nearest to it.
    pub fn neighbour(&self, from: usize, side: Side) -> Option<usize> {
        const NEAR: f32 = 1e-3;
        let all = self.places();
        let me = *all.get(from)?;
        // How far a place's edge is from mine, and its start and length along that edge.
        let facts = |p: &Place| match side {
            Side::Left => (me.x - (p.x + p.w), p.y, p.h),
            Side::Right => (p.x - (me.x + me.w), p.y, p.h),
            Side::Up => (me.y - (p.y + p.h), p.x, p.w),
            Side::Down => (p.y - (me.y + me.h), p.x, p.w),
        };
        let (at, long) = match side.axis() {
            Axis::Row => (me.y, me.h),
            Axis::Column => (me.x, me.w),
        };
        all.iter()
            .enumerate()
            .filter(|(i, _)| *i != from)
            .filter_map(|(i, p)| {
                let (gap, start, len) = facts(p);
                let beside = start < at + long - NEAR && start + len > at + NEAR;
                (gap.abs() < NEAR && beside).then_some((i, (start - at).max(0.0)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Split `at`'s share, to read or set.
    pub fn share_mut(&mut self, at: usize) -> Option<&mut f32> {
        fn go<'a, L>(n: &'a mut Node<L>, at: &mut usize) -> Option<&'a mut f32> {
            let Node::Split { share, a, b, .. } = n else {
                return None;
            };
            if *at == 0 {
                return Some(share);
            }
            *at -= 1;
            go(a, at).or_else(|| go(b, at))
        }
        // `go` counts down to 0 only at the split asked for: past the last one it finds none.
        go(self, &mut { at })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 over 2 on the left, 3 on the right.
    fn three() -> Node<u8> {
        Node::Leaf(1)
            .insert(0, Side::Right, Node::Leaf(3))
            .insert(0, Side::Down, Node::Leaf(2))
    }

    #[test]
    fn panes_are_put_on_the_side_asked_for() {
        assert_eq!(three().leaves(), [&1, &2, &3]);
        let t = three().insert(2, Side::Up, Node::Leaf(9));
        assert_eq!(t.leaves(), [&1, &2, &9, &3]);
        let t = three().insert(1, Side::Left, Node::Leaf(9));
        assert_eq!(t.leaves(), [&1, &9, &2, &3]);
        // No such leaf: the last one's room.
        assert_eq!(
            three().insert(40, Side::Right, Node::Leaf(9)).leaves(),
            [&1, &2, &3, &9]
        );
    }

    #[test]
    fn a_pane_taken_away_leaves_its_room_to_its_neighbour() {
        let (left, gone) = three().remove(1);
        let left = left.unwrap();
        assert_eq!(gone, Some(2));
        assert_eq!(left.leaves(), [&1, &3]);
        assert_eq!(left.places()[0].h, 1.0);
        assert_eq!(three().remove(7), (Some(three()), None));
        assert_eq!(Node::Leaf(1).remove(0), (None, Some(1)));
    }

    #[test]
    fn a_pane_moves_to_the_side_of_another() {
        for from in 0..3 {
            for to in 0..3 {
                for side in [Side::Left, Side::Right, Side::Up, Side::Down] {
                    let was: Vec<u8> = three().leaves().into_iter().copied().collect();
                    let (t, at) = three().moved(from, to, side);
                    if from == to {
                        assert_eq!((t, at), (three(), from));
                        continue;
                    }
                    assert_eq!(t.count(), 3);
                    assert_eq!(*t.leaves()[at], was[from]);
                    // What it went beside is what it's now beside, on that side.
                    let beside = t.leaves().iter().position(|l| **l == was[to]).unwrap();
                    assert_eq!(t.neighbour(beside, side), Some(at), "{from} {to} {side:?}");
                }
            }
        }
        assert_eq!(three().moved(0, 9, Side::Up), (three(), 0));
        assert_eq!(three().moved(9, 0, Side::Up), (three(), 9));
        assert_eq!(Node::Leaf(1).moved(0, 0, Side::Up), (Node::Leaf(1), 0));
    }

    #[test]
    fn neighbours_are_the_ones_that_touch() {
        let t = three();
        assert_eq!(t.neighbour(0, Side::Right), Some(2));
        assert_eq!(t.neighbour(1, Side::Right), Some(2));
        assert_eq!(t.neighbour(2, Side::Left), Some(0));
        assert_eq!(t.neighbour(0, Side::Down), Some(1));
        assert_eq!(t.neighbour(1, Side::Up), Some(0));
        assert_eq!(t.neighbour(0, Side::Left), None);
        assert_eq!(t.neighbour(2, Side::Down), None);
        assert_eq!(t.neighbour(9, Side::Down), None);
    }

    #[test]
    fn shares_are_set_by_split_and_kept_fair() {
        let mut t = three();
        *t.share_mut(0).unwrap() = 0.75;
        *t.share_mut(1).unwrap() = 0.25;
        assert!(t.share_mut(2).is_none());
        let p = t.places();
        assert_eq!((p[0].w, p[0].h, p[2].w), (0.75, 0.25, 0.25));
        *t.share_mut(0).unwrap() = f32::NAN;
        assert_eq!(t.places()[2].x, 0.5);
        *t.share_mut(0).unwrap() = -4.0;
        assert_eq!(t.places()[2].x, LEAST);
    }

    #[test]
    fn a_pane_of_100_px_or_less_isnt_made() {
        let one = Node::Leaf(1);
        let two = |side| one.clone().insert(0, side, Node::Leaf(2));
        let (row, col) = (two(Side::Right), two(Side::Down));
        assert_eq!(row.sizes((206.0, 300.0), 6.0), [(100.0, 300.0); 2]);
        assert_eq!(col.sizes((300.0, 206.0), 6.0), [(300.0, 100.0); 2]);
        // Exactly 100 is too small; a little more isn't. Each way on its own.
        assert!(one.cramps(&row, (206.0, 300.0), 6.0));
        assert!(!one.cramps(&row, (208.0, 300.0), 6.0));
        assert!(one.cramps(&col, (300.0, 206.0), 6.0));
        assert!(!one.cramps(&col, (300.0, 208.0), 6.0));
        // Small already, in a window made smaller: what doesn't touch it is still done.
        let mut t = row.clone();
        *t.share_mut(0).unwrap() = 0.1;
        let room = (600.0, 600.0);
        assert!(!t.cramps(&t.clone().insert(1, Side::Down, Node::Leaf(3)), room, 6.0));
        assert!(t.cramps(&t.clone().insert(0, Side::Down, Node::Leaf(3)), room, 6.0));
        // A move counts the room the pane leaves behind.
        assert!(!row.cramps(&row.clone().moved(1, 0, Side::Down).0, (208.0, 300.0), 6.0));
        assert!(row.cramps(&row.clone().moved(1, 0, Side::Down).0, (208.0, 200.0), 6.0));
    }

    #[test]
    fn the_nearest_side_is_where_a_tab_goes() {
        assert_eq!(Side::nearest(10.0, 50.0, 200.0, 100.0), Side::Left);
        assert_eq!(Side::nearest(190.0, 50.0, 200.0, 100.0), Side::Right);
        assert_eq!(Side::nearest(100.0, 5.0, 200.0, 100.0), Side::Up);
        assert_eq!(Side::nearest(100.0, 95.0, 200.0, 100.0), Side::Down);
        // Nothing drawn yet: still an answer.
        Side::nearest(0.0, 0.0, 0.0, 0.0);
    }

    #[test]
    fn a_tree_is_saved_and_read_back() {
        let s = serde_json::to_string(&three()).unwrap();
        assert_eq!(serde_json::from_str::<Node<u8>>(&s).unwrap(), three());
        assert!(s.contains(r#""axis":"row""#), "{s}");
    }
}
