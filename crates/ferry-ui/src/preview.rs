//! The preview beside a pane's list: the selected file's picture, its text (coloured as code, by
//! ferry-core's `preview::highlight`), or what's known about it. Read in the background through
//! the file's `Device`, so a phone's file shows as the computer's does.

use self::ahead::{Kept, KEPT};
use self::pictures::{
    clamp_pan, natural_size, step_zone, too_soft, PanDrag, BAR_GAP, BAR_ZONE, PAD,
};
use self::select::Sel;
use crate::epub_peek::{EpubPeek, EpubPeekEvent};
use crate::folder;
use crate::hex::HexView;
use crate::icons::Icon;
use crate::pdf::{OpenedPdf, PdfPrefs, PdfView};
use crate::scrollbar::Scrollbars;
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

mod ahead;
mod compare;
mod find;
mod fonts;
mod loading;
mod media_view;
mod office;
mod photo_tools;
mod pictures;
mod select;
mod text;
mod zipped;

use self::fonts::{font_data, FONT_EXTS, FONT_MAX};
use self::loading::{about, ext, picture_format};
use self::photo_tools::{checkerboard, Backdrop, Tools};
use self::pictures::is_heif;
use self::pictures::{turn, turned_size, Pic};
use self::text::text;
pub use find::bind_keys;
pub use pictures::is_picture;
pub(crate) use text::style_of;
pub use zipped::{zipped_picture, ZipFile};

const LINE_H: f32 = 18.0;

/// A line of text, with its coloured runs: byte ranges in the line, and their kind
/// (`highlight::Kind`).
type Line = (SharedString, Vec<(Range<usize>, u8)>);

/// A way to show a file other than its own, picked by the user.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum As {
    Text,
    Bytes,
    /// A picture, whatever its name, by what's in it.
    Picture,
    Zip,
    /// CSV and other delimited text, as a table.
    Table,
    /// Text with a log's times and levels coloured.
    Log,
}

/// Whether a file of this name is an EPUB book.
pub(crate) fn is_epub(name: &str) -> bool {
    ext(name) == "epub"
}

/// Whether a file of this name is CSV or other delimited text, which can be shown as a table.
pub(crate) fn is_delimited(name: &str) -> bool {
    ferry_core::preview::office::is_delimited(&ext(name))
}

/// Whether a file of this name is a log, coloured as one when shown as usual.
pub(crate) fn is_log(name: &str) -> bool {
    highlight::is_log(name)
}

/// Whether a file of this name is a PDF.
pub(crate) fn is_pdf(name: &str) -> bool {
    ext(name) == "pdf"
}

/// Whether a file of this name is a picture, a video or a sound: what ‹ and › step through.
pub(crate) fn is_media(name: &str) -> bool {
    is_picture(name)
        || matches!(
            ext(name).as_str(),
            "mp4"
                | "m4v"
                | "mov"
                | "3gp"
                | "mkv"
                | "webm"
                | "avi"
                | "mp3"
                | "m4a"
                | "wav"
                | "flac"
                | "ogg"
                | "opus"
                | "aac"
        )
}

/// Whether a file of this name is shown as a ZIP's contents: a ZIP, or a RAR, 7z or tar
/// (`packed`).
pub(crate) fn is_zip(name: &str) -> bool {
    ZIP_EXTS.contains(&loading::ext(name).as_str()) || ferry_core::preview::packed::is_packed(name)
}

/// Packed files' names that make a file shown as a ZIP's contents.
const ZIP_EXTS: &[&str] = &[
    "zip", "apk", "jar", "cbz", "xapk", "ipa", "aar", "war", "whl", "vsix", "nupkg",
];

/// A ZIP's contents as shown: its tree, the folders opened, and the rows in view.
pub(crate) struct ZipTree {
    nodes: Vec<archive::Node>,
    open: std::collections::HashSet<String>,
    visible: Vec<usize>,
    summary: String,
    /// The ZIP's own size, for a file in it read in place.
    total: u64,
}

impl ZipTree {
    pub(crate) fn new(items: &[archive::Packed], total: u64, packed: u64) -> Self {
        let nodes = archive::tree(items);
        // A ZIP all in one folder opens with it open.
        let open = archive::sole_folder(&nodes)
            .map(|f| std::collections::HashSet::from([f.to_string()]))
            .unwrap_or_default();
        let unpacked: u64 = items.iter().filter(|i| !i.dir).map(|i| i.size).sum();
        let summary = archive::summary(
            total,
            &folder::human_size(packed),
            &folder::human_size(unpacked),
        );
        let visible = archive::visible(&nodes, &open);
        ZipTree {
            nodes,
            open,
            visible,
            summary,
            total,
        }
    }

    /// Opens the folder at row `i` of the tree if it's closed, else closes it.
    fn toggle(&mut self, path: &str) {
        if !self.open.remove(path) {
            self.open.insert(path.to_string());
        }
        self.visible = archive::visible(&self.nodes, &self.open);
    }
}

/// Where a file shown from inside a ZIP comes from: a line about it, its inner path, and
/// whether there's a way back to the ZIP's listing.
#[derive(Clone)]
pub struct ZipContext {
    pub path: String,
    pub back: bool,
}

