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
            f
        });
        let r = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Replace with");
            f
        });
        let subs = vec![cx.subscribe(&f, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(_) => this.search(cx),
            FieldEvent::Changed(_) => this.search_soon(cx),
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
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            cx.notify();
            return;
        };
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
                    Book::find_in(texts.iter().map(|(c, t)| (c.clone(), t.as_ref())), &q)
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
                                h.snippets.iter().map(move |s| {
                                    (label.clone(), format!("{}{}{}", s.before, s.text, s.after))
                                })
                            })
                            .collect();
                        if say {
                            this.note = Some((format!("{} found.", found.total), false));
                        }
                    }
                    Err(e) => this.note = Some((e.to_string(), true)),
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
        self.search(cx);
    }

    pub(super) fn replace_all(&mut self, cx: &mut Context<Self>) {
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
