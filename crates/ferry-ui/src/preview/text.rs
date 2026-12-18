//! Text: the first piece read and coloured, more pieces after it, and each line drawn.

use super::*;

/// A file as text: its first piece, plain, with its text kept to colour as code after it's
/// shown (`colour`). `anyway`: even when it looks binary.
pub(super) fn text(dev: &Device, e: Entry, colour: bool, anyway: bool) -> Shown {
    let mut bytes = match dev.read_range(&e.path, 0, PIECE + 1) {
        Ok(b) => b,
        Err(why) => return Shown::Failed(why.to_string()),
    };
    if !anyway && bytes.iter().take(8192).any(|&b| b == 0) {
        return Shown::About(e);
    }
    let more = bytes.len() as u64 > PIECE;
    bytes.truncate(PIECE as usize);
    // Not text (only a character cut at the end of the piece is let through).
    if let Err(err) = std::str::from_utf8(&bytes) {
        if !anyway && (err.error_len().is_some() || !more) {
            return Shown::About(e);
        }
    }
    let (text, next) = piece(bytes, 0, more);
    Shown::Text {
        name: e.name,
        lines: lines(&text, None),
        next,
        open: next.is_some() && !text.ends_with('\n'),
        stopped: false,
        loading: false,
        error: None,
        uncoloured: colour.then_some(text),
    }
}

/// A piece of the text shown plain, to colour: where it starts in the file and where the next
/// one does, its text, and where its lines are: from line `line`, the first one from byte
/// `offset` of it (the piece's first line went on the last one's).
pub(crate) struct ColourJob {
    start: u64,
    next: Option<u64>,
    text: String,
    line: usize,
    offset: usize,
}

/// `piece`'s lines put after `lines`: its first line goes on the last when that was `open`.
/// Gives how many lines were there before, less the one joined.
pub(crate) fn add_piece(lines: &mut Vec<Line>, piece: Vec<Line>, open: bool) -> usize {
    let mut piece = piece.into_iter();
    if open {
        if let (Some(last), Some((text, spans))) = (lines.last_mut(), piece.next()) {
            let at = last.0.len();
            last.0 = format!("{}{text}", last.0).into();
            last.1.extend(
                spans
                    .into_iter()
                    .map(|(r, k)| (r.start + at..r.end + at, k)),
            );
            let kept = lines.len() - 1;
            lines.extend(piece);
            return kept;
        }
    }
    let kept = lines.len();
    lines.extend(piece);
    kept
}

/// The index of the line with the most characters (the first of them), 0 with none.
pub(crate) fn widest(lines: &[Line]) -> usize {
    let mut best = (0, 0);
    for (i, (text, _)) in lines.iter().enumerate() {
        // Characters are never more than bytes: a line shorter in bytes can't be wider.
        if text.len() > best.1 {
            let n = text.chars().count();
            if n > best.1 {
                best = (i, n);
            }
        }
    }
    best.0
}

/// The text as lines, each with its coloured runs (byte ranges in the line, and their kind).
pub(crate) fn lines(text: &str, runs: Option<&[(u8, u32)]>) -> Vec<Line> {
    let mut spans: Vec<(Range<usize>, u8)> = vec![];
    if let Some(runs) = runs {
        let mut at = 0;
        for &(kind, len) in runs {
            let end = at + len as usize;
            if kind != 0 {
                spans.push((at..end, kind));
            }
            at = end;
        }
    }
    let mut out = vec![];
    let mut start = 0;
    let mut si = 0;
    for line in text.split_inclusive('\n') {
        let end = start + line.len();
        let shown = line.trim_end_matches(['\n', '\r']);
        let mut mine = vec![];
        while si < spans.len() && spans[si].0.end <= start {
            si += 1;
        }
        let mut j = si;
        while j < spans.len() && spans[j].0.start < end {
            let (r, k) = &spans[j];
            let (a, b) = (
                r.start.max(start) - start,
                r.end.min(start + shown.len()) - start,
            );
            if a < b && shown.is_char_boundary(a) && shown.is_char_boundary(b) {
                mine.push((a..b, *k));
            }
            j += 1;
        }
        let (shown, mine) = expand_tabs(shown, mine);
        out.push((SharedString::from(shown), mine));
        start = end;
    }
    out
}

