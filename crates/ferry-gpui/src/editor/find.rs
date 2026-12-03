//! Find and replace.

use super::history::Kind;
use super::text::clamp_pos;
use super::*;

impl Editor {
    /// The find bar: what to find, what to put instead; Enter goes to the next match.
    pub(super) fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self
            .selected_text()
            .filter(|t| !t.contains('\n'))
            .unwrap_or_default();
        if let Some((f, _, _)) = &self.find {
            // Open already: ⌘F with words selected looks for them instead.
            let f = f.clone();
            if !picked.is_empty() && f.read(cx).text() != picked {
                f.update(cx, |f, cx| f.set_text(&picked, cx));
                self.find_all(cx);
            }
            window.focus(&f.focus_handle(cx));
            return;
        }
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
                    FieldEvent::Changed(_) => this.find_soon(cx),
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

    /// Flips one of the find options (case, whole word, regex; preserve case), then finds again.
    pub(super) fn set_find_opt(
        &mut self,
        flip: fn(&mut FindOpts, &mut bool),
        cx: &mut Context<Self>,
    ) {
        flip(&mut self.find_opts, &mut self.keep_case);
        self.find_all(cx);
    }

    /// The byte of `text()` where `p` is.
    fn byte_of(&self, (l, b): Pos) -> usize {
        self.lines[..l].iter().map(|s| s.len() + 1).sum::<usize>() + b
    }

    /// The places of the matches `found` (byte ranges) in `text`.
    pub(super) fn places(text: &str, found: Vec<(usize, usize)>) -> Vec<(Pos, Pos)> {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        let pos_of = |b: usize| {
            let l = starts.partition_point(|&s| s <= b).saturating_sub(1);
            (l, b - starts[l])
        };
        found
            .into_iter()
            .map(|(a, b)| (pos_of(a), pos_of(b)))
            .collect()
    }

