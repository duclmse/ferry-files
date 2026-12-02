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

/// Font files the preview draws samples of, and the biggest it reads.
const FONT_EXTS: &[&str] = &["ttf", "otf", "ttc", "woff", "woff2"];
const FONT_MAX: u64 = 32 * 1024 * 1024;

/// A font file's data as GPUI loads it: a web font (WOFF, WOFF2) made plain OpenType again.
fn font_data(name: &str, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let plain = match ext(name).as_str() {
        "woff" => wuff::decompress_woff1(&bytes),
        "woff2" => wuff::decompress_woff2(&bytes),
        _ => return Ok(bytes),
    };
    plain.map_err(|e| format!("Couldn't read the web font: {e}"))
}

/// A font file's family names, the typographic one first: the one the system lists it under is
/// one of these.
pub fn font_families(data: &[u8]) -> Vec<String> {
    let Ok(face) = ttf_parser::Face::parse(data, 0) else {
        return vec![];
    };
    let mut out = vec![];
    for id in [
        ttf_parser::name_id::TYPOGRAPHIC_FAMILY,
        ttf_parser::name_id::FAMILY,
    ] {
        for n in face.names().into_iter().filter(|n| n.name_id == id) {
            if let Some(s) = n.to_string().filter(|s| !s.is_empty() && !out.contains(s)) {
                out.push(s);
            }
        }
    }
    out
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

/// The zooms a picture goes through with − and +, as a share of its own size.
const ZOOMS: [f32; 13] = [
    0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0,
];

/// The next zoom in (`up`) or out from `z`, past the ends staying there.
pub fn zoom_step(z: f32, up: bool) -> f32 {
    if up {
        ZOOMS
            .iter()
            .copied()
            .find(|&s| s > z + 0.001)
            .unwrap_or(8.0)
    } else {
        ZOOMS
            .iter()
            .rev()
            .copied()
            .find(|&s| s < z - 0.001)
            .unwrap_or(0.1)
    }
}

/// A picture's width and height after `turns` quarter turns.
pub fn turned_size((w, h): (f32, f32), turns: u8) -> (f32, f32) {
    if turns % 2 == 1 {
        (h, w)
    } else {
        (w, h)
    }
}

/// Whether the preview shows `name` as a picture.
pub fn is_picture(name: &str) -> bool {
    picture_format(name).is_some()
}

/// The picture's first frame, turned `turns` quarter turns to the right.
fn turn(r: &gpui::RenderImage, turns: u8) -> Option<gpui::RenderImage> {
    let s = r.size(0);
    let (w, h) = (
        u32::try_from(s.width.0).ok()?,
        u32::try_from(s.height.0).ok()?,
    );
    let buf = image::RgbaImage::from_raw(w, h, r.as_bytes(0)?.to_vec())?;
    let out = match turns % 4 {
        1 => image::imageops::rotate90(&buf),
        2 => image::imageops::rotate180(&buf),
        3 => image::imageops::rotate270(&buf),
        _ => buf,
    };
    Some(gpui::RenderImage::new(vec![image::Frame::new(out)]))
}

pub struct Preview {
    /// Shown as wide as the list (the pane watches this), rather than narrow beside it.
    pub wide: bool,
    /// The picture's zoom (None: fitted to the preview) and quarter turns to the right; the
    /// turned copy, made when it's first drawn; and the room it's fitted in, as last drawn.
    zoom: Option<f32>,
    turns: u8,
    turned: Option<(u8, Arc<gpui::RenderImage>)>,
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
            stage: Default::default(),
        }
    }

    /// Shows that several items are picked, `bytes` in all.
    pub fn several(&mut self, n: usize, bytes: u64, cx: &mut Context<Self>) {
        self.showing = None;
        self.last = None;
        self.asked += 1;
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
            self.showing = None;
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
            self.turned = None;
        }
        self.last = Some((key, dev, e));
        self.load(cx);
    }

    /// Reads and shows `last`, the way it's `forced` to, if it is.
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some((key, dev, e)) = self.last.clone() else {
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
        let forced = self.forced;
        cx.spawn(async move |this, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move { read(&key, dev, e, colour, forced) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    this.shown = match shown {
                        Shown::Opened(name, opened) => {
                            let (o, sizes, outline) = *opened;
                            let view = cx.new(|cx| PdfView::with(o, sizes, outline, cx));
                            this.view_sub = Some(cx.subscribe(&view, |_, _, _: &PdfPrefs, cx| {
                                cx.emit(PreviewEvent::Prefs)
                            }));
                            Shown::Pdf(name, view)
                        }
                        Shown::ToBytes(e) => {
                            let dev = this.last.as_ref().map(|l| l.1.clone());
                            match dev {
                                Some(dev) => Shown::Bytes(
                                    e.name.clone(),
                                    cx.new(|cx| HexView::new(dev, e.path, e.size, cx)),
                                ),
                                None => Shown::Nothing,
                            }
                        }
                        Shown::ToEpub(e) => match this.last.as_ref().map(|l| l.1.clone()) {
                            Some(dev) => {
                                let view = cx.new(|cx| EpubPeek::new(dev, e.path, e.size, cx));
                                this.view_sub = Some(cx.subscribe(
                                    &view,
                                    |_, _, ev: &EpubPeekEvent, cx| match ev {
                                        EpubPeekEvent::Edit(p) => {
                                            cx.emit(PreviewEvent::EditBook(p.clone()))
                                        }
                                    },
                                ));
                                Shown::Epub(e.name.clone(), view)
                            }
                            None => Shown::Nothing,
                        },
                        Shown::FontBytes(e, bytes) => this.load_font(e, bytes, cx),
                        other => other,
                    };
                    if let Shown::Text { lines, .. } = &this.shown {
                        this.wrapped.reset(lines.len() + 1);
                        let me = cx.entity().downgrade();
                        this.wrapped.set_scroll_handler(move |ev, _, cx| {
                            if ev.visible_range.end + 40 >= ev.count {
                                if let Some(me) = me.upgrade() {
                                    me.update(cx, |p, cx| p.more(cx));
                                }
                            }
                        });
                    }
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
fn read(key: &str, dev: Arc<Device>, e: Entry, colour: bool, forced: Option<As>) -> Shown {
    match forced {
        Some(As::Bytes) => return Shown::ToBytes(e),
        Some(As::Zip) => return zip(&dev, e),
        Some(As::Text) => return text(key, &dev, e, colour, true),
        None => {}
    }
    if ZIP_EXTS.contains(&ext(&e.name).as_str()) {
        return zip(&dev, e);
    }
    if ext(&e.name) == "epub" {
        return Shown::ToEpub(e);
    }
    if FONT_EXTS.contains(&ext(&e.name).as_str()) && e.size <= FONT_MAX {
        return match dev.read_range(&e.path, 0, e.size) {
            Ok(b) => match font_data(&e.name, b) {
                Ok(b) => Shown::FontBytes(e, b),
                Err(why) => Shown::Failed(why),
            },
            Err(why) => Shown::Failed(why.to_string()),
        };
    }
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
        // Its width and height, from the header (a shrunk copy's would be smaller).
        let dims = dev
            .read_range(&e.path, 0, media::HEAD.min(e.size))
            .ok()
            .and_then(|head| media::picture(&head));
        return match got {
            Ok((bytes, format)) => {
                Shown::Picture(e.name, Arc::new(Image::from_bytes(format, bytes)), dims)
            }
            Err(why) => Shown::Failed(why),
        };
    }
    text(key, &dev, e, colour, false)
}

/// A ZIP's contents, from its directory at the end.
fn zip(dev: &Device, e: Entry) -> Shown {
    let mut read = |at: u64, len: u64| dev.read_range(&e.path, at, len).map_err(|e| e.to_string());
    match archive::list(e.size, &mut read) {
        Ok(l) => Shown::Zip {
            name: e.name,
            rows: zip_rows(&l.items),
            total: l.total,
        },
        Err(why) => Shown::Failed(why),
    }
}

/// A ZIP's items as a tree: each folder (named in it or only in its items' paths) before what's
/// in it, all by name.
pub(crate) fn zip_rows(items: &[archive::Packed]) -> Vec<ZipRow> {
    use std::collections::BTreeMap;
    // Path parts to (dir, size); folders that are only in paths are added.
    let mut all: BTreeMap<Vec<String>, (bool, u64)> = BTreeMap::new();
    for it in items {
        let parts: Vec<String> = it
            .name
            .split('/')
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect();
        if parts.is_empty() {
            continue;
        }
        for n in 1..parts.len() {
            all.entry(parts[..n].to_vec()).or_insert((true, 0));
        }
        let me = all.entry(parts).or_insert((it.dir, it.size));
        me.0 |= it.dir;
        if !it.dir {
            me.1 = it.size;
        }
    }
    // Folders first among their neighbours: sort each part by (not a folder, name).
    // Each path with what it sorts by.
    type Keyed = (Vec<(bool, String)>, Vec<String>);
    let mut keys: Vec<Keyed> = all
        .keys()
        .map(|k| {
            let sort = (1..=k.len())
                .map(|n| (!all[&k[..n]].0, k[n - 1].to_lowercase()))
                .collect();
            (sort, k.clone())
        })
        .collect();
    keys.sort();
    keys.into_iter()
        .map(|(_, k)| {
            let (dir, size) = all[&k];
            ZipRow {
                depth: k.len() - 1,
                name: k.last().cloned().unwrap_or_default(),
                dir,
                size,
            }
        })
        .collect()
}

/// A file as text: its first piece, coloured as code. `anyway`: even when it looks binary.
fn text(key: &str, dev: &Device, e: Entry, colour: bool, anyway: bool) -> Shown {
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
fn coloured(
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

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        // A picture's size, its own (from its header, else as decoded) and turned, and the
        // turned copy when it's turned.
        let mut natural = None;
        if let Shown::Picture(_, image, dims) = &self.shown {
            let (image, dims) = (image.clone(), *dims);
            let decoded = image.use_render_image(window, cx);
            let own = dims.map(|(w, h)| (w as f32, h as f32)).or_else(|| {
                decoded.as_ref().map(|r| {
                    let s = r.size(0);
                    (s.width.0 as f32, s.height.0 as f32)
                })
            });
            natural = own.map(|s| turned_size(s, self.turns));
            if self.turns == 0 {
                self.turned = None;
            } else if self.turned.as_ref().map(|x| x.0) != Some(self.turns) {
                self.turned = decoded
                    .and_then(|r| turn(&r, self.turns))
                    .map(|r| (self.turns, Arc::new(r)));
            }
        }
        // Full screen only while a picture is shown.
        if self.full && !matches!(self.shown, Shown::Picture(..)) {
            self.set_full(false, window, cx);
        }
        let full = self.full;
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
            Shown::Several(n, bytes) => crate::widgets::empty_state(
                Icon::File,
                format!("{n} items picked"),
                Some(format!("{} in all.", folder::human_size(*bytes)).into()),
                t,
            )
            .into_any_element(),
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
                    .font_family(MONO)
                    .text_xs()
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

impl Preview {
    /// Shows the picture full screen (the window too, unless it is already), or stops.
    fn set_full(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on == self.full {
            return;
        }
        self.full = on;
        if on {
            self.back_focus = window.focused(cx);
            self.full_os = !window.is_fullscreen();
            if self.full_os {
                window.toggle_fullscreen();
            }
            window.focus(&self.focus);
        } else {
            if std::mem::take(&mut self.full_os) && window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            if let Some(f) = self.back_focus.take() {
                window.focus(&f);
            }
        }
        cx.notify();
    }

    /// Keys while the picture is full screen: ← → for the one before or after, F or Esc to stop.
    fn full_keys(&mut self, ev: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if k.modifiers.modified() {
            return;
        }
        match k.key.as_str() {
            "escape" | "f" => self.set_full(false, window, cx),
            "left" => cx.emit(PreviewEvent::Step(-1)),
            "right" => cx.emit(PreviewEvent::Step(1)),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Loads a font file into the text system (once for each file), to draw its samples.
    fn load_font(&mut self, e: Entry, bytes: Vec<u8>, cx: &mut Context<Self>) -> Shown {
        let id = (e.path.clone(), e.mtime);
        if let Some(family) = self.fonts.get(&id) {
            return Shown::Font(e.name, family.clone());
        }
        let names = font_families(&bytes);
        if names.is_empty() {
            return Shown::About(e);
        }
        if let Err(why) = cx
            .text_system()
            .add_fonts(vec![std::borrow::Cow::Owned(bytes)])
        {
            return Shown::Failed(format!("Couldn't load the font: {why}"));
        }
        // The name the system knows it by, of the ones the file gives.
        let all = cx.text_system().all_font_names();
        let family: SharedString = names
            .iter()
            .find(|n| all.contains(n))
            .unwrap_or(&names[0])
            .clone()
            .into();
        self.fonts.insert(id, family.clone());
        Shown::Font(e.name, family)
    }

    /// Stores changed settings and asks for them to be saved.
    fn set_prefs(&mut self, p: crate::settings::Prefs, cx: &mut Context<Self>) {
        cx.set_global(p);
        cx.emit(PreviewEvent::Prefs);
        cx.notify();
    }

    /// Reads the text's next piece, when there's one and it's within `TEXT_CAP`.
    fn more(&mut self, cx: &mut Context<Self>) {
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
    fn text_row(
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
        let row = div().id(i).flex().flex_row().w_full();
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
                    d.child(crate::widgets::word_button(
                        "text-again",
                        None,
                        "Try again",
                        false,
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

    /// The zoom the picture is fitted at, in the room it had when last drawn.
    fn fit_zoom(&self, natural: Option<(f32, f32)>) -> f32 {
        let (sw, sh) = self.stage.get();
        match natural {
            Some((w, h)) if w > 0. && h > 0. && sw > 0. && sh > 0. => (sw / w).min(sh / h),
            _ => 1.0,
        }
    }

    /// Under a picture: ‹ ›, zoom out, the zoom (click for 100% or to fit), zoom in, and turns.
    fn picture_bar(
        &self,
        natural: Option<(f32, f32)>,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use crate::widgets::icon_button;
        let can_zoom = natural.is_some();
        let fit = self.fit_zoom(natural);
        let now = self.zoom.unwrap_or(fit);
        let label = match self.zoom {
            None => "Fit".to_string(),
            Some(z) => format!("{:.0}%", z * 100.),
        };
        div()
            .flex_none()
            .h(px(40.))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap_1()
            .child(icon_button(
                "pic-prev",
                Icon::Back,
                "Previous picture (←)",
                true,
                t,
                cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Step(-1))),
            ))
            .child(icon_button(
                "pic-next",
                Icon::Forward,
                "Next picture (→)",
                true,
                t,
                cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Step(1))),
            ))
            .child(div().w(px(8.)))
            .child(icon_button(
                "pic-zoom-out",
                Icon::ZoomOut,
                "Zoom out",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.zoom = Some(zoom_step(now, false));
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .id("pic-zoom")
                    .w(px(52.))
                    .h(px(crate::theme::size::CTL_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(crate::theme::size::r8())
                    .text_xs()
                    .text_color(t.muted)
                    .child(label)
                    .tooltip(|_, cx| {
                        crate::widgets::Tip::view("Click for 100% or to fit".into(), cx)
                    })
                    .when(can_zoom, |d| {
                        d.hover(|s| s.bg(t.hover_strong).text_color(t.text))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = match this.zoom {
                                    None => Some(1.0),
                                    Some(_) => None,
                                };
                                cx.notify();
                            }))
                    }),
            )
            .child(icon_button(
                "pic-zoom-in",
                Icon::ZoomIn,
                "Zoom in",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.zoom = Some(zoom_step(now, true));
                    cx.notify();
                }),
            ))
            .child(div().w(px(8.)))
            .child(icon_button(
                "pic-turn-left",
                Icon::TurnLeft,
                "Turn left",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    this.turns = (this.turns + 3) % 4;
                    cx.notify();
                }),
            ))
            .child(icon_button(
                "pic-turn-right",
                Icon::TurnRight,
                "Turn right",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    this.turns = (this.turns + 1) % 4;
                    cx.notify();
                }),
            ))
            .child(div().w(px(8.)))
            .child(icon_button(
                "pic-full",
                Icon::FullScreen,
                if self.full {
                    "Leave full screen (F or Esc)"
                } else {
                    "Full screen"
                },
                true,
                t,
                cx.listener(|this, _, window, cx| {
                    let on = !this.full;
                    this.set_full(on, window, cx);
                }),
            ))
    }

    /// Whether a picture is shown.
    pub fn showing_picture(&self) -> bool {
        matches!(self.shown, Shown::Picture(..))
    }
}

