//! Find and replace in the whole book.

use super::*;

impl BookView {
    pub(super) fn open_find(&mut self, cx: &mut Context<Self>) {
        if self.find.is_some() {
            return;
        }
        let f = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Find in the whole book");
            f.set_bare();
            f
        });
        let r = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Replace with");
            f.set_bare();
            f
        });
        let subs = vec![cx.subscribe(&f, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(_) => this.search_afresh(cx),
            FieldEvent::Changed(_) => {
                this.confirm_all = false;
                this.search_soon(cx)
            }
            _ => {}
        })];
        self.find = Some((f, r, subs));
    }

    pub(super) fn query(&self, cx: &Context<Self>) -> Option<(Query, String)> {
        let (f, r, _) = self.find.as_ref()?;
        let text = f.read(cx).text().to_string();
        if text.is_empty() {
            return None;
        }
        let with = r.read(cx).text().to_string();
        let q = Query {
            find: text,
            replace: with.clone(),
            match_case: self.find_opts.case,
            whole_word: self.find_opts.word,
            regex: self.find_opts.regex,
            preserve_case: self.keep_case,
        };
        Some((q, with))
    }

    /// Finds once typing has paused, so a long book isn't scanned on every key. (The scan itself
    /// runs here, as the book isn't `Send`.) A newer key, or a search now, cancels this one.
    pub(super) fn search_soon(&mut self, cx: &mut Context<Self>) {
        self.find_gen += 1;
        let find_gen = self.find_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find_gen == find_gen {
                    this.search(cx)
                }
            });
        })
        .detach();
    }

    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        self.search_with(true, cx)
    }

    /// ↩ in Find: the search again from the start, with the chapters read again and the matches
    /// taken out of the list back in it.
    fn search_afresh(&mut self, cx: &mut Context<Self>) {
        self.find_text = None;
        self.kept.clear();
        self.confirm_all = false;
        self.search(cx)
    }

    /// Finds in the whole book; `say` puts the count in the note.
    /// The chapters' text, taken from the book once for each change of it (`Book::rev`), so
    /// searching again as the words change doesn't read every chapter again; None, and why, when
    /// the book's chapters can't be listed.
    fn chapter_texts(&mut self, book: &Book) -> Result<Arc<ChapterTexts>, String> {
        if let Some((rev, t)) = &self.find_text
            && *rev == book.rev
        {
            return Ok(t.clone());
        }
        let chapters = book.chapters().map_err(|e| e.to_string())?;
        let texts = Arc::new(
            chapters
                .into_iter()
                .map(|ch| {
                    let text = book.text(&ch.path).ok();
                    (ch, text)
                })
                .collect::<ChapterTexts>(),
        );
        self.find_text = Some((book.rev, texts.clone()));
        Ok(texts)
    }

    /// Finds in the whole book, in the background (the book isn't `Send`: its chapters' text is
    /// what goes); `say` puts the count in the note. A newer search drops this one's results.
    fn search_with(&mut self, say: bool, cx: &mut Context<Self>) {
        self.find_gen += 1;
        let find_gen = self.find_gen;
        // A new search starts from an empty list; finding again after a change (`say` false)
        // keeps the list as it is until the new one comes, so it doesn't blink.
        if say {
            self.hits.clear();
            self.skipped.clear();
            self.hits_shown = super::HITS_SHOWN;
        }
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            self.hits.clear();
            self.skipped.clear();
            self.marker = None;
            self.mark_source(None, cx);
            cx.notify();
            return;
        };
        let q2 = q.clone();
        let (key, rev) = (search_key(&q), book.borrow().rev);
        let texts = match self.chapter_texts(&book.borrow()) {
            Ok(t) => t,
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
                return;
            }
        };
        if say {
            self.note = Some(("Searching…".into(), false));
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    Book::find_in(texts.iter().map(|(c, t)| (c.clone(), t.as_ref())), &q2)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find_gen != find_gen {
                    return;
                }
                match found {
                    Ok(found) => {
                        this.hits = found
                            .hits
                            .iter()
                            .flat_map(|h| {
                                let label = if h.label.is_empty() {
                                    h.path.clone()
                                } else {
                                    h.label.clone()
                                };
                                h.snippets.iter().enumerate().map(move |(k, s)| {
                                    let before = last_words(&s.before, 4);
                                    FoundAt {
                                        path: h.path.clone(),
                                        label: label.clone(),
                                        snippet: format!("{before}{}{}", s.text, s.after),
                                        k,
                                        at: before.len()..before.len() + s.text.len(),
                                    }
                                })
                            })
                            .collect();
                        this.skipped = found.skipped;
                        // What was taken out stays out while it's the same search of the same
                        // book.
                        if this.kept_for != key || this.kept_rev != rev {
                            this.kept.clear();
                        }
                        let kept = &this.kept;
                        this.hits
                            .retain(|h| !kept.iter().any(|(p, k)| *p == h.path && *k == h.k));
                        this.marker = marker_for(q);
                        this.mark_source(None, cx);
                        if say {
                            this.note = Some((format!("{} found.", found.total), false));
                        }
                    }
                    Err(e) => {
                        this.marker = None;
                        this.note = Some((e.to_string(), true))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Flips one of the find options (case, whole word, regex; preserve case), then finds again.
    pub(super) fn set_find_opt(
        &mut self,
        flip: fn(&mut FindOpts, &mut bool),
        cx: &mut Context<Self>,
    ) {
        flip(&mut self.find_opts, &mut self.keep_case);
        self.confirm_all = false;
        self.search(cx);
    }

    /// Shows the chapter of a match found, in Read, at the match (`k`, its number there).
    pub(super) fn open_hit(
        &mut self,
        path: &str,
        k: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.chapters.iter().position(|c| c.path == path) else {
            return;
        };
        if self.mode == Mode::Source {
            if i != self.at {
                self.show(i, cx);
            }
            if self.at == i {
                self.mark_source(Some(k), cx);
                if let Some((ed, _)) = &self.editor {
                    window.focus(&gpui::Focusable::focus_handle(ed.read(cx), cx), cx);
                }
            }
            return;
        }
        self.set_mode(Mode::Read, cx);
        if self.mode != Mode::Read {
            return;
        }
        // The page takes the keys (⌘G), as the field it came from isn't shown.
        window.focus(&self.read_focus, cx);
        if i == self.at {
            self.scroll_to_mark(Some(k));
            cx.notify();
            return;
        }
        self.show(i, cx);
        if self.at == i {
            self.land = Land::Mark(k);
        }
    }

    /// Marks the matches in Raw content, as Find lists them, going to the `go`th (`usize::MAX`:
    /// the last); with nothing
    /// to find, the marks go.
    pub(super) fn mark_source(&mut self, go: Option<usize>, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_ref().map(|e| e.0.clone()) else {
            return;
        };
        let found = match self.query(cx) {
            Some((q, _)) => Book::match_places(&q, &ed.read(cx).all_text()).unwrap_or_default(),
            None => vec![],
        };
        ed.update(cx, |ed, cx| ed.mark_places(found, go, cx));
    }

    /// ⌘G in Raw content: the next match in the chapter's XHTML, else the first in the next
    /// chapter with one (going round), as on the reading page.
    pub(super) fn step_source(&mut self, dir: i32, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_ref().map(|e| e.0.clone()) else {
            return;
        };
        if self.hits.is_empty() {
            return;
        }
        // Marked again from the text as it is, as an edit drops the marks.
        let found = match self.query(cx) {
            Some((q, _)) => Book::match_places(&q, &ed.read(cx).all_text()).unwrap_or_default(),
            None => return,
        };
        let n = found.len();
        let went = ed.update(cx, |ed, cx| {
            ed.mark_places(found, None, cx);
            ed.step_places(dir > 0, cx)
        });
        if went {
            return;
        }
        let with: Vec<usize> = self
            .chapters
            .iter()
            .enumerate()
            .filter(|(_, c)| self.hits.iter().any(|h| h.path == c.path))
            .map(|(i, _)| i)
            .collect();
        let next = if dir > 0 {
            with.iter().find(|&&i| i > self.at).or(with.first())
        } else {
            with.iter().rev().find(|&&i| i < self.at).or(with.last())
        };
        let Some(&i) = next else {
            return;
        };
        if i != self.at {
            self.show(i, cx);
            if self.at != i {
                return;
            }
            self.mark_source(Some(if dir > 0 { 0 } else { usize::MAX }), cx);
        } else if n > 0 {
            // Round to this chapter's first (or last) again.
            self.mark_source(Some(if dir > 0 { 0 } else { usize::MAX }), cx);
        }
    }

    /// Shows or hides the Replace with box (and each match's Replace), the keyboard going to
    /// the box shown.
    pub(super) fn toggle_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_open = !self.replace_open;
        self.confirm_all = false;
        if let Some((f, r, _)) = &self.find {
            let to = if self.replace_open { r } else { f };
            window.focus(&gpui::Focusable::focus_handle(to.read(cx), cx), cx);
        }
        cx.notify();
    }

    /// Replaces the match `k` (its number in the chapter at `path`), from its row in Find.
    pub(super) fn replace_hit(&mut self, path: &str, k: usize, cx: &mut Context<Self>) {
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            return;
        };
        self.typing_state.forget(Some(path));
        let count = |b: &Book| {
            b.text(path)
                .ok()
                .and_then(|t| Book::match_places(&q, &t).ok())
                .map(|m| m.len())
        };
        let before = count(&book.borrow());
        let r = book.borrow_mut().replace_nth(&q, path, k);
        if let Ok(true) = r {
            // The row goes at once, without waiting for the search again. The matches after it
            // count one less, unless what replaced it is a match too.
            let after = count(&book.borrow());
            let fewer = matches!((before, after), (Some(b), Some(a)) if a + 1 == b);
            self.drop_hit(path, k, fewer);
            self.kept_rev = book.borrow().rev;
        }
        self.note = Some(match r {
            Ok(true) => {
                let label =
                    self.chapters
                        .iter()
                        .find(|c| c.path == path)
                        .map_or(path.to_string(), |c| {
                            if c.label.is_empty() {
                                c.path.clone()
                            } else {
                                c.label.clone()
                            }
                        });
                (
                    format!("Replaced one in “{label}”. Save the book to write it."),
                    false,
                )
            }
            Ok(false) => ("That match isn't there any more.".into(), true),
            Err(e) => (e.to_string(), true),
        });
        if self.chapters.get(self.at).is_some_and(|c| c.path == path) {
            let at = self.at;
            self.show(at, cx);
        }
        self.search_with(false, cx);
    }

    /// Takes match `k` of the chapter at `path` out of the list; `fewer`: the chapter has one
    /// match fewer, so the ones after it are numbered one less.
    pub(super) fn drop_hit(&mut self, path: &str, k: usize, fewer: bool) {
        self.hits.retain(|h| !(h.path == path && h.k == k));
        if fewer {
            for h in self.hits.iter_mut().filter(|h| h.path == path && h.k > k) {
                h.k -= 1;
            }
            for (_, j) in self.kept.iter_mut().filter(|(p, j)| p == path && *j > k) {
                *j -= 1;
            }
        }
    }

    /// Takes match `k` of the chapter at `path` out of the list: Replace all leaves it.
    pub(super) fn keep_hit(&mut self, path: &str, k: usize, cx: &mut Context<Self>) {
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            return;
        };
        let key = search_key(&q);
        if self.kept_for != key || self.kept_rev != book.borrow().rev {
            self.kept.clear();
        }
        self.kept_for = key;
        self.kept_rev = book.borrow().rev;
        self.kept.push((path.to_string(), k));
        self.drop_hit(path, k, false);
        self.confirm_all = false;
        self.note = Some((
            "Taken out of the list: Replace all leaves it.".into(),
            false,
        ));
        cx.notify();
    }

    /// Replace all, asked first.
    pub(super) fn ask_replace_all(&mut self, cx: &mut Context<Self>) {
        if self.query(cx).is_some() {
            self.confirm_all = true;
            cx.notify();
        }
    }

    pub(super) fn replace_all(&mut self, cx: &mut Context<Self>) {
        self.confirm_all = false;
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            return;
        };
        // Which matches were taken out is known only for the book as it was then.
        if !self.kept.is_empty()
            && (self.kept_for != search_key(&q) || self.kept_rev != book.borrow().rev)
        {
            self.kept.clear();
            self.note = Some((
                "The book changed after matches were taken out of the list, so they're back in \
                 it. Look them over, then Replace all again."
                    .into(),
                true,
            ));
            self.search_with(false, cx);
            return;
        }
        self.typing_state.forget(None);
        let r = book.borrow_mut().replace_all_but(&q, &self.kept);
        self.note = Some(match r {
            Ok(n) if self.kept.is_empty() => {
                (format!("Replaced {n}. Save the book to write it."), false)
            }
            Ok(n) => (
                format!(
                    "Replaced {n}, leaving the {} taken out of the list. Save the book to write it.",
                    self.kept.len()
                ),
                false,
            ),
            Err(e) => (e.to_string(), true),
        });
        // What's left of each chapter's matches is what was taken out, numbered from 0 now;
        // unless what replaced them is a match too, and then which is which isn't known.
        let b = book.borrow();
        let mut paths: Vec<String> = self.kept.iter().map(|(p, _)| p.clone()).collect();
        paths.sort();
        paths.dedup();
        let mut kept = vec![];
        for p in paths {
            let mut ks: Vec<usize> = self
                .kept
                .iter()
                .filter(|(x, _)| *x == p)
                .map(|(_, k)| *k)
                .collect();
            ks.sort_unstable();
            ks.dedup();
            let left = b
                .text(&p)
                .ok()
                .and_then(|t| Book::match_places(&q, &t).ok())
                .map(|m| m.len());
            if left == Some(ks.len()) {
                kept.extend((0..ks.len()).map(|k| (p.clone(), k)));
            }
        }
        self.kept = kept;
        self.kept_rev = b.rev;
        drop(b);
        let at = self.at;
        self.show(at, cx);
        // The count of what's left must not hide what was replaced.
        // (`say` false: neither "Replaced N" nor a failure is overwritten by the count.)
        self.search_with(false, cx);
    }
}

