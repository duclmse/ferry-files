//! The preview beside a pane's list: the selected file's picture, its text (coloured as code, by
//! ferry-core's `preview::highlight`), or what's known about it. Read in the background through
//! the file's `Device`, so a phone's file shows as the computer's does.

use crate::folder;
use crate::icons::Icon;
use crate::pdf::{OpenedPdf, PdfView};
use crate::theme::{theme, Theme, MONO};
use ferry_core::device::{Device, Entry};
use ferry_core::preview::{highlight, thumbs};
use gpui::{
    div, img, prelude::*, px, uniform_list, Context, FontStyle, FontWeight, HighlightStyle, Image,
    ImageFormat, ObjectFit, SharedString, StyledText, Window,
};
use std::ops::Range;
use std::sync::Arc;

/// How much of a file is read for its text.
const TEXT_MAX: u64 = 256 * 1024;
const LINE_H: f32 = 18.0;

/// A line of text, with its coloured runs: byte ranges in the line, and their kind
/// (`highlight::Kind`).
type Line = (SharedString, Vec<(Range<usize>, u8)>);

enum Shown {
    Nothing,
    Loading(String),
    Picture(String, Arc<Image>),
    /// A PDF, in the reader.
    Pdf(String, gpui::Entity<PdfView>),
    /// A PDF just opened, to put in the reader on the UI thread.
    Opened(
        String,
        Box<(
            OpenedPdf,
            Vec<[f32; 2]>,
            Vec<ferry_core::preview::pdf::Heading>,
        )>,
    ),
    Text {
        name: String,
        lines: Vec<Line>,
        cut: bool,
    },
    About(Entry),
    Failed(String),
}

pub struct Preview {
    /// Shown as wide as the list (the pane watches this), rather than narrow beside it.
    pub wide: bool,
    shown: Shown,
    /// Counts the files asked for, so a slow one doesn't replace a later one.
    asked: u64,
    /// The file shown, as (device key, path, size, mtime), so the same one isn't read again.
    showing: Option<(String, String, u64, i64)>,
}

impl Preview {
    pub fn new() -> Self {
        Preview {
            wide: false,
            shown: Shown::Nothing,
            asked: 0,
            showing: None,
        }
    }

