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
        let subs = vec![cx.subscribe(&f, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Submit(_) | FieldEvent::Changed(_) = ev {
                this.search(cx)
            }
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

    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        self.hits.clear();
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            cx.notify();
            return;
        };
        match book.borrow().find(&q) {
            Ok(found) => {
                self.hits = found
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
                self.note = Some((format!("{} found.", found.total), false));
            }
            Err(e) => self.note = Some((e.to_string(), true)),
        }
        cx.notify();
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
        self.search(cx);
    }
}