enum Shown {
    Nothing,
    /// Several items picked: how many, and their size.
    Several(usize, u64),
    /// Two to four pictures side by side (`compare.rs`).
    Compare(Vec<compare::Compared>),
    Loading(String),
    /// A picture, with its width and height when its header gives them.
    Picture(String, Pic, Option<(u32, u32)>),
    /// The bytes, in the hex view.
    Bytes(String, gpui::Entity<HexView>),
    /// A file to show in the hex view, made on the UI thread.
    ToBytes(Entry),
    /// An EPUB, its contents and chapters (`epub_peek.rs`); and one to make on the UI thread.
    Epub(String, gpui::Entity<EpubPeek>),
    ToEpub(Entry),
    /// A spreadsheet or Word document (`office.rs`), read, and its view once made on the UI thread.
    ToOffice(String, Box<office::Parsed>),
    Office(String, gpui::Entity<office::OfficeView>),
    Zip {
        name: String,
        tree: ZipTree,
    },
    /// Words in place of a preview.
    Message(String, String),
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
        /// The first piece's text, shown plain and still to colour (`text::ColourJob`).
        uncoloured: Option<String>,
    },
    /// A font file, its letters drawn in it: the family it's loaded as.
    Font(String, SharedString),
    /// A font file's bytes, to load on the UI thread.
    FontBytes(Entry, Vec<u8>),
    /// A video or sound, to play in the preview: made on the UI thread; the player; one that
    /// went to a window of its own; and one that can't play for want of ffmpeg.
    ToPlayer(Entry),
    Player(String, gpui::Entity<crate::player::PlayerView>),
    Popped(String),
    NoFfmpeg(Entry),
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
    /// Open this database file in Databases.
    OpenDb(Entry),
    /// Open this file in the computer's app for it.
    OpenOutside(Entry),
    /// Play this file in the pane's player, whatever its name says it is (Open as > As a video).
    PlayAsVideo(Entry),
    /// Show the picture at this place among the folder's pictures (from 1).
    GoTo(usize),
    /// A file in the folder was changed or added here: the listing is read again.
    Changed,
}

/// A picture read and waiting to be decoded, to replace the one on show. `keep_view`: it's the
/// same picture at its own size, so the zoom and pan stay; `sharp`: that's what it is.
pub(super) struct Pending {
    shown: Shown,
    keep_view: bool,
    sharp: bool,
}

/// Whether the picture on show is the file at its own size, for zooming in past a shrunk copy.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Sharp {
    No,
    Loading,
    Yes,
}

/// A file as the caches know it: device key, path, size and modified time.
type FileId = (String, String, u64, i64);

/// A picture read ahead: decoded when it could be, and the size its header gives.
type Read = (Pic, Option<(u32, u32)>);

impl gpui::EventEmitter<PreviewEvent> for Preview {}

pub struct Preview {
    /// Shown as wide as the list (the pane watches this), rather than narrow beside it.
    pub wide: bool,
    /// Its left edge drawn as a line: off where what holds it draws one already (the Editor's
    /// tree).
    pub edged: bool,
    /// The picture's zoom (None: fitted to the preview) and quarter turns to the right; the
    /// turned copy, made when it's first drawn; and the room it's fitted in, as last drawn.
    zoom: Option<f32>,
    /// The picture's offset from the middle of the room (px), a drag in progress, its own size
    /// turned as last drawn, the room it has (inside the card's padding), and where the card is
    /// on the window.
    pan: (f32, f32),
    drag: Option<PanDrag>,
    nat: Option<(f32, f32)>,
    room: (f32, f32),
    stage_at: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
    /// The menus (open as, fit modes) and where they were asked for.
    open_as: Option<gpui::Point<gpui::Pixels>>,
    /// Text coloured as this language (its extension in `highlight::LANGUAGES`), not as its
    /// name says; forgotten with the next file.
    lang: Option<&'static str>,
    /// The list of languages, open under the button that asked for it.
    lang_menu: Option<gpui::Point<gpui::Pixels>>,
    fit_menu: Option<gpui::Point<gpui::Pixels>>,
    /// Full screen, whether the pointer is near the bottom or the top, where the bar and the
    /// picture's details then show.
    bar_near: bool,
    /// A picture read and waiting to be decoded; whether the one on show is kept until then (and
    /// may be: not after picking another way to show it).
    next_pic: Option<Pending>,
    holding: bool,
    hold_ok: bool,
    sharp: Sharp,
    /// The pictures read ahead (the last few), those next to the one shown, and whether they're
    /// being read.
    ahead: Kept<FileId, Read>,
    near: Vec<Entry>,
    /// The picture's place among the folder's pictures (from 1) and how many there are.
    place: Option<(usize, usize)>,
    reading_ahead: bool,
    /// The thumbnail on the card, and the file's path it's for.
    about_thumb: Option<(String, Arc<gpui::RenderImage>)>,
    /// The text selected, and whether the button is down to change it.
    sel: Option<Sel>,
    selecting: bool,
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
    /// The text's pieces shown plain, to colour one after the other (each goes on from the
    /// parser's state the one before left), and the file (`asked`) of the one being coloured.
    colour_jobs: std::collections::VecDeque<text::ColourJob>,
    colouring: Option<u64>,
    /// Font files loaded for their samples (path and time changed), and their family.
    fonts: std::collections::HashMap<(String, i64), SharedString>,
    /// The picture shown full screen; whether the window was made full screen for it, and what
    /// had the keys before.
    full: bool,
    full_os: bool,
    back_focus: Option<gpui::FocusHandle>,
    /// The keys, while the picture is full screen.
    focus: gpui::FocusHandle,
    /// The file in a ZIP shown in place, as (device, ZIP) and its name and size.
    zip_showing: Option<((String, String, u64, i64), String)>,
    /// Where the file shown comes from, when it's in a ZIP.
    context: Option<ZipContext>,
    /// The ZIP's own listing, to go back to from a file opened from it.
    zip_from: Option<(String, Arc<Device>, Entry)>,
    /// What the PDF reader (its night turned on or off) or the book (Edit) asks, passed on.
    view_sub: Option<gpui::Subscription>,
    /// Where the files are (a pane's source key) and the computer's device, for the player.
    media_src: Option<(String, Arc<Device>)>,
    /// The window was made full screen by a player that's gone: to be left at the next render.
    leave_os_full: bool,
    /// The picture's tools (`photo_tools.rs`).
    tools: Tools,
    /// The pictures picked, when they can be compared, and the comparing (`compare.rs`).
    compare_set: Option<(String, Arc<Device>, Vec<Entry>)>,
    cmp: compare::CompareView,
    /// Finding in the text (`find.rs`), the lines' scroll (to go to a match), and whether the
    /// keys go back to the text at the next render (the find bar closed).
    find: find::TextFind,
    lines_scroll: gpui::UniformListScrollHandle,
    refocus_text: bool,
}

