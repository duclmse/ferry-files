//! Finding text in the PDF: options, search as you type, going from match to match across pages,
//! and the matches marked on the pages. Matches are counted from 0 over the whole PDF; the pages
//! with matches are `PageHits`.

use super::*;

/// Where match `k` is among pages with `counts` matches each: the page's place in the list and the
/// match's number on it.
pub(super) fn locate(counts: &[usize], k: usize) -> Option<(usize, usize)> {
    let mut left = k;
    for (h, &c) in counts.iter().enumerate() {
        if left < c {
            return Some((h, left));
        }
        left -= c;
    }
    None
}

/// The match after (`by` 1) or before (`by` -1) `cur`, round to the other end past either.
pub(super) fn step(cur: usize, by: isize, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    (cur as isize + by).rem_euclid(total as isize) as usize
}

/// The first match on `page` (from 1) or after it; the first of all when none is.
pub(super) fn first_from(pages: &[(usize, usize)], page: usize) -> usize {
    let mut before = 0;
    for &(p, c) in pages {
        if p >= page {
            return before;
        }
        before += c;
    }
    0
}

impl PdfView {
    /// The pages with matches and how many each: `(page from 1, count)`.
    pub(super) fn page_counts(&self) -> Vec<(usize, usize)> {
        self.hits.iter().map(|h| (h.page, h.count)).collect()
    }

    /// "3 of 17", or none.
    pub(super) fn count_text(&self) -> String {
        match (self.total, self.cur) {
            (0, _) => "No matches".into(),
            (n, Some(c)) => format!("{} of {n}", c + 1),
            (n, None) => format!("{n} matches"),
        }
    }

    /// The number among page `i`'s matches (from 0) of the one gone to, if it's on that page.
    pub(super) fn current_on(&self, i: usize) -> Option<usize> {
        let counts: Vec<usize> = self.hits.iter().map(|h| h.count).collect();
        let (h, j) = locate(&counts, self.cur?)?;
        (self.hits[h].page == i + 1).then_some(j)
    }

