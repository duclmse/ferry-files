//! An EPUB in the preview (the Tauri app's `src/app/preview/epub.rs`): its cover and contents,
//! or its chapters one at a time, as text. Only the book's contents list, its cover and the
//! chapter shown are read (`ferry_core::preview::peek`), not the whole book; opening it in a pane
//! (`books.rs`) is for editing.

use crate::icons::Icon;
use crate::theme::theme;
use crate::widgets::icon_button;
use ferry_core::books::epub::ChapterRef;
use ferry_core::device::Device;
use ferry_core::preview::peek;
use gpui::{
    div, img, prelude::*, px, Context, Image, ImageFormat, ObjectFit, ScrollHandle, Window,
};
use std::sync::Arc;

/// The text size, in percent of 15 px, and its bounds.
const ZOOMS: (u32, u32) = (60, 250);

pub struct EpubPeek {
    dev: Arc<Device>,
    path: String,
    size: u64,
    title: String,
    chapters: Vec<ChapterRef>,
    cover: Option<Arc<Image>>,
    /// Reading the contents, or why they couldn't be.
    opening: bool,
    error: Option<String>,
    /// The chapter shown; None: the cover and contents.
    at: Option<usize>,
    /// The chapter's text, block by block (`books::blocks`), or why it couldn't be read.
    text: Option<Result<Vec<(u8, String)>, String>>,
    asked: u64,
    zoom: u32,
    scroll: ScrollHandle,
}

pub fn picture_format(mime: &str) -> Option<ImageFormat> {
    Some(match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        "image/svg+xml" => ImageFormat::Svg,
        _ => return None,
    })
}

