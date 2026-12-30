//! Books: a book opened in a pane, its chapters to read (as text: GPUI can't show a
//! book's HTML), each one's XHTML to edit, its info, Check, Find and replace in the whole book, and
//! Save. The books are ferry-core's (`books`); edits splice the original text, and Save backs up
//! the old file.

use crate::editor::{Editor, EditorEvent};
use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon_button, toggle_button, word_button};
use ferry_core::books::epub::{
    Book, ChapterRef, ContentsRow, Issue, Meta, Query, Stats, TocEntry, media_guess,
};
use ferry_core::device::Device;
use ferry_core::find::FindOpts;
use gpui::{
    App, Context, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

mod contents;
mod find;
#[cfg(test)]
mod find_tests;
mod info;
mod panels;
pub(crate) mod place;
mod prose;
mod reading;
mod save;
mod select;
mod text;
mod typing;
pub use prose::{ProseLayout, prose, runs_in, starts as glyph_starts, wrap_indented};
pub use reading::bind_keys;
pub use text::{
    COVER_PX, PICTURE, PICTURE_PX, Picture, blocks, free_all, list_depth, picture_block,
    picture_of, picture_of_format, picture_of_type, picture_paths, resplice,
};

/// Each chapter and its text (None: not readable as text).
type ChapterTexts = Vec<(ChapterRef, Option<String>)>;

pub enum BookEvent {
    Close,
    /// Saved: the folder it's in changed.
    Saved,
    /// A setting changed (the reading text size), to be saved.
    Prefs,
}

/// A match found, listed in Find: its chapter's path and name, and the words around it.
pub(super) struct FoundAt {
    path: String,
    label: String,
    snippet: String,
    /// The match's number in its chapter, and where it is in the snippet.
    k: usize,
    at: std::ops::Range<usize>,
}

/// Where the matches are in a block of a chapter's words (byte ranges), for marking them.
type Marker = Arc<dyn Fn(&str) -> Vec<(usize, usize)> + Send + Sync>;

/// Where a chapter is shown from once it's read: its top, its end, or its first or last match.
#[derive(Clone, Copy, PartialEq)]
enum Land {
    Top,
    End,
    FirstMark,
    LastMark,
    /// The block holding the chapter's match numbered this (from 0).
    Mark(usize),
}

/// The toolbar's width from which the text size control shows.
const ZOOM_FROM: f32 = 640.;

/// Find lists this many matches at first, and this many more at each Show more.
const HITS_SHOWN: usize = 500;

/// The reading text size's setting, and its smallest and largest.
const TEXT_KEY: &str = "book-text";
const TEXT_PX: (f32, f32) = (11., 28.);

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Read,
    Source,
    Info,
}

/// Where a submenu's item is, and how wide the window is: to open the submenu where there's room.
type SubRoom = (gpui::Bounds<gpui::Pixels>, gpui::Pixels);

/// The side panel's tabs, on the left of the page.
#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Contents,
    Find,
}