    /// Opens find, in the side panel's Search panel, and gives it the keys.
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_on = true;
        self.outline_on = true;
        self.side = Side::Search;
        window.focus(&self.find.focus_handle(cx), cx);
        let text = self.find.read(cx).text().to_string();
        if self.query.is_none() && !text.trim().is_empty() {
            self.search(text, cx);
        }
        cx.notify();
    }

    /// Finds what Find in folder found, and goes to that match of its page.
    pub fn look(&mut self, look: &crate::find_in::Look, cx: &mut Context<Self>) {
        let ferry_core::find_in::Place::Page(page) = look.place else {
            return;
        };
        self.find_on = true;
        self.outline_on = true;
        self.side = Side::Search;
        self.opts = Opts {
            case: look.opts.case,
            word: look.opts.word,
            regex: look.opts.regex,
        };
        self.typing += 1;
        self.find.update(cx, |f, cx| f.set_text(&look.text, cx));
        self.search(look.text.clone(), cx);
        self.look = Some(LookAt {
            page,
            nth: look.nth,
            found: false,
        });
        cx.notify();
    }

    /// Goes to the match `look` asked for, once it's found and the pages are laid out.
    pub(super) fn land(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.look.as_mut().filter(|at| at.found) else {
            return;
        };
        if self.laid.is_none() {
            return;
        }
        let LookAt { page, nth, .. } = *at;
        self.look = None;
        let counts = self.page_counts();
        match counts.iter().find(|(p, n)| *p == page && *n > 0) {
            Some((_, n)) => self.goto_match(first_from(&counts, page) + nth.min(n - 1), cx),
            None => self.go_page(page, cx),
        }
    }

    /// Ends find, with its marks and matches, and gives the keys back to the pages.
    pub(super) fn close_find(&mut self, cx: &mut Context<Self>) {
        self.find_on = false;
        self.clear_found();
        self.typing += 1;
        self.focus_pages = true;
        cx.notify();
    }

    pub(super) fn clear_found(&mut self) {
        self.search_gen += 1;
        self.query = None;
        self.hits.clear();
        self.total = 0;
        self.cur = None;
        self.look = None;
        self.pending = false;
        self.listed = MATCHES_AT_ONCE;
        self.marks.clear();
        self.marks_asked.clear();
    }

    /// Typed in the find field: searches once the typing stops.
    pub(super) fn typed(&mut self, text: String, cx: &mut Context<Self>) {
        self.typing += 1;
        let stamp = self.typing;
        if text.trim().is_empty() {
            self.clear_found();
            self.error = None;
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(TYPING_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.typing == stamp && this.find_on {
                    this.search(text, cx);
                }
            });
        })
        .detach();
    }

    /// Turns an option on or off, and finds again.
    pub(super) fn set_opt(&mut self, flip: fn(&mut Opts), cx: &mut Context<Self>) {
        flip(&mut self.opts);
        let text = self.find.read(cx).text().to_string();
        if !text.trim().is_empty() {
            self.search(text, cx);
        }
        cx.notify();
    }

    /// Finds `text` in the PDF's text (slow: on a background thread), then goes to the first
    /// match from the page in view.
    pub(super) fn search(&mut self, text: String, cx: &mut Context<Self>) {
        let q = Query {
            find: text,
            replace: String::new(),
            match_case: self.opts.case,
            whole_word: self.opts.word,
            regex: self.opts.regex,
            preserve_case: false,
        };
        self.clear_found();
        self.error = None;
        self.query = Some(q.clone());
        let stamp = self.search_gen;
        let src = self.src.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { src.doc().and_then(|d| pdf::find(&d, &q)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.search_gen != stamp {
                    return;
                }
                match found {
                    Ok(f) => {
                        this.hits = f
                            .hits
                            .into_iter()
                            .filter_map(|h| {
                                Some(PageHits {
                                    page: h.path.parse().ok()?,
                                    count: h.count,
                                    snippets: h.snippets,
                                })
                            })
                            .collect();
                        this.total = this.hits.iter().map(|h| h.count).sum();
                        if let Some(at) = &mut this.look {
                            at.found = true;
                            this.land(cx);
                        } else if this.total > 0 {
                            let k = first_from(&this.page_counts(), this.page_now());
                            this.goto_match(k, cx);
                        }
                    }
                    Err(e) => {
                        this.query = None;
                        this.error = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Goes to the next or previous match, round past the ends.
    pub(super) fn step_hit(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.total == 0 {
            return;
        }
        let k = match self.cur {
            Some(c) => step(c, by, self.total),
            None => {
                let first = first_from(&self.page_counts(), self.page_now());
                if by > 0 {
                    first
                } else {
                    step(first, -1, self.total)
                }
            }
        };
        self.goto_match(k, cx);
    }

    /// Goes to match `k`, with its page's marks read first if need be: it's put at the middle of
    /// the reader.
    pub(super) fn goto_match(&mut self, k: usize, cx: &mut Context<Self>) {
        let counts: Vec<usize> = self.hits.iter().map(|h| h.count).collect();
        let Some((h, j)) = locate(&counts, k) else {
            return;
        };
        self.cur = Some(k);
        let page = self.hits[h].page - 1;
        match self.marks.get(&page).and_then(|m| m.get(j)).cloned() {
            Some(boxes) => {
                self.pending = false;
                if let Some(b) = boxes.first() {
                    let [x, y, w, hh] = turn_box(*b, self.turns);
                    self.jump_to(
                        Anchor {
                            page,
                            down: y + hh / 2.0,
                            across: x + w / 2.0,
                        },
                        cx,
                    );
                } else {
                    self.go_page(page + 1, cx);
                }
            }
            None => {
                // Its marks come in first; then the view goes there.
                self.pending = true;
                self.want_marks(page, cx);
                if self.marks_asked.contains(&page) && !self.marks.contains_key(&page) {
                    self.go_page(page + 1, cx);
                }
            }
        }
        cx.notify();
    }

    /// The match boxes on page `i` (from 0), asked for once a page comes into view.
    pub(super) fn want_marks(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(q) = self.query.clone() else {
            return;
        };
        if self.marks_asked.contains(&i) || !self.hits.iter().any(|h| h.page == i + 1) {
            return;
        }
        self.marks_asked.insert(i);
        let stamp = self.search_gen;
        let src = self.src.clone();
        cx.spawn(async move |this, cx| {
            let boxes = cx
                .background_executor()
                .spawn(async move { src.doc().and_then(|d| pdf::marks(&d, i + 1, &q)) })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.search_gen != stamp {
                    return;
                }
                this.marks.insert(i, boxes);
                if this.pending
                    && let Some(k) = this.cur
                {
                    this.goto_match(k, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_match_is_found_by_its_number() {
        let counts = [2, 0, 3];
        assert_eq!(locate(&counts, 0), Some((0, 0)));
        assert_eq!(locate(&counts, 1), Some((0, 1)));
        assert_eq!(locate(&counts, 2), Some((2, 0)));
        assert_eq!(locate(&counts, 4), Some((2, 2)));
        assert_eq!(locate(&counts, 5), None);
        assert_eq!(locate(&[], 0), None);
    }

    #[test]
    fn stepping_goes_round() {
        assert_eq!(step(0, 1, 5), 1);
        assert_eq!(step(4, 1, 5), 0);
        assert_eq!(step(0, -1, 5), 4);
        assert_eq!(step(2, -1, 5), 1);
        assert_eq!(step(0, 1, 0), 0);
    }

    #[test]
    fn the_first_match_from_a_page_wraps() {
        // Matches on pages 2 (two), 5 (one), 9 (three).
        let pages = [(2, 2), (5, 1), (9, 3)];
        assert_eq!(first_from(&pages, 1), 0);
        assert_eq!(first_from(&pages, 2), 0);
        assert_eq!(first_from(&pages, 3), 2);
        assert_eq!(first_from(&pages, 5), 2);
        assert_eq!(first_from(&pages, 6), 3);
        assert_eq!(first_from(&pages, 10), 0);
        assert_eq!(first_from(&[], 3), 0);
    }
}
