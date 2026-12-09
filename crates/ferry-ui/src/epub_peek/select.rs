//! Pointing in the chapter: selecting text, following links, copying.

use super::*;

impl EpubPeek {
    /// The place in the text at `pos`: exactly under it, or (`near`) in the closest paragraph.
    pub(super) fn at_point(&self, pos: Point<Pixels>, near: bool) -> Option<(At, bool)> {
        let spots = self.spots.borrow();
        let mut best: Option<(f32, usize)> = None;
        for (&u, (b, _)) in spots.iter() {
            if b.contains(&pos) {
                best = Some((0., u));
                break;
            }
            let d = if pos.y < b.top() {
                f32::from(b.top() - pos.y)
            } else {
                f32::from((pos.y - b.bottom()).max(px(0.)))
            };
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, u));
            }
        }
        let (d, u) = best?;
        if d > 0. && !near {
            return None;
        }
        let (_, layout) = spots.get(&u)?;
        Some(match layout.index_for_position(pos) {
            Ok(i) => ((u, i), true),
            Err(i) => ((u, i), false),
        })
    }

    pub(super) fn press(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let hit = self.at_point(pos, false);
        self.sel = hit.map(|(a, _)| Sel {
            anchor: a,
            focus: a,
        });
        let link = hit
            .filter(|h| h.1)
            .and_then(|((u, i), _)| self.link_of(u, i));
        self.dragging = hit.map(|_| link);
        self.pressed = Some(pos);
        cx.notify();
    }

    pub(super) fn link_of(&self, u: usize, i: usize) -> Option<String> {
        let Some(Ok(doc)) = &self.text else {
            return None;
        };
        link_at(doc.para(u)?, i).map(str::to_string)
    }

    pub(super) fn moved(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if self.dragging.is_some() {
            let at = self.at_point(pos, true).map(|h| h.0);
            if let (Some(sel), Some(at)) = (self.sel.as_mut(), at) {
                if sel.focus != at {
                    sel.focus = at;
                    cx.notify();
                }
            }
            return;
        }
        let over = self
            .at_point(pos, false)
            .is_some_and(|((u, i), exact)| exact && self.link_of(u, i).is_some());
        if over != self.over_link {
            self.over_link = over;
            cx.notify();
        }
    }

    pub(super) fn release(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(link) = self.dragging.take() else {
            return;
        };
        let still = self.pressed.take().is_some_and(|p| still_click(p, pos));
        // A click on a link follows it, even when the mouse slipped and selected a letter.
        if let Some(href) = link.filter(|_| still) {
            self.sel = None;
            self.follow(&href, cx);
        } else if self.sel.is_some_and(|s| s.is_empty()) {
            self.sel = None;
        }
        cx.notify();
    }

    pub(super) fn copy(&mut self, cx: &mut Context<Self>) {
        if let (Some(sel), Some(Ok(doc))) = (self.sel, &self.text) {
            if !sel.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(doc.selected(sel)));
            }
        }
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        if let Some(Ok(doc)) = &self.text {
            self.sel = doc.end().map(|end| Sel {
                anchor: (0, 0),
                focus: end,
            });
            cx.notify();
        }
    }
}
