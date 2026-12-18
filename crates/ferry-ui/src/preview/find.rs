//! Finding in the text preview: the find bar (⌘F), its options, the matches marked on their
//! lines, and going from one to the next. Only the text read so far is searched; more is searched
//! as it's read.

use super::*;
use crate::text_field::{FieldEvent, TextField};
use ferry_core::find::FindOpts;
use gpui::{actions, Entity, Focusable, ScrollStrategy, Subscription};

actions!(
    preview_text,
    [
        FindInText,
        FindNextInText,
        FindPreviousInText,
        CloseTextFind
    ]
);

const CONTEXT: &str = "PreviewText";
/// Where the text has the keys and no text field does (the find field takes its own).
const KEYS: &str = "PreviewText && !TextField";

/// The most matches marked.
const MOST: usize = 10_000;
/// How long typing in the find field waits before it searches.
const TYPING_MS: u64 = 200;

pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        crate::keys::key("secondary-f", FindInText, Some(CONTEXT), cx),
        crate::keys::key("secondary-g", FindNextInText, Some(CONTEXT), cx),
        crate::keys::key("shift-secondary-g", FindPreviousInText, Some(CONTEXT), cx),
        crate::keys::key("shift-enter", FindPreviousInText, Some(CONTEXT), cx),
        crate::keys::key("escape", CloseTextFind, Some(KEYS), cx),
    ]);
}

/// The find bar's state.
pub(crate) struct TextFind {
    on: bool,
    field: Entity<TextField>,
    opts: FindOpts,
    /// What the matches are of; None when nothing was searched.
    query: Option<String>,
    /// The matches, in order: the line and the bytes in it.
    hits: Vec<(usize, Range<usize>)>,
    /// There were more than `MOST`.
    capped: bool,
    /// The match gone to.
    cur: Option<usize>,
    error: Option<String>,
    /// Counts searches, so a slow one's matches are dropped; and keys typed.
    gen: u64,
    typing: u64,
    _sub: Subscription,
}

impl TextFind {
    pub(crate) fn new(cx: &mut Context<Preview>) -> Self {
        let field = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Find in the text");
            f.set_bare();
            f
        });
        let sub = cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(text) => {
                if this.find.query.as_deref() == Some(text.as_str()) {
                    this.step_find(1, cx);
                } else {
                    this.search_text(text.clone(), true, cx);
                }
            }
            FieldEvent::Cancel => this.close_find(cx),
            FieldEvent::Changed(text) => this.typed_find(text.clone(), cx),
        });
        TextFind {
            on: false,
            field,
            opts: FindOpts::default(),
            query: None,
            hits: vec![],
            capped: false,
            cur: None,
            error: None,
            gen: 0,
            typing: 0,
            _sub: sub,
        }
    }

    pub(crate) fn is_on(&self) -> bool {
        self.on
    }

    /// The match gone to, by its number among all.
    pub(crate) fn current(&self) -> Option<usize> {
        self.cur
    }

    /// Forgets the matches (another file is shown), keeping what was searched for, to search
    /// the next file's text for it.
    pub(crate) fn forget_hits(&mut self) {
        self.gen += 1;
        self.hits.clear();
        self.capped = false;
        self.cur = None;
        self.error = None;
    }

    /// Line `i`'s matches, and the number of the first of them among all.
    pub(crate) fn on_line(&self, i: usize) -> (usize, &[(usize, Range<usize>)]) {
        let a = self.hits.partition_point(|h| h.0 < i);
        let b = a + self.hits[a..].partition_point(|h| h.0 == i);
        (a, &self.hits[a..b])
    }

    /// "3 of 17", "No matches", or nothing before a search.
    fn count_text(&self) -> Option<String> {
        self.query.as_ref()?;
        let more = if self.capped { "+" } else { "" };
        Some(match (self.hits.len(), self.cur) {
            (0, _) => "No matches".into(),
            (n, Some(c)) => format!("{} of {n}{more}", c + 1),
            (n, None) => format!("{n}{more} matches"),
        })
    }
}

/// A match: its line, and the bytes in it.
type Hit = (usize, Range<usize>);