impl Preview {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Preview {
            full: false,
            full_os: false,
            back_focus: None,
            focus: cx.focus_handle(),
            view_sub: None,
            media_src: None,
            leave_os_full: false,
            tools: Tools::default(),
            compare_set: None,
            cmp: Default::default(),
            context: None,
            zip_showing: None,
            zip_from: None,
            wide: false,
            edged: true,
            shown: Shown::Nothing,
            asked: 0,
            showing: None,
            last: None,
            forced: None,
            wrapped: ListState::new(0, ListAlignment::Top, px(400.)),
            colour_jobs: Default::default(),
            colouring: None,
            fonts: Default::default(),
            zoom: None,
            pan: pictures::FROM_TOP,
            drag: None,
            nat: None,
            room: (0., 0.),
            stage_at: Default::default(),
            open_as: None,
            lang: None,
            lang_menu: None,
            fit_menu: None,
            bar_near: false,
            place: None,
            next_pic: None,
            holding: false,
            hold_ok: true,
            sharp: Sharp::No,
            ahead: Kept::new(KEPT),
            near: vec![],
            reading_ahead: false,
            about_thumb: None,
            sel: None,
            selecting: false,
            turns: 0,
            turned: None,
            turning: None,
            doomed: Vec::new(),
            pic_render: None,
            stage: Default::default(),
            find: find::TextFind::new(cx),
            lines_scroll: Default::default(),
            refocus_text: false,
        }
    }

    /// Frees the picture shown (and its turned copy) before something else is shown.
    pub(super) fn free_picture(&mut self, cx: &mut Context<Self>) {
        if let Shown::Picture(_, pic, _) = &self.shown {
            pic.forget(cx);
        }
        if let Some(r) = self.pic_render.take() {
            self.doomed.push(r);
        }
        if let Some((_, r)) = self.about_thumb.take() {
            self.doomed.push(r);
        }
        self.forget_tools();
        self.free_compared(cx);
        // A turned copy belongs to the picture it was made from.
        self.clear_turned();
        if let Shown::Office(_, view) = &self.shown {
            for image in view.update(cx, |v, _| v.take_images()) {
                image.remove_asset(cx);
            }
        }
        // A PDF's pages are in the atlas too: freed at this preview's next render.
        if let Shown::Pdf(_, view) = &self.shown {
            let pages = view.update(cx, |v, _| v.take_images());
            self.doomed.extend(pages);
        }
        // A player stops decoding when it's dropped; its frames leave the atlas at the next render.
        if let Shown::Player(_, view) = &self.shown {
            self.leave_os_full |= view.read(cx).full_os();
            let frames = view.update(cx, |v, _| v.take_images());
            self.doomed.extend(frames);
        }
    }

    /// Forgets the turned copy, freeing its picture.
    fn clear_turned(&mut self) {
        self.turning = None;
        if let Some((_, old)) = self.turned.take() {
            self.doomed.push(old);
        }
    }

    /// Shows that several items are picked, `bytes` in all; 2 to 4 pictures can be compared.
    pub fn several(
        &mut self,
        n: usize,
        bytes: u64,
        compare: Option<(String, Arc<Device>, Vec<Entry>)>,
        cx: &mut Context<Self>,
    ) {
        self.compare_set = compare;
        self.showing = None;
        self.last = None;
        self.context = None;
        self.zip_showing = None;
        self.zip_from = None;
        self.asked += 1;
        self.holding = false;
        self.drop_pending(cx);
        self.free_picture(cx);
        self.shown = Shown::Several(n, bytes);
        cx.notify();
    }

    /// Shows the file shown now as `how` (`None`: as usual), when it isn't already: the files'
    /// menu's Preview as, as Open as does.
    pub fn show_forced(&mut self, how: Option<As>, cx: &mut Context<Self>) {
        if self.last.is_some() && self.forced != how {
            self.show_as(how, cx);
        }
    }

    /// Shows the file shown now another way (`None`: its own).
    fn show_as(&mut self, how: Option<As>, cx: &mut Context<Self>) {
        self.forced = how;
        self.hold_ok = false;
        self.open_as = None;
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
            self.context = None;
            self.zip_showing = None;
            self.zip_from = None;
            self.asked += 1;
            self.showing = None;
            self.last = None;
            self.holding = false;
            self.drop_pending(cx);
            self.free_picture(cx);
            self.shown = Shown::Nothing;
            cx.notify();
            return;
        };
        let id = (key.clone(), e.path.clone(), e.size, e.mtime);
        if self.showing.as_ref() == Some(&id) {
            return;
        }
        // A file opened from this ZIP's listing stays until the way back is taken.
        if let Some((_, _, z)) = &self.zip_from {
            if (&z.path, z.size, z.mtime) == (&e.path, e.size, e.mtime) {
                return;
            }
        }
        self.context = None;
        self.zip_showing = None;
        self.zip_from = None;
        if self.last.as_ref().map(|l| &l.2.path) != Some(&e.path) {
            self.forced = None;
            self.lang = None;
        }
        self.hold_ok = true;
        self.last = Some((key, dev, e));
        self.load(cx);
    }

    /// The pictures next to the one shown (the pane knows them): read ahead. And its place among
    /// them all, for its details.
    /// And the pictures around it, for the strip full screen (the first's place, from 1).
    pub fn set_near(
        &mut self,
        near: Vec<Entry>,
        place: Option<(usize, usize)>,
        strip: (usize, Vec<Entry>),
        cx: &mut Context<Self>,
    ) {
        self.near = near;
        self.place = place;
        self.set_strip(strip);
        self.read_ahead(cx);
        cx.notify();
    }

    /// A new picture is shown unzoomed, from its top (from its left fitted to the height); or,
    /// when the setting keeps it, at the zoom and place the last one had.
    fn fresh_view(&mut self, cx: &gpui::App) {
        self.drag = None;
        let p = crate::settings::prefs_ref(cx);
        if p.pic_keep_view && self.zoom.is_some() {
            return;
        }
        self.zoom = None;
        self.pan = pictures::start_pan(pictures::PicFit::from_pref(&p.pic_fit));
    }

    /// A picture decoded while another is on show takes its place (the zoom and pan start over,
    /// unless it's the same one at its own size).
    fn swap_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready = match &self.next_pic {
            Some(Pending {
                shown: Shown::Picture(_, image, _),
                ..
            }) => image.render(window, cx).is_some(),
            _ => false,
        };
        if !ready {
            return;
        }
        let Some(p) = self.next_pic.take() else {
            return;
        };
        if !p.keep_view {
            self.fresh_view(cx);
        }
        self.free_picture(cx);
        self.holding = false;
        self.shown = p.shown;
        self.sharp = if p.sharp { Sharp::Yes } else { Sharp::No };
        if !p.sharp {
            self.read_ahead(cx);
        }
    }

    /// The ways the file can be shown, the first its own.
    fn ways(&self) -> Vec<(Option<As>, String)> {
        let name = self
            .last
            .as_ref()
            .map(|l| l.2.name.clone())
            .unwrap_or_default();
        let x = ext(&name);
        let own = if x.is_empty() {
            "As usual".to_string()
        } else {
            format!("As usual (.{x})")
        };
        let mut v = vec![
            (None, own),
            (Some(As::Text), "As text".to_string()),
            (Some(As::Bytes), "As bytes".to_string()),
        ];
        if picture_format(&name).is_none() {
            v.push((Some(As::Picture), "As a picture".into()));
        }
        if !is_zip(&name) {
            v.push((Some(As::Zip), "As a ZIP".into()));
        }
        if is_delimited(&name) {
            v.push((Some(As::Table), "As a table".into()));
        }
        if !is_log(&name) {
            v.push((Some(As::Log), "As a log".into()));
        }
        // As a video is added by the menu: it plays in the pane's player, not here.
        v
    }

    /// The Open as menu, under the button that asked for it.
    fn open_as_menu(&self, t: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.open_as?;
        let ways = self.ways();
        let current = ways.iter().position(|w| w.0 == self.forced).unwrap_or(0);
        let hows: Vec<Option<As>> = ways.iter().map(|w| w.0).collect();
        let mut labels: Vec<SharedString> = ways.into_iter().map(|w| w.1.into()).collect();
        // A video or sound whose name doesn't say so (no extension, a download's `.part`): played
        // in the pane anyway, as the files' menu's Preview as > A video does.
        let video = self
            .last
            .as_ref()
            .map(|l| l.2.clone())
            .filter(|e| !crate::player::plays(&e.name));
        if video.is_some() {
            labels.push("As a video".into());
        }
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "preview-open-as-menu",
            at,
            labels,
            current,
            t,
            3,
            move |i, _, cx| {
                if i == hows.len() {
                    if let Some(e) = video.clone() {
                        let _ = me.update(cx, |_, cx| cx.emit(PreviewEvent::PlayAsVideo(e)));
                    }
                    return;
                }
                let how = hows.get(i).copied().flatten();
                let _ = me.update(cx, |this, cx| {
                    if how != this.forced {
                        this.show_as(how, cx);
                    }
                });
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.open_as = None;
                    cx.notify();
                });
            },
        ))
    }

    /// Colours the text as the language with extension `lang` (`None`: as its name says): it's
    /// read and coloured again.
    fn set_language(&mut self, lang: Option<&'static str>, cx: &mut Context<Self>) {
        if self.lang != lang {
            self.lang = lang;
            self.show_as(self.forced, cx);
        }
    }

    /// The language the text is coloured as: picked, else as its name says.
    fn language_label(&self) -> &'static str {
        let ext = self.lang.unwrap_or_else(|| {
            let name = self.last.as_ref().map_or("", |l| l.2.name.as_str());
            highlight::language_of(name, "")
        });
        highlight::LANGUAGES
            .iter()
            .find(|(_, e)| *e == ext)
            .map_or("Plain text", |(l, _)| *l)
    }

    /// The list of languages: as its name says, then each there is.
    fn language_menu(&self, t: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.lang_menu?;
        let name = self.last.as_ref().map_or("", |l| l.2.name.as_str());
        let own = highlight::LANGUAGES
            .iter()
            .find(|(_, e)| *e == highlight::language_of(name, ""))
            .map_or("Plain text", |(l, _)| *l);
        let mut options: Vec<SharedString> = vec![format!("As its name says ({own})").into()];
        options.extend(
            highlight::LANGUAGES
                .iter()
                .map(|(l, _)| SharedString::from(*l)),
        );
        let current = self
            .lang
            .and_then(|x| highlight::LANGUAGES.iter().position(|(_, e)| *e == x))
            .map_or(0, |i| i + 1);
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "preview-language-menu",
            at,
            options,
            current,
            t,
            3,
            move |i, _, cx| {
                let lang = i.checked_sub(1).map(|i| highlight::LANGUAGES[i].1);
                let _ = me.update(cx, |this, cx| this.set_language(lang, cx));
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.lang_menu = None;
                    cx.notify();
                });
            },
        ))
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
        if std::mem::take(&mut self.refocus_text) {
            window.focus(&self.focus);
        }
        if std::mem::take(&mut self.leave_os_full) && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        // A picture's size, its own (from its header, else as decoded) and turned, and the
        // turned copy when it's turned.
        self.swap_picture(window, cx);
        let mut natural = None;
        let mut soft = false;
        let mut tile_turns = None;
        if let Shown::Picture(_, image, dims) = &self.shown {
            let (image, dims) = (image.clone(), *dims);
            let decoded = image.render(window, cx);
            self.pic_render = decoded.clone();
            let size = decoded.as_ref().map(|r| {
                let s = r.size(0);
                (s.width.0 as f32, s.height.0 as f32)
            });
            let own = natural_size(dims, size);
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
            // Zoomed past the shrunk copy: the file's own pixels are wanted.
            if let (Some(n), Some(d)) = (natural, size) {
                let z = self.current_zoom(cx);
                soft = self.sharp == Sharp::No && too_soft(n, d, z);
                // Its own size is past what one texture holds: drawn in tiles over it.
                let d = turned_size(d, drawn_turns);
                if self.sharp == Sharp::Yes
                    && n.0.max(n.1) > thumbs::SIDE_MAX as f32
                    && too_soft(n, d, z)
                {
                    tile_turns = Some(drawn_turns);
                }
            }
        }
        self.nat = natural;
        if soft {
            self.want_original(cx);
        }
        if let Some(turns) = tile_turns {
            self.want_tiles(turns, cx);
        }
        // A paused GIF's frame is turned as the picture is.
        if let Some((i, turns, _)) = &self.tools.frame {
            if *turns != self.turns {
                let i = *i;
                self.show_frame(i, cx);
            }
        }
        self.want_details(cx);
        self.want_strip(cx);
        // Full screen only while a picture is shown, or the next one is being read.
        let next_is_picture = matches!(self.shown, Shown::Loading(_))
            && self.last.as_ref().is_some_and(|l| is_picture(&l.2.name));
        if self.full && !matches!(self.shown, Shown::Picture(..)) && !next_is_picture {
            self.set_full(false, window, cx);
        }
        let full = self.full;
        {
            let (sw, sh) = self.stage.get();
            let pad = if full { 0. } else { 2. * PAD };
            self.room = ((sw - pad).max(0.), (sh - pad).max(0.));
            if let Some(n) = self.nat {
                let z = self.current_zoom(cx);
                self.pan = clamp_pan(self.pan, (n.0 * z, n.1 * z), self.room);
            }
        }
        let base = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .when(self.edged, |d| d.border_l_1().border_color(t.line));
        let note = |words: String, color| {
            div()
                .p_4()
                .text_color(color)
                .child(words)
                .into_any_element()
        };
        let mut compare_body =
            matches!(self.shown, Shown::Compare(_)).then(|| self.compare_view(window, t, cx));
        let body = match &self.shown {
            Shown::Nothing => crate::widgets::empty_state(
                Icon::Preview,
                "No preview",
                Some("Select one file to see it here.".into()),
                t,
            )
            .into_any_element(),
            Shown::Several(n, bytes) => {
                let state = crate::widgets::empty_state(
                    Icon::File,
                    format!("{n} items picked"),
                    Some(format!("{} in all.", folder::human_size(*bytes)).into()),
                    t,
                );
                if self.can_compare() {
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(state)
                        .child(crate::widgets::word_button(
                            "preview-compare",
                            Some(Icon::Compare),
                            "Compare side by side",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.start_compare(cx)),
                        ))
                        .into_any_element()
                } else {
                    state.into_any_element()
                }
            }
            Shown::Compare(_) => compare_body
                .take()
                .unwrap_or_else(|| div().into_any_element()),
            // The next picture is being read: stay full screen, on black, and keep the keys.
            Shown::Loading(name) if full => {
                let vp = window.viewport_size();
                let shown = div()
                    .id("picture-full")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::picture_keys))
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
            Shown::ToBytes(_) | Shown::ToEpub(_) | Shown::ToOffice(..) => {
                note(String::new(), t.muted)
            }
            Shown::Office(_, view) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(view.clone())
                .into_any_element(),
            Shown::Epub(_, view) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(view.clone())
                .into_any_element(),
            Shown::Zip { tree, .. } => {
                let n = tree.visible.len();
                let more = (tree.total as usize).saturating_sub(tree.nodes.len());
                let summary = tree.summary.clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .px_3()
                            .pb_1()
                            .text_xs()
                            .text_color(t.subtle)
                            .child(summary),
                    )
                    .child(
                        uniform_list(
                            "zip-rows",
                            n,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                let t = theme(cx);
                                let Shown::Zip { tree, .. } = &this.shown else {
                                    return vec![];
                                };
                                range
                                    .filter_map(|i| {
                                        let at = *tree.visible.get(i)?;
                                        tree.nodes.get(at).map(|r| (i, at, r))
                                    })
                                    .map(|(i, at, r)| {
                                        let open = tree.open.contains(&r.path);
                                        let pdf = !r.dir && ext(&r.name) == "pdf";
                                        let tip = SharedString::from(
                                            r.path.trim_end_matches('/').to_string(),
                                        );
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
                                            .when(r.dir || pdf, |d| {
                                                d.cursor_pointer().on_click(cx.listener(
                                                    move |this, _, _, cx| this.zip_row(at, cx),
                                                ))
                                            })
                                            .child(if r.dir {
                                                let c = crate::widgets::sized_icon(
                                                    Icon::Chevron,
                                                    12.,
                                                    t.subtle,
                                                );
                                                if open {
                                                    c.with_transformation(
                                                        gpui::Transformation::rotate(
                                                            gpui::percentage(0.25),
                                                        ),
                                                    )
                                                    .into_any_element()
                                                } else {
                                                    c.into_any_element()
                                                }
                                            } else {
                                                div().w(px(12.)).flex_none().into_any_element()
                                            })
                                            .child(crate::widgets::icon(
                                                if r.dir { Icon::Folder } else { Icon::File },
                                                if r.dir { t.accent } else { t.subtle },
                                            ))
                                            .child(
                                                div()
                                                    .id(("zip-name", i))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(r.name.clone())
                                                    .tooltip(move |_, cx| {
                                                        crate::widgets::Tip::view(tip.clone(), cx)
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.subtle)
                                                    .child(folder::human_size(r.size)),
                                            )
                                    })
                                    .collect()
                            }),
                        )
                        .flex_1()
                        .scrollbars(),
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
            Shown::Message(_, words) => note(words.clone(), t.muted),
            // What went wrong, then what's known of the file, as for one it doesn't show.
            Shown::Failed(why) => div()
                .flex()
                .flex_col()
                .items_start()
                .child(note(why.clone(), t.danger))
                .child(div().px_4().child(crate::widgets::icon_button(
                    "preview-retry",
                    Icon::Refresh,
                    "Try again",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.showing = None;
                        this.load(cx);
                    }),
                )))
                .children(
                    self.last
                        .as_ref()
                        .filter(|_| self.context.is_none())
                        .map(|(_, _, e)| about(e, None, t).w_full().pt_4()),
                )
                .into_any_element(),
            Shown::ToPlayer(_) => note(String::new(), t.muted),
            Shown::Popped(name) => note(
                format!("{name} is playing in a window of its own."),
                t.muted,
            ),
            Shown::NoFfmpeg(e) => self.no_ffmpeg(e, t, cx),
            Shown::Player(_, view) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().child(view.clone()))
                .into_any_element(),
            Shown::Picture(_, image, _) => {
                let source: gpui::ImageSource = match (&self.tools.frame, &self.turned) {
                    (Some((_, _, f)), _) => f.clone().into(),
                    (None, Some((_, r))) => r.clone().into(),
                    (None, None) => image.source(),
                };
                let drawn_turns = self.turned.as_ref().map_or(0, |x| x.0);
                let backdrop = self.backdrop(cx);
                let (can_back, can_on) = self.can_step();
                let stage = self.stage.clone();
                let stage_at = self.stage_at.clone();
                let me = cx.entity_id();
                let (sw, sh) = stage.get();
                let z = self.current_zoom(cx);
                let pad = if full { 0. } else { PAD };
                let picture = match natural {
                    Some((w, h)) if sw > 0. && sh > 0. => {
                        let (cw, ch) = (w * z, h * z);
                        let left = pad + (self.room.0 - cw) / 2. + self.pan.0;
                        let top = pad + (self.room.1 - ch) / 2. + self.pan.1;
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .child(
                                img(source.clone())
                                    .absolute()
                                    .left(px(left))
                                    .top(px(top))
                                    .w(px(cw))
                                    .h(px(ch))
                                    .object_fit(ObjectFit::Fill),
                            )
                            // Past what one texture holds, the file's own pixels over it.
                            .children(self.tile_views((left, top, cw, ch), drawn_turns))
                            .into_any_element()
                    }
                    _ => img(source.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                };
                // The picture on a card, so its edges show on any background; full screen, on
                // black. It is dragged, and the wheel moves or zooms it.
                let cropping = self.tools.crop.is_some();
                let edge = |id: &'static str, left: bool| {
                    div()
                        .id(id)
                        .group(id)
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(px(step_zone(sw)))
                        .when(left, |d| d.left_0().justify_start())
                        .when(!left, |d| d.right_0().justify_end())
                        .flex()
                        .items_center()
                        .px_3()
                        .cursor_pointer()
                        .child(div().opacity(0.).group_hover(id, |s| s.opacity(1.)).child(
                            crate::widgets::icon(
                                if left { Icon::Back } else { Icon::Forward },
                                if full { gpui::white().into() } else { t.muted },
                            ),
                        ))
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            // Every click steps, quick ones too: a double click here is two
                            // steps, not a zoom (`press`).
                            if !this.was_dragged() {
                                cx.emit(PreviewEvent::Step(if left { -1 } else { 1 }));
                            }
                        }))
                };
                let card = div()
                    .id("picture-stage")
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .when(!full, |d| d.rounded(crate::theme::size::r8()).bg(t.hover))
                    .track_focus(&self.focus)
                    .when(!full, |d| d.on_key_down(cx.listener(Self::picture_keys)))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(Self::press))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.tools.menu = Some(ev.position);
                            this.tools.menu_on_picture = true;
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, ev, _, cx| this.drag_to(ev, cx)))
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.drag = None;
                            this.crop_up(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.drag = None;
                            this.crop_up(cx);
                        }),
                    )
                    .on_hover(cx.listener(|this, over: &bool, _, cx| {
                        if !*over && this.tools.pointer.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_scroll_wheel(cx.listener(|this, ev, _, cx| this.wheel(ev, cx)))
                    .child(
                        gpui::canvas(
                            move |b, _, cx| {
                                let now = (f32::from(b.size.width), f32::from(b.size.height));
                                stage_at.set((f32::from(b.origin.x), f32::from(b.origin.y)));
                                if stage.get() != now {
                                    stage.set(now);
                                    cx.notify(me);
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .when(full && backdrop == Backdrop::Checker, |d| {
                        d.child(checkerboard())
                    })
                    .child(picture)
                    .children(self.crop_overlay(t, cx))
                    .when(can_back && !cropping, |d| {
                        d.child(edge("pic-edge-left", true))
                    })
                    .when(can_on && !cropping, |d| {
                        d.child(edge("pic-edge-right", false))
                    })
                    .children(self.loupe_view(source, t, cx))
                    .children(self.details_panel(t, cx))
                    .children(self.note_view(t));
                let crop_bar = self.crop_bar(t, window, cx);
                let sizes_menu = self.crop_sizes_menu(t, cx);
                let more = self.more_menu(t, cx);
                let bar = self.picture_bar(t, cx);
                let fit_menu = self.fit_menu_view(t, cx);
                if full {
                    let vp = window.viewport_size();
                    // The bar floats over the picture, shown only while the pointer is near the
                    // bottom (or on the bar, or its menu is open). It takes the clicks on it, so
                    // they don't step or drag the picture under it.
                    let shown_bar = self.bar_near
                        || self.fit_menu.is_some()
                        || self.tools.menu.is_some()
                        || crop_bar.is_some();
                    let strip = self.strip_view(t, cx).map(|s| {
                        s.opacity(if shown_bar { 1. } else { 0. })
                            .hover(|s| s.opacity(1.))
                    });
                    let bar = div()
                        .id("picture-full-bar")
                        .absolute()
                        .bottom(px(BAR_GAP))
                        .left_0()
                        .right_0()
                        .px(px(BAR_GAP))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .children(crop_bar)
                        .children(strip)
                        .child(
                            bar.id("picture-full-bar-box")
                                .occlude()
                                .p_1p5()
                                .rounded(crate::theme::size::r12())
                                .bg(t.overlay)
                                .shadow(t.floating())
                                .opacity(if shown_bar { 1. } else { 0. })
                                .hover(|s| s.opacity(1.)),
                        );
                    // The picture's details float at the top, shown with the bar.
                    let info = self.picture_info(t, cx).map(|info| {
                        div()
                            .absolute()
                            .top(px(BAR_GAP))
                            .left_0()
                            .right_0()
                            .px(px(BAR_GAP))
                            .flex()
                            .justify_center()
                            .child(
                                info.id("picture-full-info")
                                    .occlude()
                                    .opacity(if shown_bar { 1. } else { 0. })
                                    .hover(|s| s.opacity(1.)),
                            )
                    });
                    let (near, top) = (vp.height - px(BAR_ZONE), px(BAR_ZONE));
                    let shown = div()
                        .id("picture-full")
                        .relative()
                        .track_focus(&self.focus)
                        .on_key_down(cx.listener(Self::picture_keys))
                        .on_mouse_move(cx.listener(
                            move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                                let now = ev.position.y >= near || ev.position.y <= top;
                                if now != this.bar_near {
                                    this.bar_near = now;
                                    cx.notify();
                                }
                            },
                        ))
                        .w(vp.width)
                        .h(vp.height)
                        .bg(match backdrop {
                            Backdrop::Grey => gpui::rgb(0x808080).into(),
                            Backdrop::White => gpui::white(),
                            Backdrop::Black | Backdrop::Checker => gpui::black(),
                        })
                        .child(card)
                        .child(bar)
                        .children(info);
                    // The menu goes beside the full screen view, not in it: it is drawn deferred
                    // already, and GPUI can't defer drawing inside what's deferred.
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
                        .children(fit_menu)
                        .children(more)
                        .children(sizes_menu)
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(div().flex_1().min_h_0().p_1().child(card))
                        .children(crop_bar.map(|b| div().flex_none().px_1().child(b)))
                        .child(bar.flex_none().h(px(40.)).px_2())
                        .children(fit_menu)
                        .children(more)
                        .children(sizes_menu)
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
                    .scrollbars()
                    .into_any_element()
            }
            Shown::FontBytes(..) => note(String::new(), t.muted),
            Shown::About(e) => {
                let thumb = self
                    .about_thumb
                    .as_ref()
                    .filter(|(p, _)| *p == e.path)
                    .map(|(_, r)| r.clone());
                let e2 = e.clone();
                about(e, thumb, t)
                    .when(!e.dir && crate::db::opens(&e.name), |d| {
                        d.child(
                            div()
                                .pt_3()
                                .flex()
                                .flex_row()
                                .child(crate::widgets::icon_button(
                                    "preview-open-db",
                                    Icon::Database,
                                    "Open in Databases",
                                    true,
                                    t,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.emit(PreviewEvent::OpenDb(e2.clone()))
                                    }),
                                )),
                        )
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
                let list_el = if n == 0 && next.is_none() {
                    note("Empty".into(), t.muted)
                } else if wrap {
                    let me = cx.entity().downgrade();
                    crate::scrollbar::list(
                        "preview-wrapped",
                        list(self.wrapped.clone(), move |i, _, cx| {
                            let Some(me) = me.upgrade() else {
                                return div().into_any_element();
                            };
                            me.update(cx, |this, cx| this.text_row(i, numbers, true, cx))
                        })
                        .flex_1()
                        .font_family(MONO)
                        .text_xs()
                        .py_1(),
                        &self.wrapped,
                    )
                    .into_any_element()
                } else {
                    let lines = uniform_list(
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
                    .track_scroll(self.lines_scroll.clone())
                    .flex_1()
                    .py_1();
                    crate::scrollbar::uniform(lines, Some(&self.lines_scroll)).into_any_element()
                };
                let find_bar = self.find_bar(t, window, cx);
                // Selecting: the pane's copy and select-all keys act on this while it has focus.
                div()
                    .id("preview-text")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .track_focus(&self.focus)
                    .key_context("PreviewText")
                    .on_action(cx.listener(Self::copy_text))
                    .on_action(cx.listener(Self::select_all_text))
                    .on_action(cx.listener(|this, _: &find::FindInText, window, cx| {
                        this.open_find(window, cx)
                    }))
                    .on_action(
                        cx.listener(|this, _: &find::FindNextInText, _, cx| this.step_find(1, cx)),
                    )
                    .on_action(cx.listener(|this, _: &find::FindPreviousInText, _, cx| {
                        this.step_find(-1, cx)
                    }))
                    .on_action(cx.listener(|this, _: &find::CloseTextFind, _, cx| {
                        if this.find.is_on() {
                            this.close_find(cx);
                        } else {
                            cx.propagate();
                        }
                    }))
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, _| this.selecting = false),
                    )
                    .on_mouse_up_out(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, _| this.selecting = false),
                    )
                    .children(find_bar)
                    .child(list_el)
                    .into_any_element()
            }
        };
        // A file opened from the preview's listing of a ZIP: the way back to it.
        let body = match &self.context {
            Some(c) if c.back => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .px_3()
                        .pb_1()
                        .child(crate::widgets::icon_button(
                            "zip-back",
                            Icon::Back,
                            "Back to the ZIP",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.zip_back(cx)),
                        )),
                )
                .child(body)
                .into_any_element(),
            _ => body,
        };
        // While a picture is held for the next one, the name is the next one's.
        let waiting = self.holding || self.next_pic.is_some();
        let title = match &self.shown {
            _ if waiting && self.last.is_some() => self.last.as_ref().map(|l| l.2.name.clone()),
            Shown::Picture(name, ..)
            | Shown::Pdf(name, _)
            | Shown::Bytes(name, _)
            | Shown::Epub(name, _)
            | Shown::Office(name, _)
            | Shown::Zip { name, .. }
            | Shown::Text { name, .. }
            | Shown::Font(name, _)
            | Shown::Player(name, _)
            | Shown::Popped(name)
            | Shown::Message(name, _)
            | Shown::Loading(name) => Some(name.clone()),
            Shown::About(e) | Shown::NoFfmpeg(e) => Some(e.name.clone()),
            Shown::Failed(_) if self.context.is_none() => {
                self.last.as_ref().map(|l| l.2.name.clone())
            }
            _ => None,
        };
        // Beside the name: the size, and a picture's width × height.
        let mut measures: Vec<String> = vec![];
        if let Some((_, _, e)) = &self.last {
            if !e.dir && title.is_some() && self.context.is_none() {
                measures.push(folder::human_size(e.size));
            }
        }
        if let (false, Shown::Picture(_, _, Some((w, h)))) = (waiting, &self.shown) {
            measures.push(format!("{w} × {h}"));
        }
        // A video's or sound's size and length, once the player has read them.
        if let Shown::Player(_, view) = &self.shown {
            measures.extend(view.read(cx).summary());
        }
        let measures = measures.join(" · ");
        // Under it: the kind, when it changed, and the folder it's in; the path is the tooltip.
        let (info, full_path) = match &self.last {
            // A file from inside a ZIP: its path there, on hovering its name.
            _ if self.context.is_some() => (
                String::new(),
                self.context
                    .as_ref()
                    .map(|c| c.path.clone())
                    .unwrap_or_default(),
            ),
            Some((_, _, e)) if title.is_some() => (
                format!(
                    "{} · {} · {}",
                    folder::kind(e),
                    folder::date(e.mtime),
                    parent_name(&e.path)
                ),
                e.path.clone(),
            ),
            _ => (String::new(), String::new()),
        };
        let wide = self.wide;
        let open_as = self.open_as_menu(t, cx);
        let lang_menu = self.language_menu(t, cx);
        let is_text = matches!(self.shown, Shown::Text { .. });
        base.when_some(title, |d, title| {
            d.child(
                div()
                    .min_h(px(44.))
                    .flex_none()
                    .pl_3()
                    .pr_2()
                    .py_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(
                                        div()
                                            .id("preview-name")
                                            .min_w_0()
                                            .truncate()
                                            .tooltip(move |_, cx| {
                                                crate::widgets::Tip::view(
                                                    full_path.clone().into(),
                                                    cx,
                                                )
                                            })
                                            .child(title),
                                    )
                                    // Cut short in a narrow preview, rather than run under
                                    // the buttons beside.
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(t.subtle)
                                            .child(measures),
                                    ),
                            )
                            .when(!info.is_empty(), |d| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(t.subtle)
                                        .child(info),
                                )
                            }),
                    )
                    .when(is_text, |d| {
                        let p = crate::settings::prefs(cx);
                        d.child(crate::widgets::icon_button(
                            "preview-find",
                            Icon::Search,
                            if cfg!(target_os = "macos") {
                                "Find in the text (⌘F)"
                            } else {
                                "Find in the text (Ctrl+F)"
                            },
                            true,
                            t,
                            cx.listener(|this, _, window, cx| {
                                if this.find.is_on() {
                                    this.close_find(cx);
                                } else {
                                    this.open_find(window, cx);
                                }
                            }),
                        ))
                        .child(crate::widgets::icon_button(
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
                            "preview-language",
                            Icon::Code,
                            format!(
                                "Coloured as {}: pick another language",
                                self.language_label()
                            ),
                            true,
                            t,
                            cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                                this.lang_menu = Some(ev.position());
                                cx.notify();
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
                        "preview-open-as",
                        Icon::Eye,
                        "Open as…",
                        true,
                        t,
                        cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                            this.open_as = Some(ev.position());
                            cx.notify();
                        }),
                    ))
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
        .children(open_as)
        .children(lang_menu)
    }
}

/// The name of the folder a path is in.
fn parent_name(path: &str) -> String {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    match parts.len() {
        0 | 1 => String::new(),
        n => parts[n - 2].to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parent_folder_is_named() {
        assert_eq!(parent_name("/home/a/Pictures/cat.png"), "Pictures");
        assert_eq!(parent_name("C:\\Users\\a\\cat.png"), "a");
        assert_eq!(parent_name("/cat.png"), "");
    }
}
