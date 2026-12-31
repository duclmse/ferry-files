//! The preview beside a pane's list: the selected file's picture, its text (coloured as code, by
//! ferry-core's `preview::highlight`), or what's known about it. Read in the background through
//! the file's `Device`, so a phone's file shows as the computer's does.

use self::ahead::{KEPT, Kept};
use self::pictures::{
    BAR_GAP, BAR_ZONE, PAD, PanDrag, clamp_pan, natural_size, step_zone, too_soft,
};
use self::select::Sel;
use crate::epub_peek::{EpubPeek, EpubPeekEvent};
use crate::folder;
use crate::hex::HexView;
use crate::icons::Icon;
use crate::pdf::{OpenedPdf, PdfEvent, PdfView};
use crate::scrollbar::Scrollbars;
use crate::theme::{MONO, Theme, theme};
use ferry_core::device::{Device, Entry};
use ferry_core::preview::text::{PIECE, TEXT_CAP, piece};
use ferry_core::preview::{archive, highlight, media, thumbs};
use gpui::{
    AnyElement, Context, FontStyle, FontWeight, HighlightStyle, Image, ImageFormat, ListAlignment,
    ListState, ObjectFit, SharedString, StyledText, Window, div, img, list, prelude::*, px,
    uniform_list,
};
use std::ops::Range;
use std::sync::Arc;

mod ahead;
mod body;
mod compare;
mod diffs;
mod find;
mod fonts;
mod frame;
mod loading;
mod media_view;
mod office;
mod pdfs;
#[cfg(test)]
mod pdfs_tests;
mod photo_tools;
mod pictures;
mod select;
mod stage;
mod text;
mod title;
mod tree;
mod zipped;

use self::fonts::{FONT_EXTS, FONT_MAX, font_data};
use self::loading::{about, ext, picture_format};
use self::photo_tools::{Backdrop, Tools, checkerboard};
use self::pictures::{Pic, turn, turned_size};
use self::pictures::{is_heif, is_raw};
use self::text::text;
use self::tree::{IndexTree, ZipTree};
pub(crate) use diffs::{COMPARE_MAX, comparable, read_text};
pub use find::bind_keys;
pub use pictures::is_picture;
pub(crate) use text::style_of;
pub use zipped::{ZipFile, zipped_picture};
mod menus;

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
    /// A video or sound whose name doesn't say so (no extension, a download's `.part`), in the
    /// preview's player.
    Video,
    /// A patch's changes, whatever its name.
    Patch,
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

