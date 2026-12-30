//! Buttons in the gutter that run a piece of the text: a request file's request, an SQL script's
//! statement. The owner says where the pieces start and runs the one asked for (`set_runs`);
//! they're found again off the UI thread a moment after each edit, the buttons staying beside
//! their lines meanwhile.

use super::*;
use crate::theme::{Theme, size};
use crate::widgets::{Named, Tip, sized_icon};
use gpui::Task;
use std::sync::Arc;
use std::time::Duration;

/// Where each piece's button goes, and the bytes to run, in the order they're written.
type Starts = Vec<(usize, Range<usize>)>;

/// Finds the pieces in the text; the error says why it can't be read.
type Find = Arc<dyn Fn(&str) -> Result<Starts, String> + Send + Sync>;

/// Text longer than this has no buttons: its pieces would be found again after every edit.
const MAX: usize = 8 * 1024 * 1024;
/// What the gutter is wider by, for a button beside a line number of five digits.
const ROOM: f32 = 14.0;

/// What the owner of a text runs of it.
#[derive(Clone)]
pub struct Runs {
    /// One piece, in a word: "request".
    pub noun: &'static str,
    /// What its button says it does.
    pub tip: &'static str,
    pub find: Find,
    /// Runs one, by its bytes.
    pub run: Run,
}

#[derive(Default)]
pub(super) struct Buttons {
    runs: Option<Runs>,
    /// The lines with a button, as last found, moved along by edits since.
    pub(super) lines: Vec<bool>,
    /// There was a button since `set_runs`: the gutter stays wide, so the text doesn't jump as
    /// the last one goes and comes back.
    wide: bool,
    /// The finding to come: another takes its place.
    task: Option<Task<()>>,
}

impl Editor {
    /// What can be run of this text (None: nothing).
    pub fn set_runs(&mut self, runs: Option<Runs>, cx: &mut Context<Self>) {
        self.runs = Buttons {
            runs,
            ..Default::default()
        };
        self.find_runs(false, cx);
        cx.notify();
    }

    /// The width left of the text.
    pub(super) fn gutter(&self) -> f32 {
        GUTTER + if self.runs.wide { ROOM } else { 0. }
    }

    /// Finds the lines with a button again, off the UI thread: after an edit, a moment after the
    /// last one.
    pub(super) fn find_runs(&mut self, typed: bool, cx: &mut Context<Self>) {
        let Some(find) = self.runs.runs.as_ref().map(|r| r.find.clone()) else {
            return;
        };
        self.runs.task = Some(cx.spawn(async move |this, cx| {
            if typed {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
            }
            let Ok((edits, now)) = this.update(cx, |this, _| {
                (this.edits, (this.size <= MAX).then(|| this.lines.clone()))
            }) else {
                return;
            };
            let got = cx
                .background_executor()
                .spawn(async move {
                    let Some(now) = now else {
                        return Ok(vec![]);
                    };
                    let found = find(&now.join("\n"))?;
                    Ok::<_, String>(lines_of(&now, &found))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Text that can't be read as it is, half typed, keeps the buttons it had.
                if this.edits == edits
                    && let Ok(lines) = got
                {
                    this.runs.wide |= lines.contains(&true);
                    this.runs.lines = lines;
                    cx.notify();
                }
            });
        }));
    }

    /// Runs the piece that starts on line `line`, found in the text as it is now; of several
    /// there, one is chosen first.
    fn run_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.stop_choosing(cx);
        let Some(runs) = self.runs.runs.clone() else {
            return;
        };
        let (edits, now) = (self.edits, self.lines.clone());
        cx.spawn(async move |this, cx| {
            let find = runs.find.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let mut found = find(&now.join("\n"))?;
                    let from = bytes_of(&now[..line.min(now.len())]);
                    let to = from + now.get(line).map_or(0, |l| l.len());
                    found.retain(|(at, _)| (from..=to).contains(at));
                    Ok::<_, String>(found)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Typed on since: the line may be another one.
                if this.edits != edits {
                    return;
                }
                let mut at: Vec<_> = match got {
                    Ok(found) => found.into_iter().map(|f| f.1).collect(),
                    Err(e) => {
                        this.note = Some((e, true));
                        cx.notify();
                        return;
                    }
                };
                if at.len() > 1 {
                    // A choice is open only while nothing is selected.
                    this.anchor = None;
                    let pieces = Pieces {
                        at,
                        noun: runs.noun,
                        all: None,
                        run: runs.run,
                    };
                    this.choose(pieces, cx);
                } else if let Some(at) = at.pop() {
                    // Not now: the owner reads this editor, which is being changed.
                    cx.defer(move |cx| (runs.run)(Some(at), cx));
                }
            });
        })
        .detach();
    }

    /// Line `i`'s button, on its first row.
    pub(super) fn run_button(
        &self,
        i: usize,
        k: usize,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let tip = self.runs.runs.as_ref()?.tip;
        if k > 0 || self.runs.lines.get(i) != Some(&true) {
            return None;
        }
        let side = line_h().min(18.);
        Some(
            div()
                .id(("ed-run", i))
                .debug_selector(move || format!("ed-run-{i}"))
                .button_named(tip)
                .absolute()
                .left(px(3.))
                .top(px(((line_h() - side) / 2.).floor()))
                .size(px(side))
                .flex()
                .items_center()
                .justify_center()
                .rounded(size::r8())
                .cursor_default()
                .hover(|s| s.bg(t.hover_strong))
                .active(|s| s.bg(t.line_strong))
                .child(sized_icon(Icon::Play, 12., t.ok))
                .tooltip(move |_, cx| Tip::view(tip.into(), cx))
                // The text under it isn't clicked: the caret and the selection stay.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus(window, cx);
                    this.run_line(i, cx);
                })),
        )
    }

    /// The lines with a button, counted from 0, for tests.
    #[cfg(test)]
    pub(crate) fn run_lines(&self) -> Vec<usize> {
        let on = self.runs.lines.iter().enumerate().filter(|l| *l.1);
        on.map(|l| l.0).collect()
    }
}

/// Which of `lines` a piece starts on.
fn lines_of(lines: &[String], found: &Starts) -> Vec<bool> {
    let mut out = vec![false; lines.len()];
    let mut starts: Vec<usize> = found.iter().map(|f| f.0).collect();
    starts.sort_unstable();
    let mut starts = starts.into_iter().peekable();
    let mut end = 0;
    for (l, on) in lines.iter().zip(&mut out) {
        // Its break is the line's too.
        end += l.len() + 1;
        while starts.next_if(|s| *s < end).is_some() {
            *on = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::lines_of;

    #[test]
    fn a_piece_is_on_the_line_it_starts_on() {
        let lines: Vec<String> = ["é;b", "", "c"].map(String::from).into();
        let at = |s: &[usize]| lines_of(&lines, &s.iter().map(|&s| (s, s..s)).collect());
        assert_eq!(at(&[0, 3]), [true, false, false]);
        assert_eq!(at(&[6]), [false, false, true]);
        assert_eq!(at(&[]), [false; 3]);
    }
}