pub struct BookView {
    dev: Arc<Device>,
    path: String,
    name: String,
    book: Option<Rc<RefCell<Book>>>,
    error: Option<String>,
    chapters: Vec<ChapterRef>,
    at: usize,
    mode: Mode,
    /// The side panel's tab, and whether the panel is shown.
    pane: Pane,
    side: bool,
    /// The Save button's menu, open at that point, and where the button is.
    save_menu: Option<gpui::Point<gpui::Pixels>>,
    save_spot: crate::widgets::Spot,
    /// The chapter chooser's list, open at that point, and where its button is.
    chapter_menu: Option<gpui::Point<gpui::Pixels>>,
    chapter_spot: crate::widgets::Spot,
    /// The table of contents, the Contents row picked, and the field renaming it.
    toc: Vec<TocEntry>,
    /// The book's contents page (`Book::toc_page`), which may not be among the chapters.
    toc_page: Option<String>,
    row: Option<ContentsRow>,
    /// Every row picked, when ⌘ or ⇧ picked more than one (`row` is the last clicked); empty:
    /// `row` alone.
    picks: Vec<ContentsRow>,
    renaming: Option<(Entity<TextField>, Subscription)>,
    /// The name of a new bookmark or chapter being typed.
    adding: Option<(contents::Adding, Entity<TextField>, Subscription)>,
    /// Rename ▸ Find and Replace… in the names of the rows picked.
    name_swap: Option<contents::NameSwap>,
    /// The Contents rows whose rows under them are folded away (`fold_key`).
    folded: std::collections::HashSet<String>,
    /// How far down the Contents rows are.
    toc_scroll: gpui::UniformListScrollHandle,
    /// The reading page's menu: where it's open, and the block it was opened on.
    page_menu: Option<(gpui::Point<gpui::Pixels>, Option<usize>)>,
    /// Where a Contents row's menu is open (it acts on `row`).
    toc_menu: Option<gpui::Point<gpui::Pixels>>,
    /// Its Rename ▸ submenu: open, where its item is (with the window's width, to open it to
    /// the side with room), and where the submenu is, so a click in it isn't outside the menu.
    toc_sub: bool,
    toc_sub_room: Rc<std::cell::Cell<Option<SubRoom>>>,
    toc_sub_at: Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// The chapter as text: (heading level, 0 for a paragraph; its words), and its pictures by
    /// path (`PICTURE` blocks).
    /// Shared with the list that draws it, so drawing a block doesn't copy its words.
    text: Rc<Vec<(u8, SharedString)>>,
    pictures: Rc<HashMap<String, Picture>>,
    /// Pictures replaced, freed at the next render (`free_all`).
    retired: Vec<Picture>,
    /// Bumped by each chapter shown and each cover read, so a slow one that's been overtaken is
    /// dropped when it arrives.
    show_gen: u64,
    cover_gen: u64,
    /// Where to show the chapter from when it's in (its end, turning back to the previous one).
    land: Land,
    /// And from this place, found again (`place.rs`): where the preview or Raw content was.
    to_place: Option<place::Place>,
    editor: Option<(Entity<Editor>, Subscription)>,
    /// The path of the chapter `editor` has.
    editing: String,
    meta: Vec<(&'static str, Entity<TextField>)>,
    /// Info's cover picture and the package's counts.
    cover: Option<Picture>,
    /// The book names a cover, whether or not its picture can be shown.
    has_cover: bool,
    stats: Option<Stats>,
    issues: Option<Vec<Issue>>,
    find: Option<(Entity<TextField>, Entity<TextField>, Vec<Subscription>)>,
    hits: Vec<FoundAt>,
    /// How many hits are listed (Show more lists more), and the chapters not searched.
    hits_shown: usize,
    skipped: Vec<String>,
    /// The matches marked on the reading page, while there's something to find.
    marker: Option<Marker>,
    /// Whether Find shows the Replace with box, and the Replace on each match.
    replace_open: bool,
    /// The match gone to last: its block, and which of the block's matches it is. ⌘G goes on
    /// from it while its block is in view, and it's marked apart from the others.
    mark_at: Option<(usize, usize)>,
    /// Asked to confirm Replace all.
    confirm_all: bool,
    /// Matches taken out of Find's list, which Replace all leaves as they are: (chapter's path,
    /// the match's number there). They hold for the search (`kept_for`, its words and options)
    /// and the book's revision (`kept_rev`) they were taken out at.
    kept: Vec<(String, usize)>,
    kept_for: String,
    kept_rev: u32,
    /// The reading text's size, in pixels.
    text_px: f32,
    /// The toolbar's width, as last drawn (`ZOOM_FROM`).
    bar_w: Rc<std::cell::Cell<f32>>,
    /// The chapters' text for the book's revision (`Book::rev`) it was taken at, for Find.
    find_text: Option<(u32, Arc<ChapterTexts>)>,
    find_opts: FindOpts,
    /// Replace keeps each match's case (Foo becomes Bar, FOO becomes BAR).
    keep_case: bool,
    /// Bumped by each search, so a pending one that's been overtaken doesn't run.
    find_gen: u64,
    /// What to tell, handed to the window's notifications as it's drawn (`told.rs`).
    note: Option<(String, bool)>,
    teller: crate::told::Teller,
    saving: bool,
    /// Asked to close with changes not saved: Save, Close without saving, or Keep editing.
    leaving: bool,
    /// Close once the save asked for has worked.
    close_after_save: bool,
    /// The reading page's list of blocks, its keys, and scrolling on at its edge (`reading.rs`).
    list: gpui::ListState,
    read_focus: gpui::FocusHandle,
    wheel: reading::Wheel,
    /// The words selected on the reading page, whether the mouse is selecting, and where each
    /// block is on screen (`select.rs`).
    sel: Option<select::Sel>,
    selecting: bool,
    /// What a double or triple click selected (its ends, and 2 or 3), for dragging on by words
    /// or lines.
    select_unit: Option<(select::At, select::At, usize)>,
    spots: select::Spots,
    /// Typing on the reading page (`typing.rs`).
    typing_state: typing::Typing,
    /// Check the book as soon as it's open (Check the book, in the files' menu).
    check_first: bool,
}

impl EventEmitter<BookEvent> for BookView {}

impl BookView {
    pub fn new(dev: Arc<Device>, path: String, cx: &mut Context<Self>) -> Self {
        let (d, p) = (dev.clone(), path.clone());
        cx.spawn(async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move {
                    // Streamed from the device a part at a time rather than read whole. The
                    // version is taken first, so a change meanwhile makes the save conflict.
                    let st = d
                        .stat(&p)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| format!("No such file: {p}"))?;
                    let version = d
                        .version(&p)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| format!("No such file: {p}"))?;
                    let src = ferry_core::device::reader::DeviceReader::of(&d, &p, st.size);
                    Book::open_from(src, p.clone(), version).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match opened {
                    Ok(book) => {
                        this.chapters = book.chapters().unwrap_or_default();
                        this.book = Some(Rc::new(RefCell::new(book)));
                        this.reload_contents();
                        // Opened from the preview (or read before): where it was read last.
                        match place::latest(&this.path) {
                            Some((_, p)) => {
                                let at = this.chapter_of(&p);
                                this.to_place = Some(p);
                                this.show(at, cx);
                            }
                            None => this.show(0, cx),
                        }
                        if this.check_first {
                            this.set_mode(Mode::Info, cx);
                        }
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        BookView {
            dev,
            name: ferry_core::device::basename(&path).to_string(),
            path,
            book: None,
            error: None,
            chapters: vec![],
            at: 0,
            mode: Mode::Read,
            pane: Pane::Contents,
            side: true,
            save_menu: None,
            save_spot: Default::default(),
            chapter_menu: None,
            chapter_spot: Default::default(),
            toc: vec![],
            toc_page: None,
            row: None,
            picks: vec![],
            adding: None,
            name_swap: None,
            folded: Default::default(),
            toc_scroll: Default::default(),
            toc_menu: None,
            page_menu: None,
            toc_sub: false,
            toc_sub_room: Rc::default(),
            toc_sub_at: Rc::default(),
            renaming: None,
            text: Rc::new(vec![]),
            pictures: Rc::new(HashMap::new()),
            retired: vec![],
            show_gen: 0,
            cover_gen: 0,
            land: Land::Top,
            to_place: None,
            editor: None,
            editing: String::new(),
            meta: vec![],
            cover: None,
            has_cover: false,
            stats: None,
            issues: None,
            find: None,
            hits: vec![],
            hits_shown: HITS_SHOWN,
            skipped: vec![],
            marker: None,
            replace_open: false,
            mark_at: None,
            confirm_all: false,
            kept: vec![],
            kept_for: String::new(),
            kept_rev: 0,
            bar_w: Rc::new(std::cell::Cell::new(f32::MAX)),
            text_px: crate::settings::prefs_ref(cx)
                .sizes
                .get(TEXT_KEY)
                .map_or(15., |z| z.clamp(TEXT_PX.0, TEXT_PX.1)),
            find_text: None,
            find_opts: FindOpts::default(),
            keep_case: false,
            find_gen: 0,
            note: None,
            teller: Default::default(),
            saving: false,
            leaving: false,
            close_after_save: false,
            list: gpui::ListState::new(0, gpui::ListAlignment::Top, px(600.)),
            read_focus: cx.focus_handle(),
            wheel: reading::Wheel::default(),
            sel: None,
            selecting: false,
            select_unit: None,
            spots: Rc::default(),
            typing_state: Default::default(),
            check_first: false,
        }
    }

    /// Checks the book as soon as it's open, rather than showing its first chapter to read.
    pub fn check_first(&mut self) {
        self.check_first = true;
    }

    /// Whether the book, or the chapter being edited, has changes not saved.
    pub fn dirty(&self, cx: &App) -> bool {
        self.book.as_ref().is_some_and(|b| b.borrow().dirty)
            || self
                .editor
                .as_ref()
                .is_some_and(|(ed, _)| ed.read(cx).is_dirty())
    }

    /// Closes the book, asking first when there are changes not saved.
    fn close(&mut self, cx: &mut Context<Self>) {
        if self.dirty(cx) {
            self.leaving = true;
            cx.notify();
        } else {
            cx.emit(BookEvent::Close);
        }
    }

    /// Keeps the chapter's XHTML being edited in the book, before something else is shown. False
    /// (and why, in the note) when it isn't valid.
    fn commit_chapter(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(ed), Some(book)) = (self.editor.as_ref().map(|e| e.0.clone()), &self.book) else {
            return true;
        };
        if !ed.read(cx).is_dirty() {
            return true;
        }
        let put = book
            .borrow_mut()
            .set_source(&self.editing, &ed.read(cx).saved_text());
        if let Err(e) = put {
            self.note = Some((e.to_string(), true));
            cx.notify();
            return false;
        }
        ed.update(cx, |ed, cx| {
            let state = ed.seal();
            ed.mark_saved(state, cx);
        });
        true
    }

    /// The chapter `by` away from the one shown.
    fn go(&mut self, by: isize, cx: &mut Context<Self>) {
        let to = self.at as isize + by;
        if to >= 0 && (to as usize) < self.chapters.len() {
            self.show(to as usize, cx);
        }
    }

    /// Shows chapter `i`, as text and (in Source) as its XHTML.
    fn show(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        if !self.commit_chapter(cx) {
            return;
        }
        let Some(ch) = self.chapters.get(i).cloned() else {
            return;
        };
        // The same chapter again (after an edit) keeps its place; another one starts at the top.
        let same = self.at == i;
        self.at = i;
        self.mark_at = None;
        self.show_gen += 1;
        let show_gen = self.show_gen;
        // The book isn't `Send`: only the chapter's bytes leave the UI thread, and the reading of
        // its HTML, the blocks and each picture's decoding happen in the background.
        let data = book.borrow().file(&ch.path).map(<[u8]>::to_vec);
        if !same {
            self.set_text(vec![], false);
        }
        let path = ch.path.clone();
        cx.spawn(async move |this, cx| {
            let (text, paths) = cx
                .background_executor()
                .spawn(async move {
                    let html = match data {
                        Some(d) => Book::body_inner_alone(&path, d),
                        None => Err(format!("{path} isn't in the book.")),
                    };
                    match html {
                        Ok(html) => picture_paths(&path, blocks(&html)),
                        Err(e) => (vec![(0, e.to_string())], vec![]),
                    }
                })
                .await;
            let Ok(Some(files)) = this.update(cx, |this, cx| {
                if this.show_gen != show_gen {
                    return None;
                }
                // The same chapter again keeps the pictures it still shows, so they don't blink
                // out while the others are decoded.
                let kept: HashMap<_, _> = this
                    .pictures
                    .iter()
                    .filter(|(p, _)| same && paths.contains(p))
                    .map(|(p, i)| (p.clone(), i.clone()))
                    .collect();
                this.retired.extend(
                    this.pictures
                        .iter()
                        .filter(|(p, _)| !kept.contains_key(*p))
                        .map(|(_, i)| i.clone()),
                );
                this.pictures = Rc::new(kept);
                this.set_text(text, same);
                match std::mem::replace(&mut this.land, Land::Top) {
                    Land::Top => {}
                    Land::End => this.scroll_to_end(),
                    Land::FirstMark => this.scroll_to_mark(Some(0)),
                    Land::LastMark => this.scroll_to_mark(None),
                    Land::Mark(k) => this.scroll_to_mark(Some(k)),
                }
                if let Some(p) = this.to_place.take() {
                    this.land_at(&p);
                }
                cx.notify();
                // The pictures' bytes are copied here (the book is on this thread); decoding and
                // scaling them is not.
                let book = this.book.clone()?;
                let b = book.borrow();
                Some(
                    paths
                        .into_iter()
                        .filter(|p| !this.pictures.contains_key(p))
                        .filter_map(|p| Some((b.file(&p)?.to_vec(), p)))
                        .collect::<Vec<_>>(),
                )
            }) else {
                return;
            };
            if files.is_empty() {
                return;
            }
            let pictures = cx
                .background_executor()
                .spawn(async move {
                    files
                        .into_iter()
                        .filter_map(|(d, p)| Some((picture_of(&p, d, PICTURE_PX)?, p)))
                        .map(|(i, p)| (p, i))
                        .collect::<HashMap<_, _>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.show_gen != show_gen {
                    // Not shown any more: its textures were never put on the screen.
                    return;
                }
                let mut all = (*this.pictures).clone();
                all.extend(pictures);
                this.pictures = Rc::new(all);
                // The blocks are measured again, with their pictures in.
                let n = this.list.item_count();
                resplice(&this.list, n);
                cx.notify();
            });
        })
        .detach();
        self.editor = None;
        if self.mode == Mode::Source {
            self.open_source(cx);
        }
        cx.notify();
    }

    fn open_source(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let Some(ch) = self.chapters.get(self.at).cloned() else {
            return;
        };
        let source = match book.borrow().text(&ch.path) {
            Ok(s) => s,
            Err(e) => {
                self.note = Some((e.to_string(), true));
                return;
            }
        };
        // Edited as XHTML, the chapter's typing can't be taken back on the page.
        self.typing_state.forget(Some(&ch.path));
        let name = ferry_core::device::basename(&ch.path).to_string();
        self.editing = ch.path;
        let ed = cx.new(|cx| Editor::new(name, source, cx));
        let sub = cx.subscribe(&ed, |this, _, ev: &EditorEvent, cx| match ev {
            EditorEvent::Save => {
                if !this.commit_chapter(cx) {
                    return;
                }
                let place = this.place(cx);
                let at = this.at;
                this.mode = Mode::Read;
                this.to_place = place.clone();
                this.show(at, cx);
                this.mode = Mode::Source;
                this.open_source(cx);
                if let Some(p) = &place {
                    this.source_at(p, cx);
                }
                this.note = Some(("Kept in the book. Save the book to write it.".into(), false));
            }
            // A book's chapters are UTF-8 and in no repository: only a file's editor has these.
            EditorEvent::ReadAs(_) | EditorEvent::WantBlame => {}
            EditorEvent::Closed => {
                this.editor = None;
                this.mode = Mode::Read;
                cx.notify();
            }
        });
        self.editor = Some((ed, sub));
        self.mark_source(None, cx);
    }

    fn set_mode(&mut self, m: Mode, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            return;
        }
        // Raw content opens where the page was read, and the page where Raw content was.
        let place = self.place(cx);
        if self.mode == Mode::Source && m != Mode::Source {
            // Shown as text again, with the edits.
            self.to_place = place.clone();
            self.editor = None;
            let at = self.at;
            self.mode = m;
            self.show(at, cx);
        }
        self.mode = m;
        self.note = None;
        self.renaming = None;
        self.adding = None;
        self.name_swap = None;
        match m {
            Mode::Source => {
                self.open_source(cx);
                if let Some(p) = &place {
                    self.source_at(p, cx);
                }
            }
            Mode::Info => {
                self.open_meta(cx);
                self.issues = self.book.as_ref().map(|b| b.borrow().check());
            }
            Mode::Read => {}
        }
        cx.notify();
    }

