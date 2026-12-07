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
            FieldEvent::Submit(_) => this.search(cx),
            FieldEvent::Changed(_) => {
                this.replace_at = None;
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
    fn search_soon(&mut self, cx: &mut Context<Self>) {
        self.find_gen += 1;
        let gen = self.find_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find_gen == gen {
                    this.search(cx)
                }
            });
        })
        .detach();
    }

    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        self.search_with(true, cx)
    }

    /// Finds in the whole book; `say` puts the count in the note.
    /// The chapters' text, taken from the book once for each change of it (`Book::rev`), so
    /// searching again as the words change doesn't read every chapter again; None, and why, when
    /// the book's chapters can't be listed.
    fn chapter_texts(&mut self, book: &Book) -> Result<Arc<ChapterTexts>, String> {
        if let Some((rev, t)) = &self.find_text {
            if *rev == book.rev {
                return Ok(t.clone());
            }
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
        let gen = self.find_gen;
        self.hits.clear();
        self.skipped.clear();
        self.hits_shown = super::HITS_SHOWN;
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            self.marker = None;
            cx.notify();
            return;
        };
        let q2 = q.clone();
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
                if this.find_gen != gen {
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
                                h.snippets.iter().enumerate().map(move |(k, s)| FoundAt {
                                    path: h.path.clone(),
                                    label: label.clone(),
                                    snippet: format!("{}{}{}", s.before, s.text, s.after),
                                    k,
                                    at: s.before.len()..s.before.len() + s.text.len(),
                                })
                            })
                            .collect();
                        this.skipped = found.skipped;
                        this.marker = marker_for(q);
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
        self.replace_at = None;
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
        self.set_mode(Mode::Read, cx);
        if self.mode != Mode::Read {
            return;
        }
        // The page takes the keys (⌘G), as the field it came from isn't shown.
        window.focus(&self.read_focus);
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

    /// Replace: the next match, from where the last Replace left off (else the first one found),
    /// going on through the chapters with matches.
    pub(super) fn replace_next(&mut self, cx: &mut Context<Self>) {
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            return;
        };
        // The chapters with matches, from the one Replace is in.
        let mut paths: Vec<String> = vec![];
        for h in &self.hits {
            if !paths.contains(&h.path) {
                paths.push(h.path.clone());
            }
        }
        let (start, from) = match &self.replace_at {
            Some((p, b)) if paths.contains(p) => (p.clone(), *b),
            _ => match paths.first() {
                Some(p) => (p.clone(), 0),
                None => {
                    self.note = Some(("Nothing to replace.".into(), false));
                    cx.notify();
                    return;
                }
            },
        };
        let k = paths.iter().position(|p| *p == start).unwrap_or(0);
        // From where it left off to the end, then round to the start of that chapter again.
        let order = paths[k..]
            .iter()
            .chain(&paths[..=k])
            .enumerate()
            .map(|(i, p)| (p.clone(), if i == 0 { from } else { 0 }));
        let mut done = None;
        for (path, b) in order {
            match book.borrow_mut().replace_one(&q, &path, b) {
                Ok(Some(end)) => {
                    done = Some((path, end));
                    break;
                }
                Ok(None) => {}
                Err(e) => {
                    self.note = Some((e.to_string(), true));
                    cx.notify();
                    return;
                }
            }
        }
        let Some((path, end)) = done else {
            self.replace_at = None;
            self.note = Some(("Nothing left to replace.".into(), false));
            self.search_with(false, cx);
            return;
        };
        let label = self
            .chapters
            .iter()
            .find(|c| c.path == path)
            .map_or(path.clone(), |c| {
                if c.label.is_empty() {
                    c.path.clone()
                } else {
                    c.label.clone()
                }
            });
        self.note = Some((
            format!("Replaced one in “{label}”. Save the book to write it."),
            false,
        ));
        self.replace_at = Some((path.clone(), end));
        if self.chapters.get(self.at).is_some_and(|c| c.path == path) {
            let at = self.at;
            self.show(at, cx);
        }
        self.search_with(false, cx);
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
        self.replace_at = None;
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            return;
        };
        let r = book.borrow_mut().replace_all(&q);
        self.note = Some(match r {
            Ok(n) => (format!("Replaced {n}. Save the book to write it."), false),
            Err(e) => (e.to_string(), true),
        });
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