    /// Finds every match of what's typed in the find box, with the options set, in the
    /// background: the matches come when the search is done, if the text and the words are still
    /// the ones searched.
    pub(super) fn find_all(&mut self, cx: &mut Context<Self>) {
        let q = self.find_text(cx);
        self.find_gen += 1;
        self.hits.clear();
        self.find_err = None;
        if q.is_empty() {
            self.find_stale = false;
            self.searching = false;
            self.want_hit = None;
            cx.notify();
            return;
        }
        self.find_stale = true;
        self.searching = true;
        let (gen, text, opts) = (self.find_gen, self.text(), self.find_opts);
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    ferry_core::find::find(&text, &q, opts, FIND_MAX)
                        .map(|found| Self::places(&text, found))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find_gen != gen {
                    return;
                }
                this.find_stale = false;
                this.searching = false;
                match done {
                    Ok(h) => this.hits = h,
                    Err(e) => this.find_err = Some(e),
                }
                match this.want_hit.take() {
                    Some(true) => this.next_hit(cx),
                    Some(false) => this.prev_hit(cx),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// After the text changed or something was typed in the find box: the matches are dropped
    /// now (their places are out of date) and found again once typing pauses, so each key doesn't
    /// search the whole text.
    pub(super) fn find_soon(&mut self, cx: &mut Context<Self>) {
        self.hits.clear();
        self.find_stale = true;
        self.searching = false;
        self.find_gen += 1;
        let gen = self.find_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(200))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find_gen == gen {
                    this.find_all(cx);
                }
            });
        })
        .detach();
    }

    /// "3 of 12" when a match is selected, else how many there are.
    pub(super) fn hit_count(&self) -> String {
        if self.find_stale {
            return "Finding…".into();
        }
        let n = self.hits.len();
        let more = if n >= FIND_MAX { "+" } else { "" };
        let at = self
            .selection()
            .and_then(|s| self.hits.iter().position(|h| *h == s));
        match (n, at) {
            (0, _) => "No matches".into(),
            (_, Some(i)) => format!("{} of {n}{more}", i + 1),
            (1, None) => "1 match".into(),
            _ => format!("{n}{more} matches"),
        }
    }

    fn go_to_hit(&mut self, h: Option<(Pos, Pos)>, cx: &mut Context<Self>) {
        if let Some((a, b)) = h {
            // The places are checked against the text now, whatever they were found in.
            self.anchor = Some(clamp_pos(&self.lines, a));
            self.cursor = clamp_pos(&self.lines, b);
            self.marked = None;
            self.goal = None;
            self.reveal_center();
            cx.notify();
        }
    }

    /// When the matches aren't current, searches now (or waits for the search going) and goes
    /// to a match when it's done; true then.
    fn wait_for_hits(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if !self.find_stale {
            return false;
        }
        self.want_hit = Some(forward);
        if !self.searching {
            self.find_all(cx);
        }
        true
    }

    pub(super) fn next_hit(&mut self, cx: &mut Context<Self>) {
        if self.wait_for_hits(true, cx) {
            return;
        }
        let after = self.cursor;
        let next = self
            .hits
            .iter()
            .find(|(a, _)| *a >= after)
            .or_else(|| self.hits.first())
            .copied();
        self.go_to_hit(next, cx);
    }

    pub(super) fn prev_hit(&mut self, cx: &mut Context<Self>) {
        if self.wait_for_hits(false, cx) {
            return;
        }
        let before = self.selection().map_or(self.cursor, |(a, _)| a);
        let prev = self
            .hits
            .iter()
            .rev()
            .find(|(a, _)| *a < before)
            .or_else(|| self.hits.last())
            .copied();
        self.go_to_hit(prev, cx);
    }

    fn with_text(&self, cx: &App) -> Option<String> {
        self.find
            .as_ref()
            .map(|(_, w, _)| w.read(cx).text().to_string())
    }

    /// Replaces the match selected, then goes to the next; when none is selected, goes to it.
    pub(super) fn replace_one(&mut self, cx: &mut Context<Self>) {
        let Some(with) = self.with_text(cx) else {
            return;
        };
        let q = self.find_text(cx);
        if let Some(s) = self.selection().filter(|s| self.hits.contains(s)) {
            let a = self.byte_of(s.0);
            let put = ferry_core::find::replacement_at(
                &self.text(),
                &q,
                self.find_opts,
                &with,
                self.keep_case,
                a,
            );
            if let Some(put) = put {
                self.type_text(&put, cx);
                // The next match is looked for in the new text, not after a pause; it's gone to
                // when the search is done.
                self.find_all(cx);
            }
        }
        self.next_hit(cx);
    }

    pub(super) fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(with) = self.with_text(cx) else {
            return;
        };
        let q = self.find_text(cx);
        // While the matches are being found again (after typing), it replaces what's there now.
        if q.is_empty() || (self.hits.is_empty() && !self.find_stale) {
            return;
        }
        let (text, n) = match ferry_core::find::replace_all(
            &self.text(),
            &q,
            self.find_opts,
            &with,
            self.keep_case,
        ) {
            Ok(r) => r,
            Err(e) => {
                self.find_err = Some(e);
                cx.notify();
                return;
            }
        };
        if n == 0 {
            self.note = Some(("No matches to replace.".into(), false));
            cx.notify();
            return;
        }
        self.before_edit(0, self.lines.len() - 1, Kind::Other);
        self.lines = text.split('\n').map(str::to_string).collect();
        // The cursor stays on its line, or the last one, at a character's start.
        let l = self.cursor.0.min(self.lines.len() - 1);
        let mut b = self.cursor.1.min(self.lines[l].len());
        while !self.lines[l].is_char_boundary(b) {
            b -= 1;
        }
        self.cursor = (l, b);
        self.note = Some((
            format!("Replaced {n} {}.", if n == 1 { "match" } else { "matches" }),
            false,
        ));
        self.after_edit(cx);
    }
}
