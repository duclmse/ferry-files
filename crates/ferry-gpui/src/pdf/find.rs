//! Finding text in the PDF, going from match to match, and the matches marked on the pages.

use super::*;

impl PdfView {
    /// Finds `text` in the PDF's text (slow: on a background thread), then goes to the first.
    pub(super) fn search(&mut self, text: String, cx: &mut Context<Self>) {
        let q = Query {
            find: text,
            replace: String::new(),
            match_case: false,
            whole_word: false,
            regex: false,
            preserve_case: false,
        };
        self.query = Some(q.clone());
        self.marks.clear();
        self.search_gen += 1;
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
                        this.total = f.total;
                        this.hits = f
                            .hits
                            .iter()
                            .filter_map(|h| h.path.parse().ok().map(|n| (n, h.count)))
                            .collect();
                        this.at_hit = 0;
                        if let Some(&(n, _)) = this.hits.first() {
                            this.go_page(n, cx);
                        }
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn step_hit(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let n = self.hits.len() as isize;
        self.at_hit = (self.at_hit as isize + by).rem_euclid(n) as usize;
        let page = self.hits[self.at_hit].0;
        self.go_page(page, cx);
    }

    /// The match boxes on page `i` (from 0), asked for once a page comes into view.
    pub(super) fn want_marks(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(q) = self.query.clone() else {
            return;
        };
        if self.marks.contains_key(&i) || !self.hits.iter().any(|(n, _)| *n == i + 1) {
            return;
        }
        self.marks.insert(i, vec![]);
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
                this.marks.insert(i, boxes.into_iter().flatten().collect());
                cx.notify();
            });
        })
        .detach();
    }
}