/// How many spaces a tab is drawn as.
const TAB: usize = 4;

/// `line` with its tabs as spaces, and its coloured `spans` moved to where their text now is.
pub(crate) fn expand_tabs(
    line: &str,
    spans: Vec<(Range<usize>, u8)>,
) -> (String, Vec<(Range<usize>, u8)>) {
    if !line.contains('\t') {
        return (line.to_string(), spans);
    }
    let moved = |o: usize| {
        o + (TAB - 1)
            * line.as_bytes()[..o.min(line.len())]
                .iter()
                .filter(|&&b| b == b'\t')
                .count()
    };
    let spans = spans
        .into_iter()
        .map(|(r, k)| (moved(r.start)..moved(r.end), k))
        .collect();
    (line.replace('\t', &" ".repeat(TAB)), spans)
}

/// The byte in the text a point is at (the nearest one when it's beside it).
fn hit(layout: &gpui::TextLayout, p: gpui::Point<gpui::Pixels>) -> usize {
    match layout.index_for_position(p) {
        Ok(i) | Err(i) => i,
    }
}

pub(crate) fn style_of(kind: u8, t: &Theme) -> HighlightStyle {
    let colour = |i: usize| Some(t.tok[i].into());
    let mut s = HighlightStyle::default();
    match kind {
        1 => {
            s.color = colour(0);
            s.font_style = Some(FontStyle::Italic);
        }
        2 | 16 => s.color = colour(1),
        3 => s.color = colour(2),
        4 => s.color = colour(3),
        5 => s.color = colour(4),
        6 => s.color = colour(5),
        7 => s.color = colour(6),
        8 => s.color = colour(7),
        9 | 12 => s.font_weight = Some(FontWeight::SEMIBOLD),
        10 | 11 | 15 => s.color = Some(t.accent.into()),
        13 => s.font_style = Some(FontStyle::Italic),
        14 => {
            s.color = Some(t.muted.into());
            s.font_style = Some(FontStyle::Italic);
        }
        // A log's levels, and its times.
        17 => {
            s.color = Some(t.danger.into());
            s.font_weight = Some(FontWeight::SEMIBOLD);
        }
        18 => {
            s.color = Some(t.warn.into());
            s.font_weight = Some(FontWeight::SEMIBOLD);
        }
        19 => s.color = colour(6),
        20 => s.color = Some(t.muted.into()),
        21 => s.color = colour(0),
        _ => {}
    }
    s
}

