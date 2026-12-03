//! An EPUB in the preview (the Tauri app's `src/app/preview/epub.rs`): its cover and contents,
//! or its chapters one at a time, as text. Only the book's contents list, its cover and the
//! chapter shown are read (`ferry_core::preview::peek`), not the whole book; opening it in a pane
//! (`books.rs`) is for editing. Find searches every chapter's text, read by range from the book,
//! and lists the matches beside the page; the chapter shown marks them.

use crate::books::Picture;
use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, Theme};
use crate::widgets::icon_button;
use ferry_core::books::epub::{find_all, ChapterRef, Found, Query};
use ferry_core::device::Device;
use ferry_core::preview::peek;
use gpui::{
    div, img, list, prelude::*, px, Context, Entity, EventEmitter, Focusable, HighlightStyle,
    ImageFormat, ListAlignment, ListOffset, ListState, ObjectFit, ScrollHandle, SharedString,
    StyledText, Subscription, Window,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// A chapter's blocks (heading level or picture mark, words), shared with its list.
type Blocks = Rc<Vec<(u8, SharedString)>>;

gpui::actions!(epub_peek, [Find]);

const CONTEXT: &str = "EpubPeek";

pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([gpui::KeyBinding::new("secondary-f", Find, Some(CONTEXT))]);
}

/// The text size, in percent of 15 px, and its bounds.
const ZOOMS: (u32, u32) = (60, 250);

pub struct EpubPeek {
    dev: Arc<Device>,
    path: String,
    size: u64,
    title: String,
    chapters: Vec<ChapterRef>,
    cover: Option<Picture>,
    /// Reading the contents, or why they couldn't be.
    opening: bool,
    error: Option<String>,
    /// The chapter shown; None: the cover and contents.
    at: Option<usize>,
    /// The chapter's text, block by block (`books::blocks`), or why it couldn't be read; and its
    /// pictures, by path. Shared with the list that draws them, so no block is copied to draw it.
    text: Option<Result<Blocks, String>>,
    pictures: Rc<HashMap<String, Picture>>,
    /// Pictures replaced, freed at the next render.
    retired: Vec<Picture>,
    asked: u64,
    zoom: u32,
    /// The cover and contents page's scrolling, and the chapter's list of blocks.
    scroll: ScrollHandle,
    list: ListState,
    /// The marks of the chapter shown, kept while it, the search and the Find panel stay.
    marks: RefCell<Option<(MarksKey, Rc<Marks>)>>,
    /// The Find panel is showing.
    finding: bool,
    find: Entity<TextField>,
    /// The search whose results show, and them (or why it failed).
    query: Option<Query>,
    found: Option<Result<Found, String>>,
    searching: bool,
    asked_find: u64,
    /// The match picked in the results: its chapter's path and which match in that chapter.
    hit: Option<(String, usize)>,
    /// Scroll to the picked match once its chapter has been read.
    to_hit: bool,
    /// ⌘F, while the book has the focus (it takes it when clicked).
    focus: gpui::FocusHandle,
    _sub: Subscription,
}

/// What the preview of a book asks of the pane.
pub enum EpubPeekEvent {
    /// Open the book at this path to edit it.
    Edit(String),
}

impl EventEmitter<EpubPeekEvent> for EpubPeek {}

/// A plain search for `find`: not case-sensitive, any part of a word.
fn plain(find: String) -> Query {
    Query {
        find,
        replace: String::new(),
        match_case: false,
        whole_word: false,
        regex: false,
        preserve_case: false,
    }
}

/// What `Marks` were made from: the chapter shown (`asked` counts each one shown), and the
/// words and options of the search.
#[derive(Clone, PartialEq)]
struct MarksKey {
    asked: u64,
    find: String,
    case: bool,
    word: bool,
}

/// The matches in each block of a chapter (byte ranges), and how many matches come before each
/// block, so a block knows which of the chapter's matches are its own without counting them.
#[derive(Default, PartialEq, Debug)]
struct Marks {
    per_block: Vec<Vec<(usize, usize)>>,
    before: Vec<usize>,
}

