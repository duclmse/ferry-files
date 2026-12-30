//! Choosing which piece of the text to run: a request file's request, an SQL script's statement.
//! ⌘↵ marks the piece the cursor is in, with a bar that says so; ↑ and ↓ mark another, ⌘A all of
//! them, and ↵ (or ⌘↵ again) runs what's marked. Esc, typing or moving the cursor gives it up.

use super::*;
use crate::widgets::word_button;

/// What was chosen: a piece's place in the text, or all of it (None).
pub type Chosen = Option<Range<usize>>;

/// Runs what was chosen.
pub type Run = Rc<dyn Fn(Chosen, &mut App)>;

/// What the owner of the text has to run.
pub struct Pieces {
    /// Where each is in the text, in bytes and in order.
    pub at: Vec<Range<usize>>,
    /// One of them, in a word: "request".
    pub noun: &'static str,
    /// They can be run together, and whether that's marked first.
    pub all: Option<bool>,
    pub run: Run,
}

pub(super) struct Choosing {
    pieces: Pieces,
    /// The one marked.
    at: usize,
    all: bool,
    /// The text and the cursor it was asked for: at others, it's given up.
    edits: u64,
    cursor: Pos,
}

/// The piece the cursor at byte `c` means: the one it's in, else the one it follows on the same
/// line, else the next one, else the last.
fn nearest(text: &str, pieces: &[Range<usize>], c: usize) -> usize {
    let before = pieces
        .iter()
        .rposition(|r| r.start <= c)
        .filter(|&i| c <= pieces[i].end || !text[pieces[i].end..c].contains('\n'));
    before
        .or_else(|| pieces.iter().position(|r| r.start > c))
        .unwrap_or(pieces.len().saturating_sub(1))
}

impl Editor {
    fn choice(&self) -> Option<&Choosing> {
        self.choosing.as_ref().filter(|c| {
            c.edits == self.edits && c.cursor == self.cursor && self.selection().is_none()
        })
    }

    /// Marks the piece at the cursor, for the person to run it or choose another.
    pub fn choose(&mut self, pieces: Pieces, cx: &mut Context<Self>) {
        if pieces.at.is_empty() {
            return;
        }
        self.choosing = Some(Choosing {
            at: nearest(&self.text(), &pieces.at, self.selected_range().start),
            all: pieces.all == Some(true),
            pieces,
            edits: self.edits,
            cursor: self.cursor,
        });
        self.show_chosen();
        cx.notify();
    }

    /// Runs what's marked; false when nothing is.
    pub fn run_chosen(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.choice() else {
            return false;
        };
        let chosen = (!c.all).then(|| c.pieces.at[c.at].clone());
        let run = c.pieces.run.clone();
        self.choosing = None;
        // Not now: the owner reads this editor, which is being changed.
        cx.defer(move |cx| run(chosen, cx));
        cx.notify();
        true
    }

    /// Gives the choice up; false when there's none.
    pub(super) fn stop_choosing(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.choice().is_some();
        self.choosing = None;
        if was {
            cx.notify();
        }
        was
    }

    /// Marks the next piece (`by` 1) or the one before (-1); from all, the one marked before.
    fn choose_other(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        if self.choice().is_none() {
            return false;
        }
        if let Some(c) = &mut self.choosing
            && !std::mem::take(&mut c.all)
        {
            let last = c.pieces.at.len() - 1;
            c.at = c.at.saturating_add_signed(by).min(last);
        }
        self.show_chosen();
        cx.notify();
        true
    }

    /// Marks all the pieces, where they can be run together.
    fn choose_all(&mut self, cx: &mut Context<Self>) -> bool {
        if self.choice().is_none_or(|c| c.pieces.all.is_none()) {
            return false;
        }
        if let Some(c) = &mut self.choosing {
            c.all = true;
        }
        cx.notify();
        true
    }

    /// The place of byte `at` of the text.
    fn pos_of(&self, mut at: usize) -> Pos {
        for (l, s) in self.lines.iter().enumerate() {
            if at <= s.len() {
                return (l, at);
            }
            at -= s.len() + 1;
        }
        text::clamp_pos(&self.lines, (usize::MAX, usize::MAX))
    }

