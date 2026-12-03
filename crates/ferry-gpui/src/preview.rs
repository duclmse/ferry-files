//! The preview beside a pane's list: the selected file's picture, its text (coloured as code, by
//! ferry-core's `preview::highlight`), or what's known about it. Read in the background through
//! the file's `Device`, so a phone's file shows as the computer's does.

use crate::epub_peek::{EpubPeek, EpubPeekEvent};
use crate::folder;
use crate::hex::HexView;
use crate::icons::Icon;
use crate::pdf::{OpenedPdf, PdfPrefs, PdfView};
use crate::theme::{theme, Theme, MONO};
use ferry_core::device::{Device, Entry};
use ferry_core::preview::text::{piece, PIECE, TEXT_CAP};
use ferry_core::preview::{archive, highlight, media, thumbs};
use gpui::{
    div, img, list, prelude::*, px, uniform_list, AnyElement, Context, FontStyle, FontWeight,
    HighlightStyle, Image, ImageFormat, ListAlignment, ListState, ObjectFit, SharedString,
    StyledText, Window,
};
use std::ops::Range;
use std::sync::Arc;

mod fonts;
mod loading;
mod pictures;
mod text;

use self::fonts::{font_data, FONT_EXTS, FONT_MAX};
use self::loading::{about, ext, picture_format};
use self::pictures::{turn, turned_size};
use self::text::text;
pub use pictures::is_picture;
pub(crate) use text::{lines, style_of};

const LINE_H: f32 = 18.0;

/// A line of text, with its coloured runs: byte ranges in the line, and their kind
/// (`highlight::Kind`).
type Line = (SharedString, Vec<(Range<usize>, u8)>);

/// A way to show a file other than its own, picked by the user.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum As {
    Text,
    Bytes,
    Zip,
}

/// Whether a file of this name is shown as a ZIP's contents.
pub(crate) fn is_zip(name: &str) -> bool {
    ZIP_EXTS.contains(&loading::ext(name).as_str())
}

/// Packed files' names that make a file shown as a ZIP's contents.
const ZIP_EXTS: &[&str] = &[
    "zip", "apk", "jar", "cbz", "xapk", "ipa", "aar", "war", "whl", "vsix", "nupkg",
];

/// A line of a ZIP's contents: how deep, the name, whether a folder, and its unpacked size.
#[derive(Debug, PartialEq)]
pub(crate) struct ZipRow {
    depth: usize,
    name: String,
    dir: bool,
    size: u64,
}

enum Shown {
    Nothing,
    /// Several items picked: how many, and their size.
    Several(usize, u64),
    Loading(String),
    /// A picture, with its width and height when its header gives them.
    Picture(String, Arc<Image>, Option<(u32, u32)>),
    /// The bytes, in the hex view.
    Bytes(String, gpui::Entity<HexView>),
    /// A file to show in the hex view, made on the UI thread.
    ToBytes(Entry),
    /// An EPUB, its contents and chapters (`epub_peek.rs`); and one to make on the UI thread.
    Epub(String, gpui::Entity<EpubPeek>),
    ToEpub(Entry),
    Zip {
        name: String,
        rows: Vec<ZipRow>,
        total: u64,
    },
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
    /// Text, read a piece at a time (`text::piece`) as it's scrolled, up to `TEXT_CAP`.
    Text {
        name: String,
        lines: Vec<Line>,
        /// Where the next piece starts, while the file goes on.
        next: Option<u64>,
        /// The last line goes on in the next piece.
        open: bool,
        /// Colours stopped partway: the rest is plain.
        stopped: bool,
        loading: bool,
        error: Option<String>,
    },
    /// A font file, its letters drawn in it: the family it's loaded as.
    Font(String, SharedString),
    /// A font file's bytes, to load on the UI thread.
    FontBytes(Entry, Vec<u8>),
    About(Entry),
    Failed(String),
}

/// What the preview asks of the pane.
pub enum PreviewEvent {
    /// Show the picture before (-1) or after (1) this one in the folder.
    Step(isize),
    /// The settings changed here (wrapping, line numbers): to be saved.
    Prefs,
    /// Open the book at this path, on the device shown, to edit it.
    EditBook(String),
}

impl gpui::EventEmitter<PreviewEvent> for Preview {}

