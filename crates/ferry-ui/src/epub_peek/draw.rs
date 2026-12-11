//! Drawing the chapter: its blocks, and each paragraph's text, marks and selection.

use super::*;

/// How the blocks of the chapter shown are drawn.
pub(super) struct Draw {
    pub(super) doc: Rc<Doc>,
    pub(super) pictures: Rc<HashMap<String, Picture>>,
    pub(super) marks: Rc<Marks>,
    pub(super) current: Option<usize>,
    pub(super) sel: Option<Sel>,
    pub(super) spots: Spots,
    pub(super) base: f32,
    pub(super) t: Theme,
}

impl Draw {
    pub(super) fn block(&self, ix: usize) -> gpui::AnyElement {
        let first = self.doc.first[ix];
        match &self.doc.ch.blocks[ix] {
            Block::Text(p) => self.para(first, p),
            Block::Row(cells) => div()
                .flex()
                .flex_row()
                .gap_3()
                .children(
                    cells
                        .iter()
                        .enumerate()
                        .map(|(c, p)| div().flex_1().min_w_0().child(self.para(first + c, p))),
                )
                .into_any_element(),
            Block::Picture { src, alt } => match self.pictures.get(src) {
                Some(pic) => crate::books::picture_block(Some(pic)),
                None if alt.is_empty() => div().into_any_element(),
                None => div()
                    .text_color(self.t.muted)
                    .child(format!("[{alt}]"))
                    .into_any_element(),
            },
            Block::Rule => div().my_2().h(px(1.)).bg(self.t.line).into_any_element(),
        }
    }

    /// Paragraph (unit) `u`: its words with their formatting, the matches and the selection.
    pub(super) fn para(&self, u: usize, p: &Para) -> gpui::AnyElement {
        let t = self.t;
        let spans = p.spans.iter().map(|s| {
            let mut h = HighlightStyle::default();
            if s.bold {
                h.font_weight = Some(gpui::FontWeight::BOLD);
            }
            if s.italic {
                h.font_style = Some(FontStyle::Italic);
            }
            if s.mono {
                h.background_color = Some(t.hover.into());
            }
            if s.link.is_some() {
                h.color = Some(t.accent.into());
                h.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(t.accent.into()),
                    wavy: false,
                });
            }
            (s.range.clone(), h)
        });
        let mark = HighlightStyle {
            background_color: Some(t.selected.into()),
            ..Default::default()
        };
        let picked = HighlightStyle {
            background_color: Some(t.accent.into()),
            color: Some(t.on_accent.into()),
            ..Default::default()
        };
        let first = self.marks.before.get(u).copied().unwrap_or(0);
        let marks = self
            .marks
            .per_unit
            .get(u)
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(j, &(a, b))| {
                (
                    a..b,
                    if self.current == Some(first + j) {
                        picked
                    } else {
                        mark
                    },
                )
            });
        let chosen = HighlightStyle {
            background_color: Some(t.text_sel.into()),
            ..Default::default()
        };
        let sel = self
            .sel
            .and_then(|s| s.range(u, p.text.len()))
            .map(|r| (r, chosen));
        let runs: Vec<_> = combine_highlights(combine_highlights(spans, marks), sel).collect();
        let text = crate::books::prose(SharedString::from(p.text.clone())).with_highlights(runs);
        let layout = text.layout();
        let spots = self.spots.clone();
        let words = div()
            .relative()
            .child(text)
            // Where the words ended up on screen, once they're placed: for the mouse.
            .child(
                canvas(
                    move |b, _, _| {
                        spots.borrow_mut().insert(u, (b, layout));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        let size = match p.level {
            0 => self.base,
            1 => self.base * 1.45,
            2 => self.base * 1.25,
            _ => self.base * 1.1,
        };
        let body = div()
            .flex_1()
            .min_w_0()
            .text_size(px(size))
            .when(p.level > 0, |d| d.font_weight(gpui::FontWeight::BOLD))
            .when(p.pre, |d| {
                d.font_family(crate::theme::MONO)
                    .text_size(px(self.base * 0.9))
            })
            .child(words);
        div()
            .flex()
            .flex_row()
            .gap_2()
            .pl(px(18. * p.indent as f32))
            .when(p.quote, |d| {
                d.border_l_2()
                    .border_color(t.line)
                    .pl_3()
                    .text_color(t.muted)
            })
            .when_some(p.marker.clone(), |d, m| {
                d.child(
                    div()
                        .flex_none()
                        .min_w(px(self.base * 1.2))
                        .text_color(t.muted)
                        .child(m),
                )
            })
            .child(body)
            .into_any_element()
    }
}