impl EpubPeek {
    pub fn new(dev: Arc<Device>, path: String, size: u64, cx: &mut Context<Self>) -> Self {
        let (d, p) = (dev.clone(), path.clone());
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { peek::contents(&d, &p, size, true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.opening = false;
                match got {
                    Ok(c) => {
                        this.title = c.title;
                        this.chapters = c.chapters;
                        this.cover = c.cover.and_then(|(bytes, mime)| {
                            picture_format(&mime).map(|f| Arc::new(Image::from_bytes(f, bytes)))
                        });
                    }
                    Err(e) => this.error = Some(format!("Couldn't read the book: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        EpubPeek {
            dev,
            path,
            size,
            title: String::new(),
            chapters: vec![],
            cover: None,
            opening: true,
            error: None,
            at: None,
            text: None,
            asked: 0,
            zoom: 100,
            scroll: ScrollHandle::new(),
        }
    }

    /// Shows chapter `i` (None: the cover and contents), read in the background.
    fn show(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        self.at = i;
        self.text = None;
        self.asked += 1;
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
        let Some(ch) = i.and_then(|i| self.chapters.get(i)) else {
            return;
        };
        let (dev, path, size, chapter) = (
            self.dev.clone(),
            self.path.clone(),
            self.size,
            ch.path.clone(),
        );
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    peek::chapter(&dev, &path, size, &chapter)
                        .map(|b| crate::books::blocks(&String::from_utf8_lossy(&b)))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    this.text = Some(got);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The chapter `by` away from the one shown (from the contents, the first).
    fn go(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.chapters.len() as isize;
        let to = match self.at {
            Some(i) => i as isize + by,
            None if by > 0 => 0,
            None => return,
        };
        if to < 0 {
            self.show(None, cx);
        } else if to < n {
            self.show(Some(to as usize), cx);
        }
    }

    fn set_zoom(&mut self, z: u32, cx: &mut Context<Self>) {
        self.zoom = z.clamp(ZOOMS.0, ZOOMS.1);
        cx.notify();
    }
}

impl Render for EpubPeek {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.chapters.len();
        let base = 15.0 * self.zoom as f32 / 100.0;
        let place = match self.at {
            Some(i) => format!(
                "{} of {n}: {}",
                i + 1,
                self.chapters.get(i).map_or("", |c| c.label.as_str())
            ),
            None if self.opening => "Reading the contents…".to_string(),
            None => format!("{n} chapters"),
        };
        let bar = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_3()
            .pb_2()
            .child(icon_button(
                "epub-contents",
                Icon::Contents,
                "Cover and contents",
                self.at.is_some(),
                t,
                cx.listener(|this, _, _, cx| this.show(None, cx)),
            ))
            .child(icon_button(
                "epub-prev",
                Icon::Prev,
                "Previous chapter",
                self.at.is_some(),
                t,
                cx.listener(|this, _, _, cx| this.go(-1, cx)),
            ))
            .child(icon_button(
                "epub-next",
                Icon::Next,
                "Next chapter",
                self.at.map_or(n > 0, |i| i + 1 < n),
                t,
                cx.listener(|this, _, _, cx| this.go(1, cx)),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(t.muted)
                    .child(place),
            )
            .child(icon_button(
                "epub-zoom-out",
                Icon::ZoomOut,
                "Smaller text",
                self.zoom > ZOOMS.0,
                t,
                cx.listener(|this, _, _, cx| {
                    let z = this.zoom.saturating_sub(10);
                    this.set_zoom(z, cx)
                }),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .child(format!("{}%", self.zoom)),
            )
            .child(icon_button(
                "epub-zoom-in",
                Icon::ZoomIn,
                "Bigger text",
                self.zoom < ZOOMS.1,
                t,
                cx.listener(|this, _, _, cx| {
                    let z = this.zoom + 10;
                    this.set_zoom(z, cx)
                }),
            ));
        let body = div()
            .id("epub-peek")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_5()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .text_size(px(base))
            .line_height(gpui::relative(1.55));
        let body = match (&self.error, self.at, &self.text) {
            (Some(e), _, _) => body.child(div().text_color(t.danger).child(e.clone())),
            (None, None, _) => {
                body.when_some(self.cover.clone(), |d, c| {
                    d.child(
                        img(c)
                            .max_h(px(360.))
                            .w_full()
                            .object_fit(ObjectFit::Contain),
                    )
                })
                .when(!self.title.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(base * 1.3))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.title.clone()),
                    )
                })
                .child(div().flex().flex_col().children(
                    self.chapters.iter().enumerate().map(|(i, ch)| {
                        div()
                            .id(("epub-ch", i))
                            .pl(px(12. * ch.depth.saturating_sub(1) as f32 + 8.))
                            .pr_2()
                            .py_0p5()
                            .rounded_md()
                            .truncate()
                            .hover(|s| s.bg(t.hover))
                            .child(if ch.label.is_empty() {
                                ch.path.clone()
                            } else {
                                ch.label.clone()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.show(Some(i), cx)))
                    }),
                ))
            }
            (None, Some(_), None) => body.child(div().text_color(t.muted).child("Reading…")),
            (None, Some(_), Some(Err(e))) => body.child(
                div()
                    .text_color(t.danger)
                    .child(format!("Couldn't read the chapter: {e}")),
            ),
            (None, Some(i), Some(Ok(blocks))) => body
                .when(blocks.is_empty(), |d| {
                    d.child(div().text_color(t.muted).child("No text in this chapter."))
                })
                .children(blocks.iter().map(|(h, words)| {
                    div()
                        .when(*h > 0, |d| {
                            d.font_weight(gpui::FontWeight::BOLD).text_size(px(base
                                * match h {
                                    1 => 1.45,
                                    2 => 1.25,
                                    _ => 1.1,
                                }))
                        })
                        .child(words.clone())
                }))
                .when_some(self.chapters.get(i + 1).cloned(), |d, next| {
                    d.child(
                        div()
                            .id("epub-on")
                            .mt_4()
                            .py_2()
                            .text_color(t.accent)
                            .cursor_pointer()
                            .child(format!("Next: {}", next.label))
                            .on_click(cx.listener(|this, _, _, cx| this.go(1, cx))),
                    )
                }),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .child(body)
    }
}