pub struct Preview {
    /// Shown as wide as the list (the pane watches this), rather than narrow beside it.
    pub wide: bool,
    /// The picture's zoom (None: fitted to the preview) and quarter turns to the right; the
    /// turned copy, made when it's first drawn; and the room it's fitted in, as last drawn.
    zoom: Option<f32>,
    turns: u8,
    turned: Option<(u8, Arc<gpui::RenderImage>)>,
    /// The turn being made in the background.
    turning: Option<u8>,
    /// Pictures to free from the window's atlas at the next render (GPUI frees only the windows
    /// not being updated, so doing it in a handler would free nothing).
    doomed: Vec<Arc<gpui::RenderImage>>,
    /// The picture shown as decoded, to free when another is shown.
    pic_render: Option<Arc<gpui::RenderImage>>,
    stage: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
    shown: Shown,
    /// Counts the files asked for, so a slow one doesn't replace a later one.
    asked: u64,
    /// The file shown, as (device key, path, size, mtime), so the same one isn't read again.
    showing: Option<(String, String, u64, i64)>,
    /// What's shown, to show again another way.
    last: Option<(String, Arc<Device>, Entry)>,
    /// The way it's shown, when the user picked one; forgotten with the next file.
    forced: Option<As>,
    /// The text's lines when they wrap (their heights differ), and one more under them.
    wrapped: ListState,
    /// Font files loaded for their samples (path and time changed), and their family.
    fonts: std::collections::HashMap<(String, i64), SharedString>,
    /// The picture shown full screen; whether the window was made full screen for it, and what
    /// had the keys before.
    full: bool,
    full_os: bool,
    back_focus: Option<gpui::FocusHandle>,
    /// The keys, while the picture is full screen.
    focus: gpui::FocusHandle,
    /// What the PDF reader (its night turned on or off) or the book (Edit) asks, passed on.
    view_sub: Option<gpui::Subscription>,
}