/// Whether a file of this name is shown as a ZIP's contents: a ZIP, or a RAR, 7z, tar or gz
/// (`packed`).
pub(crate) fn is_zip(name: &str) -> bool {
    ferry_core::inside::is_archive(name)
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
    /// A patch file's changes (`diff_view.rs`), read, and its view once made on the UI thread.
    ToPatch(String, Box<diffs::DiffShown>),
    Patch(String, gpui::Entity<crate::diff_view::DiffView>),
    Zip {
        name: String,
        tree: ZipTree,
    },
    /// What a file index or list has (`tree.rs`).
    Index {
        name: String,
        tree: IndexTree,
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
        encoding: ferry_core::encoding::Encoding,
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
    /// Copy this item, listed in an archive, to paste it outside (its path, as in the archive
    /// opened as a folder).
    CopyOut(String),
    /// Open this file in the computer's app for it.
    OpenOutside(Entry),
    /// Open this file as a double-click would (a file a patch changes).
    OpenFile(Entry),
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

/// A folder's files and bytes as counted so far (`Preview::count_size`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Counted {
    pub files: u64,
    pub bytes: u64,
    /// fsd's index gave these, and folders it leaves out (`target`, `.git` …) are still counted.
    pub more: bool,
}

pub struct Preview {
    /// Shown as wide as the list (the pane watches this), rather than narrow beside it.
    pub wide: bool,
    /// Filling the pane, the files hidden (the pane watches this too).
    pub max: bool,
    /// The width button's menu (right-clicked), where it was opened.
    size_menu: Option<gpui::Point<gpui::Pixels>>,
    /// The menu of an item in an archive's list: where it was opened, and the item's path.
    zip_menu: Option<(gpui::Point<gpui::Pixels>, String)>,
    /// Its left edge drawn as a line: off where what holds it draws one already (the Editor's
    /// tree), and while `max`, where the pane's own edge is right there instead.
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
    /// The folder on the card's files and bytes, and its path; `None` while they're counted.
    dir_size: Option<(String, Option<Counted>)>,
    /// The folder on the card's own folders and other items, and its path.
    dir_kids: Option<(String, (u64, u64))>,
    /// Set to stop the count of `dir_size`, once something else is shown.
    dir_stop: Option<Arc<std::sync::atomic::AtomicBool>>,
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
    /// Pictures GPUI decoded (a document's SVGs), freed with `doomed`: their decode's texture
    /// and the decode itself.
    doomed_decodes: Vec<Arc<gpui::Image>>,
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
    /// What to go to in this file of the computer's once it's shown: Find in folder found it.
    look: Option<(String, crate::find_in::Look)>,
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
    /// How that file was asked for (key, device, the file, whether it's unpacked first), to
    /// ask again once its ZIP's password is typed.
    zip_file: Option<(String, Arc<Device>, ZipFile, bool)>,
    /// The `asked` a password was last asked for, so one failure asks once.
    password_for: u64,
    /// Where the file shown comes from, when it's in a ZIP.
    context: Option<ZipContext>,
    /// The archives' listings a file was opened from, one in the other, to go back to.
    zip_from: Vec<zipped::ZipFrom>,
    /// How far down a tree is scrolled.
    tree_scroll: gpui::UniformListScrollHandle,
    /// The width a tree's table had when last drawn.
    tree_width: std::rc::Rc<std::cell::Cell<f32>>,
    /// What the PDF reader (its night turned on or off) or the book (Edit) asks, passed on.
    view_sub: Option<gpui::Subscription>,
    /// Whether a PDF's contents can be edited here: only where what holds this asks for changes
    /// not saved (`unsaved_pdf`) before it goes.
    pub edits_pdf: bool,
    /// PDFs whose contents have changes not saved, no longer the one shown.
    kept_pdfs: Vec<pdfs::KeptPdf>,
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
    /// The longest line, for the list's width: with its key (how many lines, the last one's
    /// length), as found when the lines were last read.
    widest: std::cell::Cell<((usize, usize), usize)>,
    refocus_text: bool,
    /// The preview was just opened: what it shows takes the keyboard once it's there.
    pub focus_shown: bool,
    /// The file opened to be played: its player plays at once rather than waiting.
    play_next: Option<String>,
}

impl Preview {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // A preview going away (its tab closed) frees its pictures from the atlas, deferred: the
        // window may be in the middle of an update, which `drop_image` can't reach.
        cx.on_release(|this: &mut Preview, cx| {
            let (pictures, decodes) = this.let_go_all(cx);
            if !pictures.is_empty() || !decodes.is_empty() {
                cx.defer(move |cx| {
                    for p in pictures {
                        cx.drop_image(p, None);
                    }
                    for i in decodes {
                        // GPUI's decode is found through a window (any: its cache is the app's).
                        let r = cx.windows().first().and_then(|w| {
                            w.update(cx, |_, w, cx| i.clone().get_render_image(w, cx))
                                .ok()
                                .flatten()
                        });
                        if let Some(r) = r {
                            cx.drop_image(r, None);
                        }
                        i.remove_asset(cx);
                    }
                });
            }
        })
        .detach();
        Preview {
            full: false,
            full_os: false,
            back_focus: None,
            focus: cx.focus_handle(),
            view_sub: None,
            edits_pdf: false,
            kept_pdfs: vec![],
            media_src: None,
            leave_os_full: false,
            tools: Tools::default(),
            compare_set: None,
            cmp: Default::default(),
            context: None,
            zip_showing: None,
            zip_file: None,
            password_for: 0,
            zip_from: vec![],
            tree_scroll: Default::default(),
            tree_width: Default::default(),
            wide: false,
            max: false,
            size_menu: None,
            zip_menu: None,
            edged: true,
            shown: Shown::Nothing,
            asked: 0,
            showing: None,
            last: None,
            look: None,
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
            dir_size: None,
            dir_kids: None,
            dir_stop: None,
            sel: None,
            selecting: false,
            turns: 0,
            turned: None,
            turning: None,
            doomed: Vec::new(),
            doomed_decodes: Vec::new(),
            pic_render: None,
            stage: Default::default(),
            find: find::TextFind::new(cx),
            lines_scroll: Default::default(),
            widest: Default::default(),
            refocus_text: false,
            focus_shown: false,
            play_next: None,
        }
    }

    /// Every picture this preview put on the atlas, once each, for the caller to free as the
    /// preview goes away: the one shown and its copies, the one waiting, those kept to show
    /// again, the photo strip's and those waiting to be freed at the next render; and the
    /// pictures GPUI decoded.
    #[allow(clippy::type_complexity)]
    fn let_go_all(
        &mut self,
        cx: &mut gpui::App,
    ) -> (Vec<Arc<gpui::RenderImage>>, Vec<Arc<gpui::Image>>) {
        self.drop_pending(cx);
        self.free_picture(cx);
        for (pic, _) in self.ahead.drain() {
            pic.forget(cx);
            if let Pic::Pixels(r) = pic {
                self.doomed.push(r);
            }
        }
        let strip = std::mem::take(&mut self.tools.strip_thumbs);
        self.doomed.extend(strip.into_values().flatten());
        let mut all: Vec<Arc<gpui::RenderImage>> = vec![];
        for r in std::mem::take(&mut self.doomed) {
            if !all.iter().any(|a| Arc::ptr_eq(a, &r)) {
                all.push(r);
            }
        }
        (all, std::mem::take(&mut self.doomed_decodes))
    }

    /// Frees the picture shown (and its turned copy) before something else is shown.
    pub(super) fn free_picture(&mut self, cx: &mut gpui::App) {
        if let Shown::Picture(_, pic, _) = &self.shown {
            pic.forget(cx);
        }
        // Pixels kept to show again (`ahead`) stay on the atlas: freed when they leave that
        // instead, as an image drawn after it's freed throws GPUI's atlas out of count.
        if let Some(r) = self.pic_render.take()
            && !self.ahead.holds(|(p, _)| p.is_pixels(&r))
        {
            self.doomed.push(r);
        }
        if let Some((_, r)) = self.about_thumb.take() {
            self.doomed.push(r);
        }
        self.forget_tools();
        self.free_compared(cx);
        // A turned copy belongs to the picture it was made from, and the next picture starts
        // as it was taken.
        self.clear_turned();
        self.turns = 0;
        if let Shown::Office(_, view) = &self.shown {
            // Freed at this preview's next render, like its other pictures.
            for p in view.update(cx, |v, _| v.take_images()) {
                match p {
                    crate::books::Picture::Raster(r) => self.doomed.push(r),
                    crate::books::Picture::Vector(i) => self.doomed_decodes.push(i),
                }
            }
        }
        // A PDF's pages are in the atlas too: freed at this preview's next render.
        if let Shown::Pdf(_, view) = &self.shown {
            let pages = view.update(cx, |v, _| v.take_images());
            self.doomed.extend(pages);
        }
        self.keep_pdf(cx);
        // A player stops decoding when it's dropped; its frames leave the atlas at the next render.
        if let Shown::Player(_, view) = &self.shown {
            self.leave_os_full |= view.read(cx).full_os();
            let frames = view.update(cx, |v, _| v.take_images());
            self.doomed.extend(frames);
        }
    }

    /// Keeps a picture read to show it again, freeing what that pushed out: pixels from the
    /// atlas, and a file's decode from GPUI's assets (it was never drawn while it was only kept;
    /// once drawn, it's freed as `pic_render`).
    pub(super) fn keep_ahead(&mut self, id: FileId, read: Read, cx: &mut gpui::App) {
        for (pic, _) in self.ahead.put(id, read) {
            // On show or about to be, it goes when it's let go of (`free_picture`) instead.
            let shown = |s: &Shown| matches!(s, Shown::Picture(_, p, _) if p.same(&pic));
            let in_use = shown(&self.shown)
                || self.next_pic.as_ref().is_some_and(|p| shown(&p.shown))
                || self.pic_render.as_ref().is_some_and(|r| pic.is_pixels(r));
            if in_use {
                continue;
            }
            match pic {
                Pic::Pixels(r) => self.doomed.push(r),
                Pic::File(_) => pic.forget(cx),
            }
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
        self.zip_from.clear();
        self.asked += 1;
        self.holding = false;
        self.drop_pending(cx);
        self.free_picture(cx);
        self.shown = Shown::Several(n, bytes);
        cx.notify();
    }

    /// Shows the file shown now as `how` (`None`: as usual), when it isn't already: the files'
    /// menu's Preview, as Open as does.
    pub fn show_forced(&mut self, how: Option<As>, cx: &mut Context<Self>) {
        // It's the archive that's picked, not the file opened from its listing.
        self.zip_from.truncate(1);
        self.zip_back(cx);
        if self.last.is_some() && self.forced != how {
            self.show_as(how, cx);
        }
    }

    /// Goes to what Find in folder found in the computer's document `path`: now if it's the one
    /// shown, else once it is.
    pub fn look_for(&mut self, path: String, look: crate::find_in::Look, cx: &mut Context<Self>) {
        self.look = Some((path, look));
        self.look_now(cx);
    }

    #[cfg(test)]
    pub fn shown_book(&self) -> Option<&gpui::Entity<crate::epub_peek::EpubPeek>> {
        match &self.shown {
            Shown::Epub(_, v) => Some(v),
            _ => None,
        }
    }

    fn look_now(&mut self, cx: &mut Context<Self>) {
        let ours = matches!((&self.look, &self.last), (Some((path, _)), Some((key, _, e)))
            if key == "pc" && e.path == *path);
        let shown = matches!(
            self.shown,
            Shown::Pdf(..) | Shown::Epub(..) | Shown::Office(..)
        );
        if !ours || !shown || self.context.is_some() {
            return;
        }
        let Some((_, look)) = self.look.take() else {
            return;
        };
        match &self.shown {
            Shown::Pdf(_, v) => v.update(cx, |v, cx| v.look(&look, cx)),
            Shown::Epub(_, v) => v.update(cx, |v, cx| v.look(&look, cx)),
            Shown::Office(_, v) => v.update(cx, |v, cx| v.look(&look, cx)),
            _ => {}
        }
    }

    /// Shows the file shown now another way (`None`: its own).
    fn show_as(&mut self, how: Option<As>, cx: &mut Context<Self>) {
        self.forced = how;
        self.hold_ok = false;
        self.open_as = None;
        self.zip_menu = None;
        self.showing = None;
        self.load(cx);
    }

    /// Shows `e` from `dev` (`key` names the device for the caches: "pc" or "adb:Pixel 7"), or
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
            self.zip_from.clear();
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
        // Its file renamed: the player followed it (`player::follow`), and plays on.
        let renamed = self.last.as_ref().is_some_and(|l| l.2.path != e.path);
        if let Shown::Player(name, v) = &mut self.shown
            && renamed
            && v.read(cx).path() == e.path
        {
            *name = e.name.clone();
            self.showing = Some(id);
            self.last = Some((key, dev, e));
            cx.notify();
            return;
        }
        if self.follow_pdf(&key, &dev, &e, cx) {
            return;
        }
        // A file opened from this ZIP's listing stays until the way back is taken.
        if let Some(z) = self.zip_from.first().map(|f| &f.zip)
            && (&z.path, z.size, z.mtime) == (&e.path, e.size, e.mtime)
        {
            // Its player let go of it while the preview was hidden.
            if matches!(self.shown, Shown::Nothing) {
                self.load(cx);
            }
            return;
        }
        self.context = None;
        self.zip_showing = None;
        self.zip_from.clear();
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
        self.settle(window, cx);
        let body = self.body(window, t, cx);
        let title = self.title_bar(t, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .when(self.edged && !self.max, |d| {
                d.border_l_1().border_color(t.line)
            })
            .children(title)
            .child(body)
            .children(self.open_as_menu(t, cx))
            .children(self.size_menu_view(t, cx))
            .children(self.zip_menu_view(t, cx))
            .children(self.language_menu(t, cx))
    }
}

/// A line of words in the preview's body.
fn note(words: String, color: gpui::Rgba) -> AnyElement {
    div()
        .p_4()
        .text_color(color)
        .child(words)
        .into_any_element()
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
