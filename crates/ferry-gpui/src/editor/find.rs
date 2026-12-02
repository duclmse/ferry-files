//! Find and replace.

use super::*;

impl Editor {
    /// The find bar: what to find, what to put instead; Enter goes to the next match.
    pub(super) fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((f, _, _)) = &self.find {
            window.focus(&f.focus_handle(cx));
            return;
        }
        let picked = self
            .selected_text()
            .filter(|t| !t.contains('\n'))
            .unwrap_or_default();
        let find = cx.new(|cx| {
            let mut f = TextField::new(&picked, 0..picked.len(), cx);
            f.set_hint("Find");
            f
        });
        let with = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Replace with");
            f
        });
        let subs = vec![
            cx.subscribe_in(
                &find,
                window,
                |this, _, ev: &FieldEvent, window, cx| match ev {
                    FieldEvent::Changed(_) => this.find_all(cx),
                    FieldEvent::Submit(_) => this.next_hit(cx),
                    FieldEvent::Cancel => this.close(&Close, window, cx),
                },
            ),
            cx.subscribe_in(
                &with,
                window,
                |this, _, ev: &FieldEvent, window, cx| match ev {
                    FieldEvent::Submit(_) => this.replace_one(cx),
                    FieldEvent::Cancel => this.close(&Close, window, cx),
                    FieldEvent::Changed(_) => {}
                },
            ),
        ];
        window.focus(&find.focus_handle(cx));
        self.find = Some((find, with, subs));
        self.find_all(cx);
    }

    pub(super) fn find_text(&self, cx: &App) -> String {
        self.find
            .as_ref()
            .map(|(f, _, _)| f.read(cx).text().to_string())
            .unwrap_or_default()
    }

    /// Finds every match (any case) of what's typed in the find box.
    pub(super) fn find_all(&mut self, cx: &mut Context<Self>) {
        let q = self.find_text(cx).to_lowercase();
        self.hits.clear();
        if !q.is_empty() {
            for (l, line) in self.lines.iter().enumerate() {
                let low = line.to_lowercase();
                // Lowercasing keeps byte offsets only for text it doesn't change in length.
                if low.len() != line.len() {
                    continue;
                }
                let mut from = 0;
                while let Some(i) = low[from..].find(&q) {
                    self.hits.push((l, from + i..from + i + q.len()));
                    from += i + q.len().max(1);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn next_hit(&mut self, cx: &mut Context<Self>) {
        let after = self.cursor;
        let next = self
            .hits
            .iter()
            .find(|(l, r)| (*l, r.start) >= after)
            .or_else(|| self.hits.first())
            .cloned();
        if let Some((l, r)) = next {
            self.anchor = Some((l, r.start));
            self.cursor = (l, r.end);
            self.reveal();
            cx.notify();
        }
    }

    /// Replaces the match selected, then goes to the next.
    pub(super) fn replace_one(&mut self, cx: &mut Context<Self>) {
        let Some((_, with, _)) = &self.find else {
            return;
        };
        let with = with.read(cx).text().to_string();
        let q = self.find_text(cx).to_lowercase();
        let picked = self.selected_text().map(|t| t.to_lowercase());
        if !q.is_empty() && picked.as_deref() == Some(q.as_str()) {
            self.type_text(&with, cx);
        }
        self.next_hit(cx);
    }

    pub(super) fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some((_, with, _)) = &self.find else {
            return;
        };
        let with = with.read(cx).text().to_string();
        if self.hits.is_empty() {
            return;
        }
        self.before_edit();
        for (l, r) in self.hits.clone().into_iter().rev() {
            self.lines[l].replace_range(r, &with);
        }
        let n = self.hits.len();
        self.note = Some((
            format!("Replaced {n} {}.", if n == 1 { "match" } else { "matches" }),
            false,
        ));
        self.after_edit(cx);
    }
}