impl Preview {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Preview {
            full: false,
            full_os: false,
            back_focus: None,
            focus: cx.focus_handle(),
            view_sub: None,
            wide: false,
            shown: Shown::Nothing,
            asked: 0,
            showing: None,
            last: None,
            forced: None,
            wrapped: ListState::new(0, ListAlignment::Top, px(400.)),
            fonts: Default::default(),
            zoom: None,
            turns: 0,
            turned: None,
            turning: None,
            doomed: Vec::new(),
            pic_render: None,
            stage: Default::default(),
        }
    }

    /// Frees the picture shown (and its turned copy) before something else is shown.
    pub(super) fn free_picture(&mut self, cx: &mut Context<Self>) {
        if let Shown::Picture(_, image, _) = &self.shown {
            image.clone().remove_asset(cx);
        }
        if let Some(r) = self.pic_render.take() {
            self.doomed.push(r);
        }
        // A turned copy belongs to the picture it was made from.
        self.clear_turned();
        // A PDF's pages are in the atlas too: freed at this preview's next render.
        if let Shown::Pdf(_, view) = &self.shown {
            let pages = view.update(cx, |v, _| v.take_images());
            self.doomed.extend(pages);
        }
    }

    /// Forgets the turned copy, freeing its picture.
    fn clear_turned(&mut self) {
        self.turning = None;
        if let Some((_, old)) = self.turned.take() {
            self.doomed.push(old);
        }
    }

    /// Shows that several items are picked, `bytes` in all.
    pub fn several(&mut self, n: usize, bytes: u64, cx: &mut Context<Self>) {
        self.showing = None;
        self.last = None;
        self.asked += 1;
        self.free_picture(cx);
        self.shown = Shown::Several(n, bytes);
        cx.notify();
    }

    /// Shows the file shown now another way (`None`: its own).
    fn show_as(&mut self, how: Option<As>, cx: &mut Context<Self>) {
        self.forced = how;
        self.showing = None;
        self.load(cx);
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
            // A file still being read is no longer wanted.
            self.asked += 1;
            self.showing = None;
            self.last = None;
            self.free_picture(cx);
            self.shown = Shown::Nothing;
            cx.notify();
            return;
        };
        let id = (key.clone(), e.path.clone(), e.size, e.mtime);
        if self.showing.as_ref() == Some(&id) {
            return;
        }
        if self.last.as_ref().map(|l| &l.2.path) != Some(&e.path) {
            self.forced = None;
            self.zoom = None;
            self.turns = 0;
            self.clear_turned();
        }
        self.last = Some((key, dev, e));
        self.load(cx);
    }

    /// Stores changed settings and asks for them to be saved.
    fn set_prefs(&mut self, p: crate::settings::Prefs, cx: &mut Context<Self>) {
        cx.set_global(p);
        cx.emit(PreviewEvent::Prefs);
        cx.notify();
    }
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        for old in std::mem::take(&mut self.doomed) {
            cx.drop_image(old, Some(window));
        }
        // A picture's size, its own (from its header, else as decoded) and turned, and the
        // turned copy when it's turned.
        let mut natural = None;
        if let Shown::Picture(_, image, dims) = &self.shown {
            let (image, dims) = (image.clone(), *dims);
            let decoded = image.use_render_image(window, cx);
            self.pic_render = decoded.clone();
            let own = dims.map(|(w, h)| (w as f32, h as f32)).or_else(|| {
                decoded.as_ref().map(|r| {
                    let s = r.size(0);
                    (s.width.0 as f32, s.height.0 as f32)
                })
            });
            if self.turns == 0 {
                self.turning = None;
                if let Some((_, old)) = self.turned.take() {
                    cx.drop_image(old, Some(window));
                }
            } else if self.turned.as_ref().map(|x| x.0) != Some(self.turns)
                && self.turning != Some(self.turns)
            {
                // Turned off the UI thread; until it's done the picture shows as it was.
                if let Some(r) = decoded {
                    self.turning = Some(self.turns);
                    let (turns, asked) = (self.turns, self.asked);
                    cx.spawn(async move |this, cx| {
                        let out = cx
                            .background_executor()
                            .spawn(async move { turn(&r, turns) })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.asked != asked || this.turns != turns {
                                return;
                            }
                            if let Some(img) = out {
                                if let Some((_, old)) = this.turned.take() {
                                    // From an async callback no window is being updated.
                                    cx.drop_image(old, None);
                                }
                                this.turned = Some((turns, Arc::new(img)));
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            let drawn_turns = match &self.turned {
                Some((t, _)) => *t,
                None => 0,
            };
            natural = own.map(|s| turned_size(s, drawn_turns));
        }
        // Full screen only while a picture is shown, or the next one is being read.
        let next_is_picture = matches!(self.shown, Shown::Loading(_))
            && self.last.as_ref().is_some_and(|l| is_picture(&l.2.name));
        if self.full && !matches!(self.shown, Shown::Picture(..)) && !next_is_picture {
            self.set_full(false, window, cx);
        }
        let full = self.full;
        let base = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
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
            Shown::Several(n, bytes) => crate::widgets::empty_state(
                Icon::File,
                format!("{n} items picked"),
                Some(format!("{} in all.", folder::human_size(*bytes)).into()),
                t,
            )
            .into_any_element(),
            // The next picture is being read: stay full screen, on black, and keep the keys.
            Shown::Loading(name) if full => {
                let vp = window.viewport_size();
                let shown = div()
                    .id("picture-full")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::full_keys))
                    .w(vp.width)
                    .h(vp.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::black())
                    .text_color(t.muted)
                    .child(format!("Reading {name}…"));
                div()
                    .flex_1()
                    .child(note(
                        "Shown full screen (F or Esc to leave).".into(),
                        t.muted,
                    ))
                    .child(
                        gpui::deferred(
                            gpui::anchored()
                                .position(gpui::point(px(0.), px(0.)))
                                .child(shown),
                        )
                        .with_priority(2),
                    )
                    .into_any_element()
            }
            Shown::Loading(name) => note(format!("Reading {name}…"), t.muted),
            Shown::Bytes(_, view) => div()
                .flex_1()
                .min_h_0()
                .child(view.clone())
                .into_any_element(),
            Shown::ToBytes(_) | Shown::ToEpub(_) => note(String::new(), t.muted),
            Shown::Epub(_, view) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(view.clone())
                .into_any_element(),
            Shown::Zip { rows, total, .. } => {
                let more = (*total as usize).saturating_sub(rows.len());
                let n = rows.len();
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        uniform_list(
                            "zip-rows",
                            n,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                let t = theme(cx);
                                let Shown::Zip { rows, .. } = &this.shown else {
                                    return vec![];
                                };
                                range
                                    .filter_map(|i| rows.get(i).map(|r| (i, r)))
                                    .map(|(i, r)| {
                                        div()
                                            .id(i)
                                            .h(px(26.))
                                            .mx_1p5()
                                            .px_2()
                                            .pl(px(8. + 16. * r.depth as f32))
                                            .rounded(crate::theme::size::r8())
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .hover(|s| s.bg(t.hover))
                                            .child(crate::widgets::icon(
                                                if r.dir { Icon::Folder } else { Icon::File },
                                                if r.dir { t.accent } else { t.subtle },
                                            ))
                                            .child(div().flex_1().truncate().child(r.name.clone()))
                                            .when(!r.dir, |d| {
                                                d.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(t.subtle)
                                                        .child(folder::human_size(r.size)),
                                                )
                                            })
                                    })
                                    .collect()
                            }),
                        )
                        .flex_1(),
                    )
                    .when(more > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px_3()
                                .py_1p5()
                                .text_xs()
                                .text_color(t.subtle)
                                .child(format!("{more} more items aren't listed.")),
                        )
                    })
                    .into_any_element()
            }
            Shown::Failed(why) => note(why.clone(), t.danger),
            Shown::Picture(_, image, _) => {
                let source: gpui::ImageSource = match &self.turned {
                    Some((_, r)) => r.clone().into(),
                    None => image.clone().into(),
                };
                let stage = self.stage.clone();
                let picture = match (self.zoom, natural) {
                    (Some(z), Some((w, h))) => div()
                        .id("picture-stage")
                        .size_full()
                        .overflow_scroll()
                        .child(
                            img(source)
                                .flex_none()
                                .w(px(w * z))
                                .h(px(h * z))
                                .object_fit(ObjectFit::Fill),
                        )
                        .into_any_element(),
                    _ => img(source)
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                };
                // The picture on a card, so its edges show on any background; full screen, on
                // black.
                let card = div()
                    .relative()
                    .size_full()
                    .when(!full, |d| {
                        d.p_2().rounded(crate::theme::size::r8()).bg(t.hover)
                    })
                    .child(
                        gpui::canvas(
                            move |b, _, _| {
                                stage.set((f32::from(b.size.width), f32::from(b.size.height)))
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .child(picture);
                let bar = self.picture_bar(natural, t, cx);
                if full {
                    let vp = window.viewport_size();
                    let shown = div()
                        .id("picture-full")
                        .track_focus(&self.focus)
                        .on_key_down(cx.listener(Self::full_keys))
                        .w(vp.width)
                        .h(vp.height)
                        .flex()
                        .flex_col()
                        .bg(gpui::black())
                        .child(div().flex_1().min_h_0().child(card))
                        .child(div().flex_none().bg(t.overlay).child(bar));
                    div()
                        .flex_1()
                        .child(note(
                            "Shown full screen (F or Esc to leave).".into(),
                            t.muted,
                        ))
                        .child(
                            gpui::deferred(
                                gpui::anchored()
                                    .position(gpui::point(px(0.), px(0.)))
                                    .child(shown),
                            )
                            .with_priority(2),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(div().flex_1().min_h_0().p_3().child(card))
                        .child(bar)
                        .into_any_element()
                }
            }
            Shown::Font(_, family) => {
                let sample = |size: f32| {
                    div()
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .gap_3()
                        .child(
                            div()
                                .w(px(24.))
                                .flex_none()
                                .text_xs()
                                .text_color(t.subtle)
                                .child(format!("{size}")),
                        )
                        .child(
                            div()
                                .font_family(family.clone())
                                .text_size(px(size))
                                .child("The quick brown fox jumps over the lazy dog"),
                        )
                };
                div()
                    .id("font-sample")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .font_family(family.clone())
                            .text_size(px(20.))
                            .pb_2()
                            .child("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
                            .child("abcdefghijklmnopqrstuvwxyz")
                            .child("0123456789 !?&@#%(){}"),
                    )
                    .children([12., 16., 24., 36., 56.].map(sample))
                    .into_any_element()
            }
            Shown::FontBytes(..) => note(String::new(), t.muted),
            Shown::About(e) => {
                let mut ways = vec![(As::Text, "Show as text"), (As::Bytes, "Show the bytes")];
                if !ZIP_EXTS.contains(&ext(&e.name).as_str()) {
                    ways.push((As::Zip, "Show as a ZIP"));
                }
                about(e, t)
                    .when(!e.dir, |d| {
                        d.child(div().pt_3().flex().flex_row().flex_wrap().gap_2().children(
                            ways.into_iter().map(|(how, label)| {
                                crate::widgets::word_button(
                                    label,
                                    None,
                                    label,
                                    false,
                                    t,
                                    cx.listener(move |this, _, _, cx| this.show_as(Some(how), cx)),
                                )
                            }),
                        ))
                    })
                    .into_any_element()
            }
            Shown::Pdf(_, view) => div()
                .flex_1()
                .min_h_0()
                .child(view.clone())
                .into_any_element(),
            Shown::Opened(..) => note(String::new(), t.muted),
            Shown::Text { lines, next, .. } => {
                let prefs = crate::settings::prefs(cx);
                let (wrap, numbers) = (prefs.wrap_text, prefs.line_numbers);
                let n = lines.len();
                if n == 0 && next.is_none() {
                    note("Empty".into(), t.muted)
                } else if wrap {
                    let me = cx.entity().downgrade();
                    list(self.wrapped.clone(), move |i, _, cx| {
                        let Some(me) = me.upgrade() else {
                            return div().into_any_element();
                        };
                        me.update(cx, |this, cx| this.text_row(i, numbers, true, cx))
                    })
                    .flex_1()
                    .font_family(MONO)
                    .text_xs()
                    .py_1()
                    .into_any_element()
                } else {
                    uniform_list(
                        "preview-lines",
                        n + 1,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            if range.end + 40 >= n {
                                this.more(cx);
                            }
                            range
                                .map(|i| this.text_row(i, numbers, false, cx))
                                .collect()
                        }),
                    )
                    .with_horizontal_sizing_behavior(
                        gpui::ListHorizontalSizingBehavior::Unconstrained,
                    )
                    .flex_1()
                    .py_1()
                    .into_any_element()
                }
            }
        };
        let title = match &self.shown {
            Shown::Picture(name, ..)
            | Shown::Pdf(name, _)
            | Shown::Bytes(name, _)
            | Shown::Epub(name, _)
            | Shown::Zip { name, .. }
            | Shown::Text { name, .. }
            | Shown::Font(name, _)
            | Shown::Loading(name) => Some(name.clone()),
            Shown::About(e) => Some(e.name.clone()),
            _ => None,
        };
        // Beside the name: the size, and a picture's width × height.
        let mut measures: Vec<String> = vec![];
        if let Some((_, _, e)) = &self.last {
            if !e.dir && title.is_some() {
                measures.push(folder::human_size(e.size));
            }
        }
        if let Shown::Picture(_, _, Some((w, h))) = &self.shown {
            measures.push(format!("{w} × {h}"));
        }
        let measures = measures.join(" · ");
        let forced = self.forced.is_some();
        let wide = self.wide;
        let is_text = matches!(self.shown, Shown::Text { .. });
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
                    .gap_2()
                    .child(div().min_w_0().truncate().child(title))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(t.subtle)
                            .child(measures),
                    )
                    .child(div().flex_1())
                    .when(forced, |d| {
                        d.child(crate::widgets::icon_button(
                            "preview-own-way",
                            Icon::Eye,
                            "Show it as usual",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.show_as(None, cx)),
                        ))
                    })
                    .when(is_text, |d| {
                        let p = crate::settings::prefs(cx);
                        d.child(crate::widgets::icon_button(
                            "preview-wrap",
                            Icon::Wrap,
                            if p.wrap_text {
                                "Wrap long lines: on"
                            } else {
                                "Wrap long lines: off"
                            },
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                let mut p = crate::settings::prefs(cx);
                                p.wrap_text = !p.wrap_text;
                                this.set_prefs(p, cx);
                            }),
                        ))
                        .child(crate::widgets::icon_button(
                            "preview-numbers",
                            Icon::LineNumbers,
                            if p.line_numbers {
                                "Line numbers: on"
                            } else {
                                "Line numbers: off"
                            },
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                let mut p = crate::settings::prefs(cx);
                                p.line_numbers = !p.line_numbers;
                                this.set_prefs(p, cx);
                            }),
                        ))
                    })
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
