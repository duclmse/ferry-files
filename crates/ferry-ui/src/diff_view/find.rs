//! Find in a diff (⌘F): the lines of every file searched, folded files too, the matches marked,
//! Enter (⌘G) and ⇧Enter (⇧⌘G) going from one to the next and showing it.

use super::*;
use crate::text_field::{FieldEvent, TextField};
use ferry_core::find::FindOpts;
use gpui::{Entity, Subscription, actions};

actions!(
    diff_view,
    [
        FindInDiff,
        FindNextInDiff,
        FindPreviousInDiff,
        CloseDiffFind
    ]
);

pub(super) const CONTEXT: &str = "DiffView";

/// The most matches marked.
const MOST: usize = 10_000;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        crate::keys::key("secondary-f", FindInDiff, Some(CONTEXT), cx),
        crate::keys::key("secondary-g", FindNextInDiff, Some(CONTEXT), cx),
        crate::keys::key("shift-secondary-g", FindPreviousInDiff, Some(CONTEXT), cx),
        crate::keys::key("shift-enter", FindPreviousInDiff, Some(CONTEXT), cx),
        crate::keys::key("escape", CloseDiffFind, Some("DiffView && !TextField"), cx),
    ]);
}

/// A match: its file, its row, and the bytes in the row's text.
pub(super) type Hit = (usize, usize, Range<usize>);

pub(super) struct Find {
    pub on: bool,
    field: Entity<TextField>,
    pub query: Option<String>,
    pub hits: Rc<Vec<Hit>>,
    pub capped: bool,
    pub cur: Option<usize>,
    pub error: Option<String>,
    _sub: Subscription,
}

impl Find {
    pub(super) fn new(cx: &mut Context<DiffView>) -> Self {
        let field = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Find in the changes");
            f.set_bare();
            f
        });
        let sub = cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(text) => {
                if this.find.query.as_deref() == Some(text.as_str()) {
                    this.step_find(false, cx);
                } else {
                    this.search(text.clone(), cx);
                    this.step_find(false, cx);
                }
            }
            FieldEvent::Cancel => this.close_find(cx),
            FieldEvent::Changed(text) => this.search(text.clone(), cx),
        });
        Find {
            on: false,
            field,
            query: None,
            hits: Rc::new(vec![]),
            capped: false,
            cur: None,
            error: None,
            _sub: sub,
        }
    }

    /// Row `r` of file `f`'s matches, and the number of the first among all.
    pub(super) fn on_row(hits: &[Hit], f: usize, r: usize) -> (usize, &[Hit]) {
        let a = hits.partition_point(|h| (h.0, h.1) < (f, r));
        let b = a + hits[a..].partition_point(|h| (h.0, h.1) == (f, r));
        (a, &hits[a..b])
    }
}

/// Where `q` is in the files' lines, in order, at most `MOST`; and whether there were more.
pub(super) fn search_doc(doc: &DiffDoc, q: &str) -> Result<(Vec<Hit>, bool), String> {
    let mut hits = vec![];
    for (f, file) in doc.files.iter().enumerate() {
        for (r, row) in file.rows.iter().enumerate() {
            let Row::Line { text, .. } = row else {
                continue;
            };
            let left = MOST + 1 - hits.len();
            for (a, b) in ferry_core::find::find(text, q, FindOpts::default(), left)? {
                hits.push((f, r, a..b));
            }
            if hits.len() > MOST {
                hits.truncate(MOST);
                return Ok((hits, true));
            }
        }
    }
    Ok((hits, false))
}

impl DiffView {
    pub(super) fn open_find(
        &mut self,
        _: &FindInDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.find.on = true;
        let field = self.find.field.clone();
        window.focus(&field.focus_handle(cx), cx);
        field.update(cx, |f, cx| f.choose_all(cx));
        cx.notify();
    }

    pub(super) fn find_next(&mut self, _: &FindNextInDiff, _: &mut Window, cx: &mut Context<Self>) {
        self.step_find(false, cx);
    }

    pub(super) fn find_previous(
        &mut self,
        _: &FindPreviousInDiff,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_find(true, cx);
    }