impl Preview {
    /// Reads the text's next piece, when there's one and it's within `TEXT_CAP`.
    pub(super) fn more(&mut self, cx: &mut Context<Self>) {
        let Shown::Text {
            next: Some(at),
            loading,
            error: None,
            ..
        } = &mut self.shown
        else {
            return;
        };
        if *loading || *at >= TEXT_CAP {
            return;
        }
        *loading = true;
        let at = *at;
        let Some((_, dev, e)) = self.last.clone() else {
            return;
        };
        let colour = crate::settings::prefs(cx).colour;
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let mut b = dev
                        .read_range(&e.path, at, PIECE + 1)
                        .map_err(|e| e.to_string())?;
                    let more = b.len() as u64 > PIECE;
                    b.truncate(PIECE as usize);
                    let (text, next) = piece(b, at, more);
                    let open = next.is_some() && !text.ends_with('\n');
                    Ok::<_, String>((lines(&text, None), next, open, text))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                let Shown::Text {
                    lines,
                    next,
                    open,
                    loading,
                    error,
                    ..
                } = &mut this.shown
                else {
                    return;
                };
                *loading = false;
                match got {
                    Ok((new, n, o, text)) => {
                        let was = lines.len();
                        let offset = if *open {
                            lines.last().map_or(0, |l| l.0.len())
                        } else {
                            0
                        };
                        let kept = add_piece(lines, new, *open);
                        // The lines changed (the last one joined) and added, before the row under.
                        this.wrapped.splice(kept..was, lines.len() - kept);
                        (*next, *open) = (n, o);
                        if colour {
                            this.colour_jobs.push_back(ColourJob {
                                start: at,
                                next: n,
                                text,
                                line: kept,
                                offset,
                            });
                            this.colour_next(cx);
                        }
                    }
                    Err(e) => *error = Some(e),
                }
                this.find_again(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The first piece read: it's coloured after it's shown, when colours are on.
    pub(super) fn text_shown(&mut self, cx: &mut Context<Self>) {
        self.colour_jobs.clear();
        if let Shown::Text {
            uncoloured, next, ..
        } = &mut self.shown
        {
            if let Some(text) = uncoloured.take() {
                self.colour_jobs.push_back(ColourJob {
                    start: 0,
                    next: *next,
                    text,
                    line: 0,
                    offset: 0,
                });
                self.colour_next(cx);
            }
        }
    }

    /// Colours the next piece waiting, unless one is being coloured: off the UI thread, then
    /// its colours go on its lines, as they're shown.
    pub(super) fn colour_next(&mut self, cx: &mut Context<Self>) {
        if self.colouring.is_some() {
            return;
        }
        let Some(job) = self.colour_jobs.pop_front() else {
            return;
        };
        let Some((key, _, e)) = self.last.clone() else {
            return;
        };
        // A log (by its name) has its times and levels coloured, unless shown another way.
        let log = self.forced.is_none() && is_log(&e.name);
        let asked = self.asked;
        let (lang, name) = (self.lang, highlight::named_as(&e.name, self.lang));
        self.colouring = Some(asked);
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    // The language picked is part of what the parser's state is kept by.
                    let file = format!("{key}\n{}\n{lang:?}", e.path);
                    let c = if log {
                        highlight::colour_log(job.start, &job.text)
                    } else {
                        highlight::colour(&file, &name, job.start, &job.text, job.next)
                    };
                    let coloured = c.runs.as_deref().map(|runs| lines(&job.text, Some(runs)));
                    (job.line, job.offset, coloured, c.stopped)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.colouring = None;
                if this.asked == asked {
                    let (line, offset, coloured, done_stopped) = done;
                    if let Shown::Text { lines, stopped, .. } = &mut this.shown {
                        *stopped |= done_stopped;
                        for (i, (_, spans)) in coloured.into_iter().flatten().enumerate() {
                            let Some(l) = lines.get_mut(line + i) else {
                                break;
                            };
                            if i == 0 && offset > 0 {
                                l.1.extend(
                                    spans
                                        .into_iter()
                                        .map(|(r, k)| (r.start + offset..r.end + offset, k)),
                                );
                            } else {
                                l.1 = spans;
                            }
                        }
                    }
                    cx.notify();
                }
                this.colour_next(cx);
            });
        })
        .detach();
    }

    /// A press on line `i`: starts a selection (a double click picks the word, a triple click
    /// the line; Shift goes on from the one there is).
    fn text_press(
        &mut self,
        i: usize,
        layout: &gpui::TextLayout,
        ev: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let Shown::Text { lines, .. } = &self.shown else {
            return;
        };
        let Some((text, _)) = lines.get(i) else {
            return;
        };
        let ix = hit(layout, ev.position).min(text.len());
        self.selecting = ev.click_count <= 1;
        self.sel = Some(match ev.click_count {
            0 | 1 => match self.sel {
                Some(s) if ev.modifiers.shift => Sel {
                    anchor: s.anchor,
                    head: (i, ix),
                },
                _ => Sel {
                    anchor: (i, ix),
                    head: (i, ix),
                },
            },
            2 => {
                let w = select::word_at(text, ix);
                Sel {
                    anchor: (i, w.start),
                    head: (i, w.end),
                }
            }
            _ => Sel {
                anchor: (i, 0),
                head: (i, text.len()),
            },
        });
        cx.notify();
    }

    /// The pointer over line `i`: with the button down, the selection goes to there.
    fn text_drag(
        &mut self,
        i: usize,
        layout: &gpui::TextLayout,
        ev: &gpui::MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.selecting {
            return;
        }
        if ev.pressed_button != Some(gpui::MouseButton::Left) {
            self.selecting = false;
            return;
        }
        let Shown::Text { lines, .. } = &self.shown else {
            return;
        };
        let Some((text, _)) = lines.get(i) else {
            return;
        };
        let head = (i, hit(layout, ev.position).min(text.len()));
        if let Some(s) = self.sel.as_mut() {
            if s.head != head {
                s.head = head;
                cx.notify();
            }
        }
    }

    /// ⌘C: copies what's selected (without the line numbers). Nothing selected: the pane's Copy.
    pub(super) fn copy_text(
        &mut self,
        _: &crate::pane::Copy,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Shown::Text { lines, .. } = &self.shown else {
            return cx.propagate();
        };
        match self.sel.filter(|s| !s.is_empty()) {
            Some(s) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(select::selected_text(
                    lines, &s,
                )));
            }
            None => cx.propagate(),
        }
    }

    /// ⌘A: selects all the text read so far.
    pub(super) fn select_all_text(
        &mut self,
        _: &crate::pane::SelectAll,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Shown::Text { lines, .. } = &self.shown else {
            return cx.propagate();
        };
        self.sel = select::all(lines);
        cx.notify();
    }

    /// The text's line `i`, numbered when `numbers`; past the last, what's going on with the rest.
    pub(super) fn text_row(
        &mut self,
        i: usize,
        numbers: bool,
        wrap: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let Shown::Text {
            lines,
            next,
            stopped,
            loading,
            error,
            ..
        } = &self.shown
        else {
            return div().into_any_element();
        };
        let num_w = (lines.len().max(1).to_string().len() as f32 * 7.5 + 14.).max(40.);
        let row = div().id(i).flex().flex_row().w_full().text_xs();
        let row = if wrap {
            row.min_h(px(LINE_H))
        } else {
            row.h(px(LINE_H)).whitespace_nowrap()
        };
        let Some((text, spans)) = lines.get(i) else {
            let foot = if let Some(e) = error {
                Some(format!("Couldn't read the rest: {e}"))
            } else if next.is_some_and(|n| n >= TEXT_CAP) {
                Some(format!(
                    "Only the first {} is shown.",
                    folder::human_size(TEXT_CAP)
                ))
            } else if *loading || next.is_some() {
                Some("Loading more…".into())
            } else if *stopped {
                Some(format!(
                    "Colours stop partway (after {}, or where colouring got slow); the rest is plain.",
                    folder::human_size(highlight::COLOUR_MAX)
                ))
            } else {
                None
            };
            let failed = error.is_some();
            return row
                .pl(px(if numbers { num_w + 8. } else { 12. }))
                .gap_2()
                .text_color(t.muted)
                .children(foot)
                .when(failed, |d| {
                    d.child(crate::widgets::icon_button(
                        "text-again",
                        Icon::Refresh,
                        "Try again",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            if let Shown::Text { error, .. } = &mut this.shown {
                                *error = None;
                            }
                            this.more(cx);
                            cx.notify();
                        }),
                    ))
                })
                .into_any_element();
        };
        // On the row, not the list: `uniform_list` lays its rows out without its own text
        // style, so a font set there is lost.
        let row = row.font_family(MONO);
        let marked = self.sel.and_then(|s| select::line_range(&s, i, text.len()));
        // The colours, then the matches found over them (the one gone to stronger), then the
        // selection over all.
        let (first, hits) = self.find.on_line(i);
        let cur = self.find.current();
        let found = hits.iter().enumerate().map(|(j, (_, r))| {
            let s = if cur == Some(first + j) {
                HighlightStyle {
                    background_color: Some(t.accent.into()),
                    color: Some(t.on_accent.into()),
                    ..Default::default()
                }
            } else {
                HighlightStyle {
                    background_color: Some(t.selected.into()),
                    ..Default::default()
                }
            };
            (r.clone(), s)
        });
        let chosen = marked.map(|m| {
            (
                m,
                HighlightStyle {
                    background_color: Some(t.text_sel.into()),
                    ..Default::default()
                },
            )
        });
        let colours = spans.iter().map(|(r, k)| (r.clone(), style_of(*k, &t)));
        let runs: Vec<_> =
            gpui::combine_highlights(gpui::combine_highlights(colours, found), chosen).collect();
        let styled = StyledText::new(text.clone()).with_highlights(runs);
        // Picking text: a press starts a selection, and the pointer going over a row with the
        // button down takes it to there. Each row knows where its own letters are.
        let (pressed, dragged) = (styled.layout().clone(), styled.layout().clone());
        let row = row
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                    this.text_press(i, &pressed, ev, window, cx)
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                this.text_drag(i, &dragged, ev, cx)
            }));
        row.when(numbers, |d| {
            d.child(
                div()
                    .w(px(num_w))
                    .flex_none()
                    .pr_2()
                    .text_right()
                    .text_color(t.subtle)
                    .child((i + 1).to_string()),
            )
        })
        .when(!numbers, |d| d.pl_3())
        .child(if wrap {
            div()
                .flex_1()
                .min_w_0()
                .pr_3()
                .child(styled)
                .into_any_element()
        } else {
            styled.into_any_element()
        })
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_cut_into_lines() {
        // "let x" with "let" a keyword (4), then a new line with a comment (1).
        let text = "let x\n// hi\n";
        let runs = [(4u8, 3u32), (0, 3), (1, 5), (0, 1)];
        let l = super::lines(text, Some(&runs));
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].0.as_ref(), "let x");
        assert_eq!(l[0].1, vec![(0..3, 4)]);
        assert_eq!(l[1].0.as_ref(), "// hi");
        assert_eq!(l[1].1, vec![(0..5, 1)]);
    }

    #[test]
    fn tabs_keep_their_colours() {
        // "\tfn x" with "fn" a keyword (4) after the tab.
        let l = lines("\tfn x\n", Some(&[(0, 1), (4, 2), (0, 2)]));
        assert_eq!(l[0].0.as_ref(), "    fn x");
        assert_eq!(l[0].1, vec![(4..6, 4)]);
        // A colour over a tab grows with it; one after two tabs moves by six.
        let (t, spans) = expand_tabs("a\t\tb", vec![(0..3, 1), (3..4, 2)]);
        assert_eq!(t, "a        b");
        assert_eq!(spans, vec![(0..9, 1), (9..10, 2)]);
    }

    #[test]
    fn the_widest_line_is_found_by_its_characters() {
        let l = lines("a\nééé\nbbbb\ncc\n", None);
        // "ééé" is 6 bytes but 3 characters; "bbbb" is wider.
        assert_eq!(widest(&l), 2);
        assert_eq!(widest(&[]), 0);
        assert_eq!(widest(&lines("one\n", None)), 0);
    }

    #[test]
    fn a_line_cut_between_pieces_is_joined() {
        let mut all = lines("one\ntw", Some(&[(2, 4)]));
        let kept = add_piece(&mut all, lines("o\nthree\n", Some(&[(4, 1)])), true);
        assert_eq!(kept, 1);
        let text: Vec<&str> = all.iter().map(|l| l.0.as_ref()).collect();
        assert_eq!(text, ["one", "two", "three"]);
        assert_eq!(all[1].1, vec![(2..3, 4)]);
        let kept = add_piece(&mut all, lines("four", None), false);
        assert_eq!((kept, all.len()), (3, 4));
    }
}