    /// Shows the side panel on `p`.
    fn open_pane(&mut self, p: Pane, cx: &mut Context<Self>) {
        self.pane = p;
        self.side = true;
        self.renaming = None;
        self.adding = None;
        self.name_swap = None;
        match p {
            Pane::Find => self.open_find(cx),
            Pane::Contents => self.reload_contents(),
        }
        cx.notify();
    }

    /// Shows the side panel on `p`, or hides it when it's showing `p` already.
    fn flip_pane(&mut self, p: Pane, cx: &mut Context<Self>) {
        if self.side && self.pane == p {
            self.side = false;
            self.renaming = None;
            self.adding = None;
            self.name_swap = None;
            cx.notify();
        } else {
            self.open_pane(p, cx);
        }
    }

    /// Reading, or `m` (Raw content, Info) when it isn't shown already.
    fn flip_mode(&mut self, m: Mode, cx: &mut Context<Self>) {
        self.set_mode(if self.mode == m { Mode::Read } else { m }, cx);
    }
}

impl Render for BookView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        free_all(&mut self.retired, window, cx);
        let id = cx.entity_id();
        self.teller.hand_on(id, &mut self.note, &self.name, cx);
        let t = theme(cx);
        use crate::widgets::{button_group, group_button};
        let tab = |i: Icon, label: &'static str, m: Mode, cx: &mut Context<Self>| {
            group_button(
                i,
                label,
                true,
                cx.listener(move |this, _, _, cx| this.flip_mode(m, cx)),
            )
            .on(self.mode == m)
        };
        let side = |i: Icon, label: &'static str, p: Pane, cx: &mut Context<Self>| {
            group_button(
                i,
                label,
                true,
                cx.listener(move |this, _, _, cx| this.flip_pane(p, cx)),
            )
            .on(self.side && self.pane == p)
        };
        let dirty = self.dirty(cx);
        let body = match &self.error {
            Some(e) => div()
                .p_4()
                .text_color(t.danger)
                .child(e.clone())
                .into_any_element(),
            None if self.book.is_none() => div()
                .p_4()
                .text_color(t.muted)
                .child("Opening the book…")
                .into_any_element(),
            None => self.body(cx),
        };
        use reading::{Bigger, FindInBook, NextMatch, PrevMatch, SaveBook, Smaller, UsualSize};
        let reading = self.mode == Mode::Read;
        // Narrow, the text size goes (⌘+ and ⌘− still size the text), so the book's and the
        // chapter's names keep their room.
        let bar_w = self.bar_w.clone();
        let zoom_shown = bar_w.get() >= ZOOM_FROM;
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(reading::BOOK)
            .on_action(cx.listener(|this, _: &FindInBook, window, cx| {
                this.open_pane(Pane::Find, cx);
                if let Some((f, _, _)) = &this.find {
                    window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SaveBook, _, cx| this.save(cx)))
            .on_action(cx.listener(|this, _: &NextMatch, _, cx| this.step_mark(1, cx)))
            .on_action(cx.listener(|this, _: &PrevMatch, _, cx| this.step_mark(-1, cx)))
            .on_action(cx.listener(|this, _: &Bigger, _, cx| this.text_size(1., cx)))
            .on_action(cx.listener(|this, _: &Smaller, _, cx| this.text_size(-1., cx)))
            .on_action(cx.listener(|this, _: &UsualSize, _, cx| this.text_size(0., cx)))
            .child(
                // One line at any width: the book's and the chapter's names show whole while
                // there's room, and give it up (ending in "…") when there isn't; the buttons keep
                // theirs.
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(t.line)
                    .overflow_hidden()
                    .relative()
                    .child(
                        gpui::canvas(
                            move |b, window, _| {
                                let now: f32 = b.size.width.into();
                                if (now - bar_w.get()).abs() > 1.0 {
                                    bar_w.set(now);
                                    // Drawn again next frame: `refresh` while drawing does
                                    // nothing.
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(button_group(
                        "book-side",
                        vec![
                            side(Icon::Contents, "Contents", Pane::Contents, cx),
                            side(
                                Icon::Search,
                                crate::pane::keys(
                                    "Find and replace (⌘F)",
                                    "Find and replace (Ctrl+F)",
                                ),
                                Pane::Find,
                                cx,
                            ),
                        ],
                        t,
                    ))
                    // Raw content's own find (⌘F), in the chapter being edited.
                    .when_some(
                        self.editor
                            .as_ref()
                            .filter(|_| self.mode == Mode::Source)
                            .map(|(ed, _)| ed.clone()),
                        |d, ed| {
                            d.child(icon_button(
                                "book-source-find",
                                Icon::Search,
                                crate::pane::keys(
                                    "Find in the chapter (⌘F)",
                                    "Find in the chapter (Ctrl+F)",
                                ),
                                true,
                                t,
                                move |_, window, cx| {
                                    ed.update(cx, |ed, cx| ed.toggle_find(window, cx))
                                },
                            ))
                        },
                    )
                    .child(div().min_w_0().truncate().child(self.name.clone()))
                    // Changes not saved: a dot after the name, as an Editor tab has.
                    .when(dirty, |d| {
                        d.child(
                            div()
                                .id("book-changed")
                                .flex_none()
                                .size(px(8.))
                                .rounded_full()
                                .bg(t.text)
                                .tooltip(|_, cx| {
                                    crate::widgets::Tip::view("Changes not saved".into(), cx)
                                }),
                        )
                    })
                    .child(div().flex_1())
                    .when(!self.chapters.is_empty(), |d| {
                        d.child(
                            div()
                                .relative()
                                .min_w_0()
                                .child(
                                    div()
                                        .id("book-chapter-choose")
                                        .min_w_0()
                                        .overflow_hidden()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .h(px(crate::theme::size::CTL_SM))
                                        .px_2()
                                        .rounded(crate::theme::size::r8())
                                        .text_xs()
                                        .text_color(t.muted)
                                        .when(self.chapter_menu.is_some(), |d| d.bg(t.hover_strong))
                                        .hover(|s| s.bg(t.hover_strong))
                                        .child(
                                            crate::widgets::sized_icon(Icon::Down, 10., t.muted)
                                                .flex_none(),
                                        )
                                        .child(div().min_w_0().truncate().child({
                                            let n = self.chapters.len();
                                            match self.chapters.get(self.at) {
                                                Some(c) if !c.label.is_empty() => {
                                                    format!("{}/{n}: {}", self.at + 1, c.label)
                                                }
                                                _ => format!("{}/{n}", self.at + 1),
                                            }
                                        }))
                                        .tooltip({
                                            // The whole name, which the button may cut short.
                                            let tip: gpui::SharedString = match self
                                                .chapters
                                                .get(self.at)
                                                .filter(|c| !c.label.is_empty())
                                            {
                                                Some(c) => {
                                                    format!("Go to a chapter: {}", c.label).into()
                                                }
                                                None => "Go to a chapter".into(),
                                            };
                                            move |_, cx| crate::widgets::Tip::view(tip.clone(), cx)
                                        })
                                        .on_click(cx.listener(
                                            |this, ev: &gpui::ClickEvent, _, cx| {
                                                this.chapter_menu = match this.chapter_menu {
                                                    Some(_) => None,
                                                    None => Some(crate::widgets::under(
                                                        &this.chapter_spot,
                                                        ev.position(),
                                                    )),
                                                };
                                                cx.notify();
                                            },
                                        )),
                                )
                                .child(crate::widgets::track(&self.chapter_spot)),
                        )
                    })
                    .child(crate::widgets::prev_next_stacked(
                        "book-chapters",
                        (Icon::Up, Icon::Down),
                        ("Previous chapter", "Next chapter"),
                        (self.at > 0, self.at + 1 < self.chapters.len()),
                        t,
                        cx.listener(|this, _, _, cx| this.go(-1, cx)),
                        cx.listener(|this, _, _, cx| this.go(1, cx)),
                    ))
                    .when(reading && zoom_shown, |d| {
                        let reset = cx.listener(|this, _, _, cx| this.text_size(0., cx));
                        d.child(crate::widgets::zoom_control(
                            "book-size",
                            format!("{}%", (self.text_px / 15. * 100.).round()),
                            ("Smaller text (⌘-)", "Bigger text (⌘=)"),
                            (self.text_px > TEXT_PX.0, self.text_px < TEXT_PX.1),
                            t,
                            cx.listener(|this, _, _, cx| this.text_size(-1., cx)),
                            cx.listener(|this, _, _, cx| this.text_size(1., cx)),
                            |d| {
                                d.tooltip(|_, cx| {
                                    crate::widgets::Tip::view("Back to 100%".into(), cx)
                                })
                                .on_click(reset)
                            },
                        ))
                    })
                    .child(button_group(
                        "book-modes",
                        vec![
                            tab(Icon::Code, "Raw content", Mode::Source, cx),
                            tab(Icon::Info, "Info and check", Mode::Info, cx),
                        ],
                        t,
                    ))
                    .child(
                        div()
                            .relative()
                            .child(crate::widgets::split_button(
                                "book-save",
                                Icon::Save,
                                "Save the book (⌘S)",
                                dirty,
                                "More ways to save",
                                t,
                                cx.listener(|this, _, _, cx| this.save(cx)),
                                cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                                    this.save_menu = match this.save_menu {
                                        Some(_) => None,
                                        None => Some(crate::widgets::under(
                                            &this.save_spot,
                                            ev.position(),
                                        )),
                                    };
                                    cx.notify();
                                }),
                            ))
                            .child(crate::widgets::track(&self.save_spot)),
                    )
                    .child(icon_button(
                        "book-close",
                        Icon::Close,
                        "Close the book",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.close(cx)),
                    )),
            )
            .when(self.leaving, |d| {
                d.child(
                    div()
                        .mx_3()
                        .my_2()
                        .px_3()
                        .py_2()
                        .rounded(crate::theme::size::r8())
                        .bg(t.hover)
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .child("This book has changes that aren't saved."),
                        )
                        .child(word_button(
                            "book-keep",
                            None,
                            "Keep editing",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.leaving = false;
                                cx.notify();
                            }),
                        ))
                        .child(crate::widgets::danger_word_button(
                            "book-discard",
                            None,
                            "Close without saving",
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.leaving = false;
                                cx.emit(BookEvent::Close);
                            }),
                        ))
                        .child(word_button(
                            "book-save-close",
                            Some(Icon::Save),
                            "Save and close",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.save_and_close(cx)),
                        )),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .on_drag_move(crate::split::follow(CHAPTERS))
                    .on_drop(crate::split::done)
                    .when(self.side, |d| {
                        d.child(crate::split::column(
                            &CHAPTERS,
                            260.,
                            self.pane_view(window, cx),
                            cx,
                        ))
                    })
                    .child(div().flex_1().min_w_0().h_full().child(body)),
            )
            .children(self.save_menu_view(t, cx))
            .children(self.chapter_menu_view(t, cx))
            .children(self.page_menu_view(t, cx))
    }
}

/// A book's side panel (chapters, contents, find), down the left of its page.
const CHAPTERS: crate::split::Part = crate::split::Part {
    key: "book-chapters",
    from: crate::split::From::Left,
    min: 200.,
    rest: 300.,
};