/// Marks what `q` finds in a block of words, as the search finds it; None for a pattern that
/// doesn't work.
fn marker_for(q: Query) -> Option<Marker> {
    let re = Book::regex(&q).ok()?;
    Some(Arc::new(move |text: &str| {
        ferry_core::books::epub::match_ranges(&q, re.as_ref(), text)
    }))
}

/// What a search finds by, without what it replaces with: matches taken out of the list hold
/// while it's the same.
fn search_key(q: &Query) -> String {
    format!("{}\0{}{}{}", q.find, q.match_case, q.whole_word, q.regex)
}

/// The last `n` words of what comes before a match, after an ellipsis when there were more, so
/// the match shows near the start of its row in a narrow panel.
fn last_words(before: &str, n: usize) -> std::borrow::Cow<'_, str> {
    let starts: Vec<usize> = before
        .char_indices()
        .filter(|&(i, c)| {
            !c.is_whitespace()
                && before[..i]
                    .chars()
                    .next_back()
                    .is_none_or(char::is_whitespace)
        })
        .map(|(i, _)| i)
        .collect();
    match starts.len().checked_sub(n) {
        Some(k) if k > 0 => format!("…{}", &before[starts[k]..]).into(),
        _ => before.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::last_words;

    #[test]
    fn a_match_keeps_four_words_before_it() {
        assert_eq!(
            last_words("one two three four five ", 4),
            "…two three four five "
        );
        assert_eq!(last_words("two three four five", 4), "two three four five");
        assert_eq!(last_words("one two three four fi", 4), "…two three four fi");
        assert_eq!(last_words("", 4), "");
    }
}
