//! Text: the first piece read and coloured, more pieces after it, and each line drawn.

use super::*;

/// A file as text: its first piece, coloured as code. `anyway`: even when it looks binary.
pub(super) fn text(key: &str, dev: &Device, e: Entry, colour: bool, anyway: bool) -> Shown {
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
    let (lines, stopped) = coloured(key, &e, 0, &text, next, colour);
    Shown::Text {
        name: e.name,
        lines,
        next,
        open: next.is_some() && !text.ends_with('\n'),
        stopped,
        loading: false,
        error: None,
    }
}

/// A piece's lines, coloured as code when `colour` (going on from the piece before).
pub(super) fn coloured(
    key: &str,
    e: &Entry,
    start: u64,
    text: &str,
    next: Option<u64>,
    colour: bool,
) -> (Vec<Line>, bool) {
    let c = if colour {
        highlight::colour(&format!("{key}\n{}", e.path), &e.name, start, text, next)
    } else {
        Default::default()
    };
    (lines(text, c.runs.as_deref()), c.stopped)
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
        out.push((SharedString::from(shown.replace('\t', "    ")), mine));
        start = end;
    }
    // Tabs widened change the byte offsets: those lines lose their colours.
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if line.contains('\t') {
            if let Some(l) = out.get_mut(i) {
                l.1.clear();
            }
        }
    }
    out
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
        let Some((key, dev, e)) = self.last.clone() else {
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
                    let (lines, stopped) = coloured(&key, &e, at, &text, next, colour);
                    let open = next.is_some() && !text.ends_with('\n');
                    Ok::<_, String>((lines, next, open, stopped))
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
                    stopped,
                    loading,
                    error,
                    ..
                } = &mut this.shown
                else {
                    return;
                };
                *loading = false;
                match got {
                    Ok((new, n, o, s)) => {
                        let was = lines.len();
                        let kept = add_piece(lines, new, *open);
                        // The lines changed (the last one joined) and added, before the row under.
                        this.wrapped.splice(kept..was, lines.len() - kept);
                        (*next, *open) = (n, o);
                        *stopped |= s;
                    }
                    Err(e) => *error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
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
        let styled = StyledText::new(text.clone())
            .with_highlights(spans.iter().map(|(r, k)| (r.clone(), style_of(*k, &t))));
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