    /// Shows `e` from `dev` (`key` names the device for the caches: "mac" or "adb:Pixel 7"), or
    /// nothing.
    pub fn show(
        &mut self,
        key: String,
        dev: Arc<Device>,
        e: Option<Entry>,
        cx: &mut Context<Self>,
    ) {
        let Some(e) = e else {
            self.showing = None;
            self.shown = Shown::Nothing;
            cx.notify();
            return;
        };
        let id = (key.clone(), e.path.clone(), e.size, e.mtime);
        if self.showing.as_ref() == Some(&id) {
            return;
        }
        self.showing = Some(id);
        self.asked += 1;
        let asked = self.asked;
        if e.dir {
            self.shown = Shown::About(e);
            cx.notify();
            return;
        }
        self.shown = Shown::Loading(e.name.clone());
        cx.notify();
        let colour = crate::settings::prefs(cx).colour;
        cx.spawn(async move |this, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move { read(&key, dev, e, colour) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    this.shown = match shown {
                        Shown::Opened(name, opened) => {
                            let (o, sizes, outline) = *opened;
                            Shown::Pdf(name, cx.new(|cx| PdfView::with(o, sizes, outline, cx)))
                        }
                        other => other,
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

fn picture_format(name: &str) -> Option<ImageFormat> {
    Some(match ext(name).as_str() {
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "png" => ImageFormat::Png,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        "svg" => ImageFormat::Svg,
        _ => return None,
    })
}

fn ext(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default()
}

/// Reads what the preview shows of `e`. Slow: on a background thread.
fn read(key: &str, dev: Arc<Device>, e: Entry, colour: bool) -> Shown {
    if ext(&e.name) == "pdf" {
        // Without PDFium, it's shown as any other file.
        match PdfView::open(key, dev.clone(), &e.path, e.size, e.mtime) {
            Some(Ok(opened)) => return Shown::Opened(e.name, Box::new(opened)),
            Some(Err(why)) => return Shown::Failed(why),
            None => return Shown::About(e),
        }
    }
    if let Some(format) = picture_format(&e.name) {
        if e.size > thumbs::MAX_SOURCE {
            return Shown::About(e);
        }
        // Big photos come shrunk, as the Tauri app's preview has them (and cached alike).
        let got = if matches!(format, ImageFormat::Svg | ImageFormat::Tiff) {
            dev.read_range(&e.path, 0, e.size)
                .map(|b| (b, format))
                .map_err(|e| e.to_string())
        } else {
            thumbs::fitted(key, &dev, &e.path, e.size, e.mtime).map(|f| match f {
                thumbs::Fitted::Smaller(b, "image/png") => (b, ImageFormat::Png),
                thumbs::Fitted::Smaller(b, _) => (b, ImageFormat::Jpeg),
                thumbs::Fitted::Original(b) => (b, format),
            })
        };
        return match got {
            Ok((bytes, format)) => {
                Shown::Picture(e.name, Arc::new(Image::from_bytes(format, bytes)))
            }
            Err(why) => Shown::Failed(why),
        };
    }
    let bytes = match dev.read_range(&e.path, 0, TEXT_MAX.min(e.size)) {
        Ok(b) => b,
        Err(why) => return Shown::Failed(why.to_string()),
    };
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return Shown::About(e);
    }
    let cut = e.size > TEXT_MAX;
    let text = match String::from_utf8(bytes) {
        Ok(t) => t,
        // Cut in the middle of a character: up to the last whole one.
        Err(err) if cut && err.utf8_error().error_len().is_none() => {
            let n = err.utf8_error().valid_up_to();
            let mut b = err.into_bytes();
            b.truncate(n);
            String::from_utf8(b).unwrap_or_default()
        }
        Err(_) => return Shown::About(e),
    };
    let colours = if colour {
        highlight::colour(&format!("{key}\n{}", e.path), &e.name, 0, &text, None)
    } else {
        Default::default()
    };
    Shown::Text {
        name: e.name,
        lines: lines(&text, colours.runs.as_deref()),
        cut,
    }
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

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let base = div()
            .size_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(t.line);
        let note = |words: String, color| {
            div()
                .p_4()
                .text_color(color)
                .child(words)
                .into_any_element()
        };
        let body = match &self.shown {
            Shown::Nothing => crate::widgets::empty_state(
                Icon::Eye,
                "No preview",
                Some("Select one file to see it here.".into()),
                t,
            )
            .into_any_element(),
            Shown::Loading(name) => note(format!("Reading {name}…"), t.muted),
            Shown::Failed(why) => note(why.clone(), t.danger),
            Shown::Picture(_, image) => div()
                .flex_1()
                .min_h_0()
                .p_3()
                .child(
                    // The picture on a card, so its edges show on any background.
                    div()
                        .size_full()
                        .p_2()
                        .rounded(crate::theme::size::r8())
                        .bg(t.hover)
                        .child(
                            img(image.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        ),
                )
                .into_any_element(),
            Shown::About(e) => about(e, t).into_any_element(),
            Shown::Pdf(_, view) => div()
                .flex_1()
                .min_h_0()
                .child(view.clone())
                .into_any_element(),
            Shown::Opened(..) => note(String::new(), t.muted),
            Shown::Text { lines, cut, .. } => {
                let n = lines.len();
                let cut = *cut;
                uniform_list(
                    "preview-lines",
                    n + cut as usize,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let t = theme(cx);
                        let Shown::Text { lines, .. } = &this.shown else {
                            return vec![];
                        };
                        range
                            .map(|i| {
                                let row = div()
                                    .id(i)
                                    .h(px(LINE_H))
                                    .flex()
                                    .flex_row()
                                    .whitespace_nowrap();
                                let Some((text, spans)) = lines.get(i) else {
                                    return row.child(
                                        div()
                                            .pl(px(48.))
                                            .text_color(t.muted)
                                            .child("The rest of the file isn't shown here."),
                                    );
                                };
                                let styled = StyledText::new(text.clone()).with_highlights(
                                    spans.iter().map(|(r, k)| (r.clone(), style_of(*k, &t))),
                                );
                                row.child(
                                    div()
                                        .w(px(40.))
                                        .flex_none()
                                        .pr_2()
                                        .text_right()
                                        .text_color(t.subtle)
                                        .child((i + 1).to_string()),
                                )
                                .child(styled)
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .font_family(MONO)
                .text_xs()
                .py_1()
                .into_any_element()
            }
        };
        let title = match &self.shown {
            Shown::Picture(name, _)
            | Shown::Pdf(name, _)
            | Shown::Text { name, .. }
            | Shown::Loading(name) => Some(name.clone()),
            Shown::About(e) => Some(e.name.clone()),
            _ => None,
        };
        let wide = self.wide;
        base.when_some(title, |d, title| {
            d.child(
                div()
                    .h(px(44.))
                    .flex_none()
                    .pl_3()
                    .pr_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(div().flex_1().truncate().child(title))
                    .child(crate::widgets::icon_button(
                        "preview-wide",
                        Icon::FitWidth,
                        if wide {
                            "Make the preview narrower"
                        } else {
                            "Make the preview wider"
                        },
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.wide = !this.wide;
                            cx.notify();
                        }),
                    )),
            )
        })
        .child(body)
    }
}

/// What's known about a file the preview doesn't show, or a folder.
fn about(e: &Entry, t: Theme) -> impl IntoElement {
    // The Info table: a label in the quiet colour, the value beside it, a hairline between.
    let row = |k: &'static str, v: String| {
        div()
            .flex()
            .flex_row()
            .gap_3()
            .py_1p5()
            .border_t_1()
            .border_color(t.line)
            .child(div().w(px(80.)).flex_none().text_color(t.muted).child(k))
            .child(div().flex_1().min_w_0().child(v))
    };
    div()
        .px_4()
        .pb_4()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(140.))
                .mb_4()
                .rounded(crate::theme::size::r8())
                .bg(t.hover)
                .child(crate::widgets::sized_icon(
                    if e.dir { Icon::Folder } else { Icon::File },
                    32.,
                    if e.dir { t.accent } else { t.subtle },
                )),
        )
        .child(div().pb_2().child(crate::widgets::panel_label("Info", t)))
        .child(row("Kind", folder::kind(e)))
        .when(!e.dir, |d| {
            d.child(row(
                "Size",
                format!("{} ({} bytes)", folder::human_size(e.size), e.size),
            ))
        })
        .child(row("Modified", folder::date(e.mtime)))
}

#[cfg(test)]
mod tests {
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
}
