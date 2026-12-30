//! The text against its file in the last commit (unsaved typing too): a mark in the gutter
//! beside each line added or edited and where lines were removed, going from change to change,
//! and who last changed the caret's line (Settings > General, off at first). The owner says
//! what the commit has (`set_committed`) and reads the blame when asked
//! (`EditorEvent::WantBlame`).

use super::*;
use crate::theme::Theme;
use ferry_core::diff::marks::{self, Base, Line, Mark};
use ferry_core::encoding::Encoding;
use ferry_core::git::{Blame, InCommit};
use gpui::Task;
use std::sync::Arc;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Changes {
    /// None: there's nothing to compare with.
    committed: Option<InCommit>,
    /// The commit's text as lines, read in this encoding.
    base: Option<(Encoding, Arc<Base>)>,
    /// A line's marks, one for each line as last compared, moved along by edits since.
    pub(super) lines: Vec<Line>,
    /// The edit count `lines` was made for.
    made_at: Option<u64>,
    /// The compare to come: another takes its place.
    task: Option<Task<()>>,
    blame: Blamed,
}

/// Where the blame of the committed file is.
#[derive(Default)]
pub enum Blamed {
    #[default]
    NotAsked,
    Reading,
    Read(Arc<Blame>),
    Failed,
}

/// What the status bar says of the caret's line: a few words, and more on hover.
pub(super) struct Who {
    pub words: String,
    pub more: String,
}

impl Editor {
    /// What the last commit has of this text's file.
    pub fn committed(&self) -> Option<&InCommit> {
        self.changes.committed.as_ref()
    }

    pub fn set_committed(&mut self, committed: Option<InCommit>, cx: &mut Context<Self>) {
        if committed == self.changes.committed {
            return;
        }
        // The same file of the same commit has the same blame.
        let same = matches!(
            (&committed, &self.changes.committed),
            (
                Some(InCommit::At { commit: a, path: p, .. }),
                Some(InCommit::At { commit: b, path: q, .. }),
            ) if a == b && p == q
        );
        if !same {
            self.changes.blame = Blamed::NotAsked;
        }
        self.changes.committed = committed;
        // Marks of what was there before aren't of this.
        self.changes.base = None;
        self.changes.lines.clear();
        self.changes.made_at = None;
        self.compare(false, cx);
        cx.notify();
    }

    pub fn set_blame(&mut self, blame: Blamed, cx: &mut Context<Self>) {
        self.changes.blame = blame;
        cx.notify();
    }