/// Where `q` is in `lines`, as (line, bytes in it), at most `MOST`; and whether there were more.
/// A match running over the end of a line is marked to its end.
pub(crate) fn find_in_lines(
    lines: &[SharedString],
    q: &str,
    o: FindOpts,
) -> Result<(Vec<Hit>, bool), String> {
    let mut all = String::new();
    let mut starts = Vec::with_capacity(lines.len());
    for l in lines {
        starts.push(all.len());
        all.push_str(l);
        all.push('\n');
    }
    let found = ferry_core::find::find(&all, q, o, MOST + 1)?;
    let capped = found.len() > MOST;
    let hits = found
        .into_iter()
        .take(MOST)
        .filter_map(|(a, b)| {
            let line = starts.partition_point(|&s| s <= a).checked_sub(1)?;
            let start = starts[line];
            let end = (b - start).min(lines[line].len());
            (a - start < end).then(|| (line, a - start..end))
        })
        .collect();
    Ok((hits, capped))
}

impl Preview {
    /// Opens the find bar and gives it the keys.
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.shown, Shown::Text { .. }) {
            return cx.propagate();
        }
        self.find.on = true;
        let field = self.find.field.clone();
        window.focus(&field.focus_handle(cx), cx);
        field.update(cx, |f, cx| f.choose_all(cx));
        let text = field.read(cx).text().to_string();
        if self.find.query.is_none() && !text.is_empty() {
            self.search_text(text, true, cx);
        }
        cx.notify();
    }

    /// Closes the find bar and its marks, and gives the keys back to the text.
    pub(super) fn close_find(&mut self, cx: &mut Context<Self>) {
        self.find.on = false;
        self.clear_find();
        self.find.typing += 1;
        self.refocus_text = true;
        cx.notify();
    }

    pub(super) fn clear_find(&mut self) {
        self.find.forget_hits();
        self.find.query = None;
    }

    /// Typed in the find field: searches once the typing stops.
    fn typed_find(&mut self, text: String, cx: &mut Context<Self>) {
        self.find.typing += 1;
        let stamp = self.find.typing;
        if text.is_empty() {
            self.clear_find();
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(TYPING_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find.typing == stamp && this.find.on {
                    this.search_text(text, true, cx);
                }
            });
        })
        .detach();
    }

    fn set_find_opt(&mut self, flip: fn(&mut FindOpts), cx: &mut Context<Self>) {
        flip(&mut self.find.opts);
        let text = self.find.field.read(cx).text().to_string();
        if !text.is_empty() {
            self.search_text(text, true, cx);
        }
        cx.notify();
    }

    /// Searches again, as more text was read or another file is shown: the match gone to stays
    /// the one it was, if it's still there.
    pub(super) fn find_again(&mut self, cx: &mut Context<Self>) {
        if let Some(q) = self.find.query.clone() {
            self.search_text(q, false, cx);
        }
    }

    /// Finds `q` in the lines read so far (off the UI thread); `go`: then goes to the first match
    /// from the top line in view.
    fn search_text(&mut self, q: String, go: bool, cx: &mut Context<Self>) {
        let Shown::Text { lines, .. } = &self.shown else {
            return;
        };
        let lines: Vec<SharedString> = lines.iter().map(|l| l.0.clone()).collect();
        let was = self
            .find
            .cur
            .and_then(|c| self.find.hits.get(c))
            .map(|h| (h.0, h.1.start));
        self.find.gen += 1;
        let stamp = self.find.gen;
        let o = self.find.opts;
        let top = self.top_line(cx);
        cx.spawn(async move |this, cx| {
            let q2 = q.clone();
            let found = cx
                .background_executor()
                .spawn(async move { find_in_lines(&lines, &q2, o) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find.gen != stamp {
                    return;
                }
                match found {
                    Ok((hits, capped)) => {
                        this.find.query = Some(q);
                        this.find.error = None;
                        this.find.hits = hits;
                        this.find.capped = capped;
                        this.find.cur = was.and_then(|w| {
                            this.find.hits.iter().position(|h| (h.0, h.1.start) == w)
                        });
                        if go && !this.find.hits.is_empty() {
                            let k = this.find.hits.partition_point(|h| h.0 < top);
                            this.goto_find(k % this.find.hits.len(), cx);
                        }
                    }
                    Err(e) => {
                        this.find.query = None;
                        this.find.hits.clear();
                        this.find.cur = None;
                        this.find.error = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The first line in view.
    fn top_line(&self, cx: &gpui::App) -> usize {
        if crate::settings::prefs_ref(cx).wrap_text {
            self.wrapped.logical_scroll_top().item_ix
        } else {
            let h = self.lines_scroll.0.borrow();
            let y: f32 = -f32::from(h.base_handle.offset().y);
            (y / LINE_H).max(0.0) as usize
        }
    }

    /// Goes to the next or previous match, round past the ends.
    pub(super) fn step_find(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.find.hits.len();
        if n == 0 {
            return;
        }
        let k = match self.find.cur {
            Some(c) => (c as isize + by).rem_euclid(n as isize) as usize,
            None => {
                let first = {
                    let top = self.top_line(cx);
                    self.find.hits.partition_point(|h| h.0 < top) % n
                };
                if by > 0 {
                    first
                } else {
                    (first + n - 1) % n
                }
            }
        };
        self.goto_find(k, cx);
    }

    /// Goes to match `k`: its line is brought into view.
    fn goto_find(&mut self, k: usize, cx: &mut Context<Self>) {
        let Some((line, _)) = self.find.hits.get(k) else {
            return;
        };
        self.find.cur = Some(k);
        if crate::settings::prefs_ref(cx).wrap_text {
            self.wrapped.scroll_to_reveal_item(*line);
        } else {
            self.lines_scroll
                .scroll_to_item(*line, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// The find bar, over the text, when it's open.
    pub(super) fn find_bar(
        &self,
        t: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.find.on {
            return None;
        }
        let o = self.find.opts;
        let opt = |id: &'static str,
                   glyph: &'static str,
                   label: &'static str,
                   on: bool,
                   flip: fn(&mut FindOpts),
                   cx: &mut Context<Self>|
         -> AnyElement {
            crate::widgets::toggle_button(
                id,
                glyph,
                label,
                on,
                t,
                cx.listener(move |this, _, _, cx| this.set_find_opt(flip, cx)),
            )
            .into_any_element()
        };
        let any = !self.find.hits.is_empty();
        let mac = |m: &'static str, o: &'static str| if cfg!(target_os = "macos") { m } else { o };
        Some(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1()
                .px_1()
                .py_1()
                .border_b_1()
                .border_color(t.line)
                .child(
                    crate::widgets::search_box(
                        &self.find.field,
                        self.find.error.is_some(),
                        window,
                        cx,
                    )
                    .flex_1()
                    .min_w(px(100.))
                    .child(opt(
                        "text-case",
                        "Aa",
                        "Match case",
                        o.case,
                        |o| o.case = !o.case,
                        cx,
                    ))
                    .child(opt(
                        "text-word",
                        "ab",
                        "Match whole word",
                        o.word,
                        |o| o.word = !o.word,
                        cx,
                    ))
                    .child(opt(
                        "text-regex",
                        ".*",
                        "Use regular expression",
                        o.regex,
                        |o| o.regex = !o.regex,
                        cx,
                    )),
                )
                .children(
                    self.find
                        .count_text()
                        .map(|c| div().text_xs().text_color(t.muted).flex_none().child(c)),
                )
                .child(crate::widgets::prev_next_stacked(
                    "text-hits",
                    (Icon::Up, Icon::Down),
                    (
                        mac("Previous match (⇧Enter)", "Previous match (Shift+Enter)"),
                        "Next match (Enter)",
                    ),
                    (any, any),
                    t,
                    cx.listener(|this, _, _, cx| this.step_find(-1, cx)),
                    cx.listener(|this, _, _, cx| this.step_find(1, cx)),
                ))
                .child(crate::widgets::icon_button(
                    "text-find-close",
                    Icon::Close,
                    "Close find (Esc)",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.close_find(cx)),
                ))
                .when_some(self.find.error.clone(), |d, e| {
                    d.child(
                        div()
                            .w_full()
                            .px_1()
                            .text_xs()
                            .text_color(t.danger)
                            .child(e),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_are_found_on_their_lines() {
        let lines: Vec<SharedString> = vec!["one two".into(), "".into(), "Two three two".into()];
        let (hits, capped) = find_in_lines(&lines, "two", FindOpts::default()).unwrap();
        assert!(!capped);
        assert_eq!(hits, [(0, 4..7), (2, 0..3), (2, 10..13)]);
        let case = FindOpts {
            case: true,
            ..Default::default()
        };
        let (hits, _) = find_in_lines(&lines, "two", case).unwrap();
        assert_eq!(hits.len(), 2);
        // Over the end of a line: marked to its end.
        let re = FindOpts {
            regex: true,
            ..Default::default()
        };
        let (hits, _) = find_in_lines(&lines, r"two\n", re).unwrap();
        assert_eq!(hits, [(0, 4..7), (2, 10..13)]);
        assert!(find_in_lines(&lines, "(", re).is_err());
    }
}