impl Marks {
    fn of(blocks: &[(u8, SharedString)], find: &str, case: bool, word: bool) -> Marks {
        let mut marks = Marks::default();
        let mut n = 0;
        for (h, w) in blocks {
            let m = match *h {
                crate::books::PICTURE => vec![],
                _ => find_all(w, find, case, word),
            };
            marks.before.push(n);
            n += m.len();
            marks.per_block.push(m);
        }
        marks
    }

    /// The block holding the chapter's match number `k`.
    fn block_of(&self, k: usize) -> Option<usize> {
        let b = self.before.partition_point(|&n| n <= k).checked_sub(1)?;
        (k < self.before[b] + self.per_block[b].len()).then_some(b)
    }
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
                .spawn(async move {
                    // The cover is decoded and scaled down here, not on the UI thread.
                    peek::contents(&d, &p, size, true).map(|mut c| {
                        let cover = c.cover.take().and_then(|(bytes, mime)| {
                            crate::books::picture_of_type(&mime, bytes, crate::books::COVER_PX)
                        });
                        (c, cover)
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.opening = false;
                match got {
                    Ok((c, cover)) => {
                        this.title = c.title;
                        this.chapters = c.chapters;
                        this.retired
                            .extend(std::mem::replace(&mut this.cover, cover));
                    }
                    Err(e) => this.error = Some(format!("Couldn't read the book: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        let find = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Find in the book");
            f
        });
        let sub = cx.subscribe(&find, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(text) => this.search(text.clone(), cx),
            // Searched once typing has stopped for a moment.
            FieldEvent::Changed(text) => {
                this.asked_find += 1;
                let (n, text) = (this.asked_find, text.clone());
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.asked_find == n {
                            this.search(text, cx)
                        }
                    });
                })
                .detach();
            }
            FieldEvent::Cancel => this.close_find(cx),
        });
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
            pictures: Rc::new(HashMap::new()),
            retired: vec![],
            asked: 0,
            zoom: 100,
            scroll: ScrollHandle::new(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            marks: RefCell::new(None),
            finding: false,
            find,
            query: None,
            found: None,
            searching: false,
            asked_find: 0,
            hit: None,
            to_hit: false,
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = true;
        window.focus(&self.find.focus_handle(cx));
        cx.notify();
    }

    /// Hides the Find panel, and the marks with it.
    fn close_find(&mut self, cx: &mut Context<Self>) {
        self.finding = false;
        self.hit = None;
        cx.notify();
    }

    /// Searches the book for `text`. A search still running when another starts is let go:
    /// only the last one's results show.
    fn search(&mut self, text: String, cx: &mut Context<Self>) {
        self.asked_find += 1;
        let n = self.asked_find;
        self.hit = None;
        if text.trim().is_empty() {
            self.query = None;
            self.found = None;
            self.searching = false;
            cx.notify();
            return;
        }
        self.searching = true;
        cx.notify();
        let (dev, path, size, q) = (self.dev.clone(), self.path.clone(), self.size, plain(text));
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { peek::find(&dev, &path, size, &q).map(|f| (q, f)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked_find != n {
                    return;
                }
                this.searching = false;
                match got {
                    Ok((q, f)) => {
                        this.query = Some(q);
                        this.found = Some(Ok(f));
                    }
                    Err(e) => {
                        this.query = None;
                        this.found = Some(Err(e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows match `k` of the chapter at `path`, reading that chapter first if need be.
    fn pick(&mut self, path: String, k: usize, cx: &mut Context<Self>) {
        let Some(i) = self.chapters.iter().position(|c| c.path == path) else {
            return;
        };
        self.hit = Some((path, k));
        if self.at == Some(i) && matches!(self.text, Some(Ok(_))) {
            self.scroll_to_hit();
            cx.notify();
        } else {
            self.show(Some(i), cx);
            // After `show`, which clears it: the chapter asked for is the one it's for.
            self.to_hit = true;
        }
    }

    /// The marks in each block of the chapter shown: the byte ranges of the matches.
    /// Found again only when the chapter or the search changed, not on every render.
    fn marks(&self, blocks: &[(u8, SharedString)]) -> Rc<Marks> {
        let Some(q) = self.query.as_ref().filter(|_| self.finding) else {
            return Rc::new(Marks::default());
        };
        let key = MarksKey {
            asked: self.asked,
            find: q.find.clone(),
            case: q.match_case,
            word: q.whole_word,
        };
        let mut cache = self.marks.borrow_mut();
        if let Some((k, m)) = cache.as_ref() {
            if *k == key {
                return m.clone();
            }
        }
        let m = Rc::new(Marks::of(blocks, &key.find, key.case, key.word));
        *cache = Some((key, m.clone()));
        m
    }

    /// Scrolls the chapter shown to the block holding the picked match.
    fn scroll_to_hit(&self) {
        let (Some((_, k)), Some(Ok(blocks))) = (&self.hit, &self.text) else {
            return;
        };
        if let Some(b) = self.marks(blocks).block_of(*k) {
            self.list.scroll_to(ListOffset {
                item_ix: b,
                offset_in_item: px(0.),
            });
        }
    }

    /// The rows of a chapter's list: its blocks (or a line saying there are none), and the link
    /// to the next chapter.
    fn rows(&self) -> usize {
        let blocks = match &self.text {
            Some(Ok(b)) => b.len().max(1),
            _ => 0,
        };
        blocks + usize::from(self.at.is_some_and(|i| i + 1 < self.chapters.len()))
    }

    /// Shows chapter `i` (None: the cover and contents), read in the background.
    fn show(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        self.at = i;
        self.text = None;
        self.to_hit = false;
        self.retired.extend(self.pictures.values().cloned());
        self.pictures = Rc::new(HashMap::new());
        self.asked += 1;
        self.list.reset(self.rows());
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
                    let mut blocks = vec![];
                    let (_, files) = peek::chapter_with(&dev, &path, size, &chapter, |b| {
                        let (b, paths) = crate::books::picture_paths(
                            &chapter,
                            crate::books::blocks(&String::from_utf8_lossy(b)),
                        );
                        blocks = b;
                        paths
                    })?;
                    let pictures = files
                        .into_iter()
                        .filter_map(|(p, d)| {
                            let pic = crate::books::picture_of(&p, d, crate::books::PICTURE_PX)?;
                            Some((p, pic))
                        })
                        .collect::<HashMap<_, _>>();
                    Ok::<_, String>((blocks, pictures))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    let got = got.map(|(blocks, pictures)| {
                        this.pictures = Rc::new(pictures);
                        Rc::new(
                            blocks
                                .into_iter()
                                .map(|(h, w)| (h, SharedString::from(w)))
                                .collect::<Vec<_>>(),
                        )
                    });
                    this.text = Some(got);
                    this.list.reset(this.rows());
                    if std::mem::take(&mut this.to_hit) {
                        this.scroll_to_hit();
                    }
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
        // The blocks are measured again at the new size, the page staying where it is.
        let n = self.list.item_count();
        crate::books::resplice(&self.list, n);
        cx.notify();
    }

    /// The Find panel: the box, what was found, and the matches by chapter.
    fn find_panel(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let status = match (&self.found, self.searching) {
            (_, true) => Some(("Searching…".to_string(), false)),
            (None, false) => None,
            (Some(Err(e)), false) => Some((e.clone(), true)),
            (Some(Ok(f)), false) if f.total == 0 => Some(("No matches.".to_string(), false)),
            (Some(Ok(f)), false) => Some((
                format!(
                    "{} {} in {} {}",
                    f.total,
                    if f.total == 1 { "match" } else { "matches" },
                    f.hits.len(),
                    if f.hits.len() == 1 {
                        "chapter"
                    } else {
                        "chapters"
                    }
                ),
                false,
            )),
        };
        let skipped = match &self.found {
            Some(Ok(f)) if !f.skipped.is_empty() => Some(format!(
                "Couldn't search {}: its text is broken.",
                f.skipped.join(", ")
            )),
            _ => None,
        };
        let bold = HighlightStyle {
            font_weight: Some(gpui::FontWeight::BOLD),
            color: Some(t.text.into()),
            ..Default::default()
        };
        let mut n = 0usize;
        let hits = match &self.found {
            Some(Ok(f)) => f.hits.clone(),
            _ => vec![],
        };
        let list = div()
            .id("epub-hits")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_1()
            .pb_2()
            .children(hits.into_iter().map(|h| {
                let more = h.count.saturating_sub(h.snippets.len());
                let label = if h.label.is_empty() {
                    h.path.clone()
                } else {
                    h.label.clone()
                };
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .px_2()
                            .pt_2()
                            .pb_0p5()
                            .text_xs()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(label),
                            )
                            .child(div().text_color(t.muted).child(h.count.to_string())),
                    )
                    .children(h.snippets.iter().enumerate().map(|(k, sn)| {
                        n += 1;
                        let on = self
                            .hit
                            .as_ref()
                            .is_some_and(|(p, j)| *p == h.path && *j == k);
                        let text = format!("{}{}{}", sn.before, sn.text, sn.after);
                        let at = sn.before.len()..sn.before.len() + sn.text.len();
                        let path = h.path.clone();
                        div()
                            .id(("epub-hit", n))
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .text_xs()
                            .text_color(t.muted)
                            .when(on, |d| d.bg(t.selected))
                            .hover(|s| s.bg(t.hover))
                            .child(StyledText::new(text).with_highlights([(at, bold)]))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.pick(path.clone(), k, cx)),
                            )
                    }))
                    .when(more > 0, |d| {
                        d.child(
                            div()
                                .px_2()
                                .text_xs()
                                .text_color(t.subtle)
                                .child(format!("and {more} more")),
                        )
                    })
            }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .pb_1()
                    .child(div().flex_1().min_w_0().child(self.find.clone()))
                    .child(icon_button(
                        "epub-find-close",
                        Icon::Close,
                        "Close Find",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.close_find(cx)),
                    )),
            )
            .when_some(status, |d, (s, bad)| {
                d.child(
                    div()
                        .px_3()
                        .text_xs()
                        .text_color(if bad { t.danger } else { t.muted })
                        .child(s),
                )
            })
            .when_some(skipped, |d, s| {
                d.child(div().px_3().text_xs().text_color(t.warn).child(s))
            })
            .child(list)
    }
}

impl Render for EpubPeek {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::books::free_all(&mut self.retired, window, cx);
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
                "epub-find",
                Icon::Search,
                if self.finding {
                    "Close Find"
                } else {
                    "Find in the book"
                },
                !self.opening && self.error.is_none(),
                t,
                cx.listener(|this, _, window, cx| {
                    if this.finding {
                        this.close_find(cx)
                    } else {
                        this.open_find(window, cx)
                    }
                }),
            ))
            .child(icon_button(
                "epub-edit",
                Icon::Edit,
                "Edit the book",
                true,
                t,
                cx.listener(|this, _, _, cx| cx.emit(EpubPeekEvent::Edit(this.path.clone()))),
            ))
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
            .px_5()
            .py_3()
            .text_size(px(base))
            .line_height(gpui::relative(1.55));
        // The cover, contents and messages scroll as a page; a chapter is a list of its blocks.
        let page = |d: gpui::Stateful<gpui::Div>| {
            d.overflow_y_scroll()
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .gap_3()
        };
        let body = match (&self.error, self.at, &self.text) {
            (Some(e), _, _) => page(body).child(div().text_color(t.danger).child(e.clone())),
            (None, None, _) => page(body)
                .when_some(self.cover.clone(), |d, c| {
                    d.child(
                        img(c.source())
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
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .children(self.chapters.iter().enumerate().map(|(i, ch)| {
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
                        })),
                ),
            (None, Some(_), None) => page(body).child(div().text_color(t.muted).child("Reading…")),
            (None, Some(_), Some(Err(e))) => page(body).child(
                div()
                    .text_color(t.danger)
                    .child(format!("Couldn't read the chapter: {e}")),
            ),
            (None, Some(i), Some(Ok(blocks))) => {
                let marks = self.marks(blocks);
                let (blocks, pictures) = (blocks.clone(), self.pictures.clone());
                let next: Option<SharedString> = self
                    .chapters
                    .get(i + 1)
                    .map(|c| format!("Next: {}", c.label).into());
                let view = cx.entity();
                // The picked match, counted through the chapter's matches.
                let current = self
                    .hit
                    .as_ref()
                    .filter(|(p, _)| self.chapters.get(i).is_some_and(|c| c.path == *p))
                    .map(|(_, k)| *k);
                let mark = HighlightStyle {
                    background_color: Some(t.selected.into()),
                    ..Default::default()
                };
                let picked = HighlightStyle {
                    background_color: Some(t.accent.into()),
                    color: Some(t.on_accent.into()),
                    ..Default::default()
                };
                let (accent, muted) = (t.accent, t.muted);
                // Only the blocks in view (and some around them) are built and laid out.
                body.child(
                    list(self.list.clone(), move |ix, _, _| {
                        let row = div().pb_3();
                        let Some((h, words)) = blocks.get(ix) else {
                            if blocks.is_empty() && ix == 0 {
                                return row
                                    .child(
                                        div().text_color(muted).child("No text in this chapter."),
                                    )
                                    .into_any_element();
                            }
                            let view = view.clone();
                            return row
                                .child(
                                    div()
                                        .id("epub-on")
                                        .mt_4()
                                        .py_2()
                                        .text_color(accent)
                                        .cursor_pointer()
                                        .child(next.clone().unwrap_or_default())
                                        .on_click(move |_, _, cx| {
                                            view.update(cx, |this, cx| this.go(1, cx))
                                        }),
                                )
                                .into_any_element();
                        };
                        if *h == crate::books::PICTURE {
                            return row
                                .child(crate::books::picture_block(pictures.get(words.as_ref())))
                                .into_any_element();
                        }
                        let first = marks.before.get(ix).copied().unwrap_or(0);
                        let lit = marks.per_block.get(ix).map_or(vec![], |m| {
                            m.iter()
                                .enumerate()
                                .map(|(j, &(x, y))| {
                                    let style = if current == Some(first + j) {
                                        picked
                                    } else {
                                        mark
                                    };
                                    (x..y, style)
                                })
                                .collect()
                        });
                        row.child(
                            div()
                                .when(*h > 0, |d| {
                                    d.font_weight(gpui::FontWeight::BOLD).text_size(px(base
                                        * match h {
                                            1 => 1.45,
                                            2 => 1.25,
                                            _ => 1.1,
                                        }))
                                })
                                .child(StyledText::new(words.clone()).with_highlights(lit)),
                        )
                        .into_any_element()
                    })
                    .size_full(),
                )
            }
        };
        let find = self
            .finding
            .then(|| self.find_panel(t, cx).into_any_element())
            .map(|f| crate::split::column(&FIND, 260., f, cx));
        div()
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Find, window, cx| this.open_find(window, cx)))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .on_drag_move(crate::split::follow(FIND))
                    .on_drop(crate::split::done)
                    .children(find)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            // The page takes the focus, for ⌘F; the Find box keeps its own.
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, window, _| window.focus(&this.focus)),
                            )
                            .child(body),
                    ),
            )
    }
}

/// Find in the book, down the left of its page.
const FIND: crate::split::Part = crate::split::Part {
    key: "epub-find",
    from: crate::split::From::Left,
    min: 180.,
    rest: 280.,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_count_the_matches_before_each_block() {
        let blocks: Vec<(u8, SharedString)> = vec![
            (0, "a cat and a Cat".into()),
            (crate::books::PICTURE, "cat.png".into()),
            (1, "no".into()),
            (0, "cat".into()),
        ];
        let m = Marks::of(&blocks, "cat", false, false);
        assert_eq!(m.per_block[0], vec![(2, 5), (12, 15)]);
        assert!(m.per_block[1].is_empty(), "a picture's address isn't text");
        assert_eq!(m.before, vec![0, 2, 2, 2]);
        assert_eq!(m.block_of(0), Some(0));
        assert_eq!(m.block_of(1), Some(0));
        assert_eq!(m.block_of(2), Some(3));
        assert_eq!(m.block_of(3), None);
        let m = Marks::of(&blocks, "cat", true, false);
        assert_eq!(m.block_of(1), Some(3));
        assert_eq!(Marks::default().block_of(0), None);
    }
}