    /// Makes the marks again, off the UI thread: after an edit, a moment after the last one.
    pub(super) fn compare(&mut self, typed: bool, cx: &mut Context<Self>) {
        let bytes = match &self.changes.committed {
            Some(InCommit::At { bytes, .. }) => Some(bytes.clone()),
            // All of it is added.
            Some(InCommit::New) => None,
            Some(InCommit::Untracked) | None => {
                self.changes.task = None;
                return;
            }
        };
        self.changes.task = Some(cx.spawn(async move |this, cx| {
            if typed {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
            }
            let Ok((edits, encoding, base, now)) = this.update(cx, |this, _| {
                let base = this.changes.base.as_ref();
                let base = base.filter(|b| b.0 == this.encoding).map(|b| b.1.clone());
                (this.edits, this.encoding, base, this.lines.clone())
            }) else {
                return;
            };
            let made = cx
                .background_executor()
                .spawn(async move {
                    let base = match (base, bytes) {
                        (Some(base), _) => base,
                        (None, Some(b)) => Arc::new(marks::base(b.to_vec(), encoding)?),
                        (None, None) => Arc::default(),
                    };
                    let lines = marks::compare(&base.lines, &now);
                    Some((base, lines))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Typed on since: the next compare says.
                if this.edits != edits {
                    return;
                }
                match made {
                    Some((base, lines)) => {
                        this.changes.base = Some((encoding, base));
                        this.changes.lines = lines;
                        this.changes.made_at = Some(edits);
                    }
                    // The commit's file isn't text: nothing is marked.
                    None => {
                        this.changes.base = None;
                        this.changes.lines.clear();
                        this.changes.made_at = None;
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Puts the caret at the next change (`back`: the one before), going round at the ends.
    pub fn go_to_change(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(l) = marks::step(&self.changes.lines, self.cursor.0, back) else {
            return;
        };
        let l = l.min(self.lines.len() - 1);
        self.move_to((l, 0), false, cx);
        self.reveal_center();
    }

    /// The gutter's mark beside row `k` of line `i`: a sign, so it's told by more than its
    /// colour, and a dash where lines are gone.
    pub(super) fn change_marks(&self, i: usize, k: usize, last: bool, t: &Theme) -> Vec<gpui::Div> {
        let Some(line) = self.changes.lines.get(i) else {
            return vec![];
        };
        let mut out = vec![];
        if let Some(mark) = line.mark {
            let (sign, colour, name) = match mark {
                Mark::Added => ("+", t.ok, "added"),
                Mark::Edited => ("~", t.warn, "edited"),
            };
            out.push(
                div()
                    .debug_selector(move || format!("change-{name}-{i}"))
                    .absolute()
                    .top_0()
                    .right(px(1.))
                    .w(px(10.))
                    .text_center()
                    .text_color(colour)
                    .child(sign),
            );
        }
        let gone = |top: bool| {
            div()
                .debug_selector(move || format!("change-removed-{i}"))
                .absolute()
                .right(px(1.))
                .w(px(10.))
                .h(px(2.))
                .bg(t.danger)
                .map(|d| if top { d.top_0() } else { d.bottom_0() })
        };
        if line.removed_above && k == 0 {
            out.push(gone(true));
        }
        if line.removed_below && last {
            out.push(gone(false));
        }
        out
    }

    /// The status bar's words on the caret's line, and each line's sign, for tests.
    #[cfg(test)]
    pub(crate) fn changes_told(&self, cx: &mut Context<Self>) -> (Option<String>, String) {
        let signs = self.changes.lines.iter().map(|l| match l.mark {
            _ if l.removed_above => '^',
            _ if l.removed_below => 'v',
            Some(Mark::Added) => '+',
            Some(Mark::Edited) => '~',
            None => '.',
        });
        let signs = signs.collect();
        (self.who(cx).map(|w| w.words), signs)
    }

    #[cfg(test)]
    pub(crate) fn cursor_line(&self) -> usize {
        self.cursor.0
    }

    #[cfg(test)]
    pub(crate) fn blame_asked(&self) -> bool {
        !matches!(self.changes.blame, Blamed::NotAsked)
    }

    /// Who last changed the caret's line, with that turned on.
    pub(super) fn who(&self, cx: &mut Context<Self>) -> Option<Who> {
        if !crate::settings::prefs_ref(cx).blame {
            return None;
        }
        let only = |words: &str| {
            Some(Who {
                words: words.into(),
                more: words.into(),
            })
        };
        let not_yet = || only("Not committed yet");
        match self.changes.committed.as_ref()? {
            InCommit::Untracked => return only("Not tracked by git"),
            InCommit::New => return not_yet(),
            InCommit::At { .. } => {}
        }
        if matches!(self.changes.blame, Blamed::NotAsked) {
            cx.emit(EditorEvent::WantBlame);
        }
        // Till the marks are of this text, its lines aren't known to be the commit's.
        if self.changes.made_at != Some(self.edits) {
            return None;
        }
        let l = self.cursor.0;
        let line = self.changes.lines.get(l)?;
        let Some(old) = line.old else {
            // The empty end after the last line break isn't a line.
            let end = line.mark.is_none() && l + 1 == self.lines.len();
            return if end { None } else { not_yet() };
        };
        let at = *self.changes.base.as_ref()?.1.git_line.get(old)?;
        match &self.changes.blame {
            Blamed::NotAsked | Blamed::Reading => only("Reading blame…"),
            Blamed::Failed => only("Blame couldn't be read"),
            Blamed::Read(blame) => {
                let c = blame.line(at)?;
                let date = crate::folder::date(c.time);
                let words = format!("{}, {date} · {}", c.author, c.summary);
                let id = c.id.get(..8).unwrap_or(&c.id);
                Some(Who {
                    more: format!("{words} ({id})"),
                    words,
                })
            }
        }
    }
}