    pub(super) fn close_find_key(
        &mut self,
        _: &CloseDiffFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.find.on {
            return cx.propagate();
        }
        self.close_find(cx);
        window.focus(&self.focus, cx);
    }

    pub(super) fn close_find(&mut self, cx: &mut Context<Self>) {
        self.find.on = false;
        self.find.query = None;
        self.find.hits = Rc::new(vec![]);
        self.find.cur = None;
        self.find.error = None;
        self.refocus = true;
        cx.notify();
    }

    /// Searches the changes for `q`, again when the rows change (Whole files).
    pub(super) fn search(&mut self, q: String, cx: &mut Context<Self>) {
        self.find.cur = None;
        self.find.error = None;
        if q.is_empty() {
            self.find.query = None;
            self.find.hits = Rc::new(vec![]);
        } else {
            match search_doc(&self.doc, &q) {
                Ok((hits, capped)) => {
                    self.find.hits = Rc::new(hits);
                    self.find.capped = capped;
                }
                Err(why) => {
                    self.find.hits = Rc::new(vec![]);
                    self.find.error = Some(why);
                }
            }
            self.find.query = Some(q);
        }
        cx.notify();
    }

    /// Goes to the next match (`back`: the previous), unfolding its file, and shows it.
    pub(super) fn step_find(&mut self, back: bool, cx: &mut Context<Self>) {
        let n = self.find.hits.len();
        if n == 0 {
            return;
        }
        let cur = match (self.find.cur, back) {
            (Some(c), false) => (c + 1) % n,
            (Some(c), true) => (c + n - 1) % n,
            (None, false) => 0,
            (None, true) => n - 1,
        };
        self.find.cur = Some(cur);
        let (f, r, _) = self.find.hits[cur].clone();
        if self.folded.remove(&f) {
            self.lay_out();
        }
        if let Some(&i) = self.row_item.get(&(f, r)) {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// The find bar, under the view's bar, while it's open.
    pub(super) fn find_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.find.on {
            return None;
        }
        let t = theme(cx);
        let f = &self.find;
        let count = match (&f.error, &f.query, f.hits.len(), f.cur) {
            (Some(why), ..) => why.clone(),
            (_, None, ..) => String::new(),
            (_, Some(_), 0, _) => "No matches".into(),
            (_, _, n, Some(c)) => format!("{} of {n}{}", c + 1, if f.capped { "+" } else { "" }),
            (_, _, n, None) => format!("{n}{} matches", if f.capped { "+" } else { "" }),
        };
        let some = !f.hits.is_empty();
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .h(px(32.))
                .border_b_1()
                .border_color(t.line)
                .child(icon(Icon::Search, t.muted))
                .child(div().flex_1().min_w_0().child(f.field.clone()))
                .child(div().text_xs().text_color(t.muted).child(count))
                .child(icon_button(
                    "diff-find-prev",
                    Icon::Up,
                    "Previous match (⇧↩)",
                    some,
                    t,
                    cx.listener(|this, _, _, cx| this.step_find(true, cx)),
                ))
                .child(icon_button(
                    "diff-find-next",
                    Icon::Down,
                    "Next match (↩)",
                    some,
                    t,
                    cx.listener(|this, _, _, cx| this.step_find(false, cx)),
                ))
                .child(icon_button(
                    "diff-find-close",
                    Icon::Close,
                    "Close (esc)",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.close_find(cx)),
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferry_core::diff::lines;

    #[test]
    fn matches_are_found_in_every_file_in_order() {
        let d = DiffDoc::of_diff("a.txt", lines("Apple\npear\n", "apple pie\npear\n"));
        let (hits, capped) = search_doc(&d, "apple").unwrap();
        assert!(!capped);
        let rows: Vec<usize> = hits.iter().map(|h| h.1).collect();
        assert_eq!(rows.len(), 2);
        assert!(rows.windows(2).all(|w| w[0] <= w[1]));
        let (first, on) = Find::on_row(&hits, 0, rows[1]);
        assert_eq!((first, on.len()), (1, 1));
    }
}