    /// Scrolls to the piece marked, if its start isn't in view.
    fn show_chosen(&self) {
        if let Some(c) = self.choice().filter(|c| !c.all) {
            let p = self.pos_of(c.pieces.at[c.at].start);
            self.scroll_to(p, ScrollStrategy::Center, false);
        }
    }

    /// What's marked, for the lines to be drawn with it.
    pub(super) fn chosen_marks(&self) -> Vec<(Pos, Pos)> {
        let Some(c) = self.choice() else {
            return vec![];
        };
        let one = &c.pieces.at[c.at];
        let shown = if c.all {
            &c.pieces.at[..]
        } else {
            std::slice::from_ref(one)
        };
        shown
            .iter()
            .map(|r| (self.pos_of(r.start), self.pos_of(r.end)))
            .collect()
    }

    /// The keys that choose, taken before the text's own while a choice is open.
    pub(super) fn choosing_keys(
        body: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let taken = |done: bool, cx: &mut Context<Self>| {
            if done {
                cx.stop_propagation();
            }
        };
        body.capture_action(cx.listener(move |this, _: &Up, _, cx| {
            taken(this.choose_other(-1, cx), cx);
        }))
        .capture_action(cx.listener(move |this, _: &Down, _, cx| {
            taken(this.choose_other(1, cx), cx);
        }))
        .capture_action(cx.listener(move |this, _: &SelectAll, _, cx| {
            taken(this.choose_all(cx), cx);
        }))
        .capture_action(cx.listener(move |this, _: &Newline, _, cx| {
            taken(this.run_chosen(cx), cx);
        }))
        .capture_action(cx.listener(move |this, _: &Close, _, cx| {
            taken(this.stop_choosing(cx), cx);
        }))
    }

    /// The bar over the text's foot while a choice is open: what's marked, and what to press.
    pub(super) fn choosing_bar(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let c = self.choice()?;
        let t = theme(cx);
        let (n, noun) = (c.pieces.at.len(), c.pieces.noun);
        let words = if c.all {
            format!("Run all {n} {}?", many(noun))
        } else {
            format!("Run this {noun}? {} of {n}", c.at + 1)
        };
        let k = crate::keys::shown;
        Some(
            div()
                .id("ed-choosing")
                .debug_selector(|| "ed-choosing".into())
                .occlude()
                .absolute()
                .bottom_2()
                .right_4()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .bg(t.overlay)
                .border_1()
                .border_color(t.line_strong)
                .rounded(crate::theme::size::r8())
                .shadow_md()
                .text_xs()
                .child(div().text_color(t.text).child(words))
                .child(div().text_color(t.muted).child(format!(
                    "{} {} another",
                    k("up"),
                    k("down")
                )))
                .when(c.pieces.all.is_some() && !c.all, |d| {
                    d.child(word_button(
                        "ed-choose-all",
                        None,
                        format!("All ({})", k("secondary-a")),
                        false,
                        t,
                        cx.listener(|this, _, window, cx| {
                            this.choose_all(cx);
                            this.focus(window, cx);
                        }),
                    ))
                })
                .child(word_button(
                    "ed-choose-cancel",
                    None,
                    format!("Cancel ({})", k("escape")),
                    false,
                    t,
                    cx.listener(|this, _, window, cx| {
                        this.stop_choosing(cx);
                        this.focus(window, cx);
                    }),
                ))
                .child(word_button(
                    "ed-choose-run",
                    Some(Icon::Play),
                    format!("Run ({})", k("enter")),
                    true,
                    t,
                    cx.listener(|this, _, window, cx| {
                        this.run_chosen(cx);
                        this.focus(window, cx);
                    }),
                ))
                .into_any_element(),
        )
    }
}

fn many(noun: &str) -> String {
    format!("{noun}s")
}

#[cfg(test)]
mod tests {
    use super::nearest;

    #[test]
    fn the_cursor_means_the_piece_it_is_in_or_by() {
        let text = "-- c\nab;  de; \n\nfg\n\n";
        let p = [5..8, 10..13, 16..18];
        for (cursor, want) in [
            (0, 0),
            (5, 0),
            (8, 0),
            (9, 0),
            (10, 1),
            (14, 1),
            (15, 2),
            (17, 2),
            (20, 2),
        ] {
            assert_eq!(nearest(text, &p, cursor), want, "{cursor}");
        }
    }
}
