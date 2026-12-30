//! Find in the book: searching every chapter, the marks on the one shown, and the find panel.

use super::*;
use crate::scrollbar::WheelOnAxis;

impl EpubPeek {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = true;
        self.info_open = false;
        window.focus(&self.find.focus_handle(cx), cx);
        cx.notify();
    }

    /// Finds what Find in folder found, and goes to that match of its chapter.
    pub fn look(&mut self, look: &crate::find_in::Look, cx: &mut Context<Self>) {
        let ferry_core::find_in::Place::Chapter { path, .. } = &look.place else {
            return;
        };
        self.finding = true;
        self.info_open = false;
        self.opts = (look.opts.case, look.opts.word, look.opts.regex);
        self.find.update(cx, |f, cx| f.set_text(&look.text, cx));
        self.search(look.text.clone(), cx);
        self.look = Some((path.clone(), look.nth));
    }

    /// Goes to the match `look` asked for, once the chapters are read and it's found.
    pub(super) fn land(&mut self, cx: &mut Context<Self>) {
        if self.chapters.is_empty() || self.searching {
            return;
        }
        let (Some((path, nth)), Some(Ok(found))) = (self.look.take(), &self.found) else {
            return;
        };
        match found.hits.iter().find(|h| h.path == path && h.count > 0) {
            Some(h) => self.pick(path, nth.min(h.count - 1), cx),
            None => {
                let i = self.chapters.iter().position(|c| c.path == path);
                self.show(i, cx);
            }
        }
    }

    /// Hides the Find panel, and the marks with it.
    pub(super) fn close_find(&mut self, cx: &mut Context<Self>) {
        self.finding = false;
        self.hit = None;
        cx.notify();
    }

    /// Searches the book for `text`. A search still running when another starts is let go:
    /// only the last one's results show.
    pub(super) fn search(&mut self, text: String, cx: &mut Context<Self>) {
        self.asked_find += 1;
        let n = self.asked_find;
        self.hit = None;
        self.look = None;
        if text.trim().is_empty() {
            self.query = None;
            self.found = None;
            self.searching = false;
            cx.notify();
            return;
        }
        self.searching = true;
        cx.notify();
        let q = query_of(text, self.opts);
        let (dev, path, size) = (self.dev.clone(), self.path.clone(), self.size);
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { peek::find(&dev, &path, size, &q).map(|f| (q, f)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked_find != n {
                    return;
                }
                this.searching = false;
                match got {
                    Ok((q, f)) => {
                        this.query = Some(q);
                        this.found = Some(Ok(f));
                        this.land(cx);
                    }
                    Err(e) => {
                        this.query = None;
                        this.found = Some(Err(e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows match `k` of the chapter at `path`, reading that chapter first if need be.
    pub(super) fn pick(&mut self, path: String, k: usize, cx: &mut Context<Self>) {
        let Some(i) = self.chapters.iter().position(|c| c.path == path) else {
            return;
        };
        self.hit = Some((path.clone(), k));
        let e = self.extra.entry(path).or_default();
        *e = (*e).max(extra_for(k));
        if self.at == Some(i) && matches!(self.text, Some(Ok(_))) {
            self.scroll_to_hit();
            cx.notify();
        } else {
            self.show(Some(i), cx);
            // After `show`, which clears it: the chapter asked for is the one it's for.
            self.to_hit = true;
        }
    }

    /// The marks in each unit of the chapter shown: the byte ranges of the matches.
    /// Found again only when the chapter or the search changed, not on every render.
    pub(super) fn marks(&self, doc: &Doc) -> Rc<Marks> {
        let Some(q) = self.query.as_ref().filter(|_| self.finding) else {
            return Rc::new(Marks::default());
        };
        let key = MarksKey {
            asked: self.asked,
            find: q.find.clone(),
            opts: (q.match_case, q.whole_word, q.regex),
        };
        let mut cache = self.marks.borrow_mut();
        if let Some((k, m)) = cache.as_ref()
            && *k == key
        {
            return m.clone();
        }
        let re = Book::regex(q).ok().flatten();
        let m = Rc::new(Marks::of(doc, |t| match_ranges(q, re.as_ref(), t)));
        *cache = Some((key, m.clone()));
        m
    }

    /// Scrolls the chapter shown to the block holding the picked match.
    pub(super) fn scroll_to_hit(&self) {
        let (Some((_, k)), Some(Ok(doc))) = (&self.hit, &self.text) else {
            return;
        };
        if let Some(u) = self.marks(doc).unit_of(*k) {
            self.scroll_to_block(doc.units[u].0);
        }
    }

    /// The Find panel: the box, what was found, and the matches by chapter.
    pub(super) fn find_panel(
        &self,
        t: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let bad = matches!(self.found, Some(Err(_))) && !self.searching;
        let status = match (&self.found, self.searching) {
            (_, true) => Some(("Searching…".to_string(), false)),
            (None, false) => None,
            (Some(Err(e)), false) => Some((e.clone(), true)),
            (Some(Ok(f)), false) if f.total == 0 => Some(("No matches.".to_string(), false)),
            (Some(Ok(f)), false) => {
                let at = self.hit.as_ref().and_then(|(p, k)| f.ordinal(p, *k));
                let n = f.hits.len();
                Some((
                    format!(
                        "{} in {n} {}",
                        count_label(at, f.total),
                        if n == 1 { "chapter" } else { "chapters" }
                    ),
                    false,
                ))
            }
        };
        let has = matches!(&self.found, Some(Ok(f)) if f.total > 0);
        let skipped = match &self.found {
            Some(Ok(f)) if !f.skipped.is_empty() => Some(format!(
                "Couldn't search {}: its text is broken.",
                f.skipped.join(", ")
            )),
            _ => None,
        };
        let bold = HighlightStyle {
            font_weight: Some(gpui::FontWeight::BOLD),
            color: Some(t.text.into()),
            ..Default::default()
        };
        let mut n = 0usize;
        let hits = match &self.found {
            Some(Ok(f)) => f.hits.clone(),
            _ => vec![],
        };
        let list = div()
            .id("epub-hits")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .wheel_on_axis()
            .px_1()
            .pb_2()
            .children(hits.into_iter().map(|h| {
                let extra = self.extra.get(&h.path).copied().unwrap_or(0);
                let upto = shown(extra, h.snippets.len());
                let more = h.count.saturating_sub(h.snippets.len());
                let listed_more = h.snippets.len() - upto;
                let key = h.path.clone();
                let label = if h.label.is_empty() {
                    h.path.clone()
                } else {
                    h.label.clone()
                };
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .px_2()
                            .pt_2()
                            .pb_0p5()
                            .text_xs()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(label),
                            )
                            .child(div().text_color(t.muted).child(h.count.to_string())),
                    )
                    .children(h.snippets.iter().enumerate().take(upto).map(|(k, sn)| {
                        n += 1;
                        let on = self
                            .hit
                            .as_ref()
                            .is_some_and(|(p, j)| *p == h.path && *j == k);
                        let text = format!("{}{}{}", sn.before, sn.text, sn.after);
                        let at = sn.before.len()..sn.before.len() + sn.text.len();
                        let path = h.path.clone();
                        div()
                            .id(("epub-hit", n))
                            .px_2()
                            .py_0p5()
                            .rounded(crate::theme::size::r6())
                            .text_xs()
                            .text_color(t.muted)
                            .when(on, |d| d.bg(t.selected))
                            .hover(|s| s.bg(t.hover))
                            .child(crate::books::prose(text).with_highlights([(at, bold)]))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.pick(path.clone(), k, cx)),
                            )
                    }))
                    .when(listed_more > 0, |d| {
                        d.child(
                            div()
                                .id(("epub-more", n))
                                .px_2()
                                .py_0p5()
                                .rounded(crate::theme::size::r6())
                                .text_xs()
                                .text_color(t.accent)
                                .cursor_pointer()
                                .hover(|s| s.bg(t.hover))
                                .child(format!("Show {} more", listed_more.min(SHOWN)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    *this.extra.entry(key.clone()).or_default() += SHOWN;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(listed_more == 0 && more > 0, |d| {
                        d.child(
                            div()
                                .px_2()
                                .text_xs()
                                .text_color(t.subtle)
                                .child(format!("and {more} more")),
                        )
                    })
            }))
            .scrollbars();
        div()
            .size_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(t.line)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                match (k.key.as_str(), k.modifiers.shift) {
                    ("enter", true) | ("up", false) => this.step(-1, cx),
                    ("down", false) => this.step(1, cx),
                    _ => {}
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .child(
                        crate::widgets::search_box(&self.find, bad, window, cx)
                            .flex_1()
                            .min_w_0()
                            .child(toggle_button(
                                "epub-case",
                                "Aa",
                                "Match case",
                                self.opts.0,
                                t,
                                cx.listener(|this, _, _, cx| this.toggle(0, cx)),
                            ))
                            .child(toggle_button(
                                "epub-word",
                                "ab",
                                "Match whole word",
                                self.opts.1,
                                t,
                                cx.listener(|this, _, _, cx| this.toggle(1, cx)),
                            ))
                            .child(toggle_button(
                                "epub-regex",
                                ".*",
                                "Use regular expression",
                                self.opts.2,
                                t,
                                cx.listener(|this, _, _, cx| this.toggle(2, cx)),
                            )),
                    )
                    .child(crate::widgets::prev_next_stacked(
                        "epub-find-steps",
                        (Icon::Up, Icon::Down),
                        ("Previous match", "Next match"),
                        (has, has),
                        t,
                        cx.listener(|this, _, _, cx| this.step(-1, cx)),
                        cx.listener(|this, _, _, cx| this.step(1, cx)),
                    ))
                    .child(icon_button(
                        "epub-find-close",
                        Icon::Close,
                        "Close Find",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.close_find(cx)),
                    )),
            )
            .when_some(status, |d, (s, bad)| {
                d.child(
                    div()
                        .px_3()
                        .text_xs()
                        .text_color(if bad { t.danger } else { t.muted })
                        .child(s),
                )
            })
            .when_some(skipped, |d, s| {
                d.child(div().px_3().text_xs().text_color(t.warn).child(s))
            })
            .child(list)
    }
}

/// What `Marks` were made from: the chapter shown (`asked` counts each one shown), and the
/// words and options of the search.
#[derive(Clone, PartialEq)]
pub(super) struct MarksKey {
    pub(super) asked: u64,
    pub(super) find: String,
    pub(super) opts: (bool, bool, bool),
}

/// The matches in each unit of a chapter (byte ranges), and how many matches come before each
/// unit, so a unit knows which of the chapter's matches are its own without counting them.
#[derive(Default, PartialEq, Debug)]
pub(super) struct Marks {
    pub(super) per_unit: Vec<Vec<(usize, usize)>>,
    pub(super) before: Vec<usize>,
}

impl Marks {
    pub(super) fn of(doc: &Doc, ranges: impl Fn(&str) -> Vec<(usize, usize)>) -> Marks {
        let mut marks = Marks::default();
        let mut n = 0;
        for u in 0..doc.units.len() {
            let m = ranges(doc.text(u));
            marks.before.push(n);
            n += m.len();
            marks.per_unit.push(m);
        }
        marks
    }

    /// The unit holding the chapter's match number `k`.
    pub(super) fn unit_of(&self, k: usize) -> Option<usize> {
        let b = self.before.partition_point(|&n| n <= k).checked_sub(1)?;
        (k < self.before[b] + self.per_unit[b].len()).then_some(b)
    }
}

/// How many of a chapter's matches the list shows to start with, and how many more each
/// "Show more" adds.
pub(super) const SHOWN: usize = 100;

/// Matches shown of a chapter that has `have` listed, `extra` asked for.
pub(super) fn shown(extra: usize, have: usize) -> usize {
    (SHOWN + extra).min(have)
}

/// What to ask for so that match `k` is listed.
pub(super) fn extra_for(k: usize) -> usize {
    k / SHOWN * SHOWN
}

/// "3 of 17": the match picked (from 0) among `total`.
pub(super) fn count_label(at: Option<usize>, total: usize) -> String {
    match at {
        Some(n) => format!("{} of {total}", n + 1),
        None => format!("{total} {}", if total == 1 { "match" } else { "matches" }),
    }
}

/// The match to go to from the one picked (its chapter's path and number in it), `by` steps on,
/// round the ends; with none picked, the first (or the last, going back).
pub(super) fn next_hit(
    f: &Found,
    from: Option<(&str, usize)>,
    by: isize,
) -> Option<(String, usize)> {
    let n = match from.and_then(|(p, k)| f.ordinal(p, k)) {
        Some(n) => f.step(n, by)?,
        None if by > 0 => 0,
        None => f.total.checked_sub(1)?,
    };
    let (i, k) = f.locate(n)?;
    Some((f.hits[i].path.clone(), k))
}