/// What's known about a file the preview doesn't show, or a folder.
fn about(e: &Entry, t: Theme) -> gpui::Div {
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
    use ferry_core::preview::archive::Packed;

    #[test]
    fn a_zip_lists_as_a_tree_folders_first() {
        let p = |name: &str, size, dir| Packed {
            name: name.into(),
            size,
            dir,
            stored: false,
        };
        // "res/" is named only in its items' paths.
        let rows = super::zip_rows(&[
            p("b.txt", 3, false),
            p("res/x.png", 10, false),
            p("META-INF/", 0, true),
            p("META-INF/MANIFEST.MF", 5, false),
        ]);
        let got: Vec<(usize, &str, bool)> = rows
            .iter()
            .map(|r| (r.depth, r.name.as_str(), r.dir))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, "META-INF", true),
                (1, "MANIFEST.MF", false),
                (0, "res", true),
                (1, "x.png", false),
                (0, "b.txt", false),
            ]
        );
    }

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

#[cfg(test)]
mod picture_tests {
    use super::*;

    #[test]
    fn a_file_that_isnt_a_font_has_no_family() {
        assert!(font_families(b"not a font").is_empty());
    }

    #[test]
    fn web_fonts_are_unpacked_and_others_kept() {
        assert_eq!(font_data("a.ttf", b"abc".to_vec()).unwrap(), b"abc");
        for name in ["a.woff", "a.WOFF2"] {
            let e = font_data(name, b"not a font".to_vec()).unwrap_err();
            assert!(e.starts_with("Couldn't read the web font"), "{e}");
        }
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

    #[test]
    fn zoom_goes_by_steps() {
        assert_eq!(zoom_step(1.0, true), 1.5);
        assert_eq!(zoom_step(1.0, false), 0.75);
        // From a fitted zoom between steps, to the next step.
        assert_eq!(zoom_step(0.4, true), 0.5);
        assert_eq!(zoom_step(0.4, false), 0.33);
        assert_eq!(zoom_step(8.0, true), 8.0);
        assert_eq!(zoom_step(0.1, false), 0.1);
    }

    #[test]
    fn a_quarter_turn_swaps_width_and_height() {
        assert_eq!(turned_size((40., 30.), 1), (30., 40.));
        assert_eq!(turned_size((40., 30.), 2), (40., 30.));
    }

    #[test]
    fn turning_right_moves_the_top_left_to_the_top_right() {
        // 2×1: red, then blue.
        let mut px = vec![255, 0, 0, 255, 0, 0, 255, 255];
        let r = gpui::RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_raw(2, 1, std::mem::take(&mut px)).unwrap(),
        )]);
        let t = turn(&r, 1).unwrap();
        assert_eq!(t.size(0).width.0, 1);
        assert_eq!(t.size(0).height.0, 2);
        assert_eq!(&t.as_bytes(0).unwrap()[..4], &[255, 0, 0, 255]);
    }
}
