//! Books (the Tauri app's `src/app/books.rs`, `reading.rs` and `src/epub/`): the Library panel,
//! every EPUB under the pane's folder with its title and authors, Check and Make smaller; and a
//! book opened in a pane, its chapters to read (as text: GPUI can't show a book's HTML), each
//! one's XHTML to edit, its info, Check, Find and replace in the whole book, and Save. The books
//! are ferry-core's (`books`); edits splice the original text, and Save backs up the old file.

use crate::editor::{Editor, EditorEvent};
use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button, toggle_button, word_button};
use ferry_core::books::batch::Info;
use ferry_core::books::epub::{
    media_guess, Book, ChapterRef, ContentsRow, Issue, Meta, Query, Stats, TocEntry,
};
use ferry_core::books::library as lib;
use ferry_core::device::{Device, Entry};
use ferry_core::find::FindOpts;
use gpui::{
    div, prelude::*, px, uniform_list, App, Context, Entity, EventEmitter, SharedString,
    Subscription, Window,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

mod contents;
mod library;
pub use library::{LibraryEvent, LibraryView};

pub enum BookEvent {
    Close,
    /// Saved: the folder it's in changed.
    Saved,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Read,
    Source,
    Contents,
    Info,
    Check,
    Find,
}

pub struct BookView {
    dev: Arc<Device>,
    key: String,
    path: String,
    name: String,
    book: Option<Rc<RefCell<Book>>>,
    error: Option<String>,
    chapters: Vec<ChapterRef>,
    at: usize,
    mode: Mode,
    /// The table of contents, the Contents row picked, and the field renaming it.
    toc: Vec<TocEntry>,
    row: Option<ContentsRow>,
    renaming: Option<(Entity<TextField>, Subscription)>,
    /// The chapter as text: (heading level, 0 for a paragraph; its words), and its pictures by
    /// path (`PICTURE` blocks).
    text: Vec<(u8, String)>,
    pictures: HashMap<String, Arc<gpui::Image>>,
    editor: Option<(Entity<Editor>, Subscription)>,
    meta: Vec<(&'static str, Entity<TextField>)>,
    /// Info's cover picture and the package's counts.
    cover: Option<Arc<gpui::Image>>,
    stats: Option<Stats>,
    issues: Option<Vec<Issue>>,
    find: Option<(Entity<TextField>, Entity<TextField>, Vec<Subscription>)>,
    hits: Vec<(String, String)>,
    find_opts: FindOpts,
    /// Replace keeps each match's case (Foo becomes Bar, FOO becomes BAR).
    keep_case: bool,
    note: Option<(String, bool)>,
    saving: bool,
    /// Asked to close with changes not saved: Save, Close without saving, or Keep editing.
    leaving: bool,
    /// Close once the save asked for has worked.
    close_after_save: bool,
}

impl EventEmitter<BookEvent> for BookView {}

impl BookView {
    pub fn new(dev: Arc<Device>, key: String, path: String, cx: &mut Context<Self>) -> Self {
        let (d, p) = (dev.clone(), path.clone());
        cx.spawn(async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move {
                    let (data, version) = d.read(&p).map_err(|e| e.to_string())?;
                    Book::open(&data, p.clone(), version).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match opened {
                    Ok(book) => {
                        this.chapters = book.chapters().unwrap_or_default();
                        this.book = Some(Rc::new(RefCell::new(book)));
                        this.show(0, cx);
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        BookView {
            dev,
            key,
            name: ferry_core::device::basename(&path).to_string(),
            path,
            book: None,
            error: None,
            chapters: vec![],
            at: 0,
            mode: Mode::Read,
            toc: vec![],
            row: None,
            renaming: None,
            text: vec![],
            pictures: HashMap::new(),
            editor: None,
            meta: vec![],
            cover: None,
            stats: None,
            issues: None,
            find: None,
            hits: vec![],
            find_opts: FindOpts::default(),
            keep_case: false,
            note: None,
            saving: false,
            leaving: false,
            close_after_save: false,
        }
    }

    /// Whether the book, or the chapter being edited, has changes not saved.
    pub fn dirty(&self, cx: &App) -> bool {
        self.book.as_ref().is_some_and(|b| b.borrow().dirty)
            || self
                .editor
                .as_ref()
                .is_some_and(|(ed, _)| ed.read(cx).is_dirty())
    }

    /// Puts the chapter being edited into the book, saves the book, and closes it once saved.
    fn save_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.as_ref().map(|e| e.0.clone()) {
            ed.update(cx, |ed, cx| {
                if ed.is_dirty() {
                    ed.keep(window, cx)
                }
            });
            if ed.read(cx).is_dirty() {
                // The chapter didn't go into the book (its note says why).
                self.leaving = false;
                cx.notify();
                return;
            }
        }
        self.leaving = false;
        if self.book.as_ref().is_some_and(|b| b.borrow().dirty) {
            self.close_after_save = true;
            self.save(cx);
        } else {
            cx.emit(BookEvent::Close);
        }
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
        let Some(ed) = self.editor.as_ref().map(|e| e.0.clone()) else {
            return true;
        };
        match ed.update(cx, |ed, cx| ed.commit(cx)) {
            Ok(()) => true,
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
                false
            }
        }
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
        self.at = i;
        let b = book.borrow();
        let (text, paths) = match b.body_inner(&ch.path) {
            Ok(html) => picture_paths(&ch.path, blocks(&html)),
            Err(e) => (vec![(0, e.to_string())], vec![]),
        };
        self.text = text;
        self.pictures = paths
            .into_iter()
            .filter_map(|p| {
                let i = picture_of(&p, b.file(&p)?.to_vec())?;
                Some((p, i))
            })
            .collect();
        drop(b);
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
        let (dev, key) = (self.dev.clone(), format!("{}!{}", self.key, ch.path));
        let path = ch.path.clone();
        let ed = cx.new(|cx| {
            let mut ed = Editor::new(dev, key, path.clone(), source, String::new(), cx);
            let b = book.clone();
            ed.save_to(move |text| {
                b.borrow_mut()
                    .set_source(&path, text)
                    .map_err(|e| e.to_string())
            });
            ed
        });
        let sub = cx.subscribe(&ed, |this, _, ev: &EditorEvent, cx| match ev {
            EditorEvent::Saved => {
                let at = this.at;
                this.mode = Mode::Read;
                this.show(at, cx);
                this.mode = Mode::Source;
                this.open_source(cx);
            }
            EditorEvent::Closed => {
                this.editor = None;
                this.mode = Mode::Read;
                cx.notify();
            }
        });
        self.editor = Some((ed, sub));
    }

    fn set_mode(&mut self, m: Mode, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            return;
        }
        if self.mode == Mode::Source && m != Mode::Source {
            // Shown as text again, with the edits.
            self.editor = None;
            let at = self.at;
            self.mode = m;
            self.show(at, cx);
        }
        self.mode = m;
        self.note = None;
        self.renaming = None;
        match m {
            Mode::Source => self.open_source(cx),
            Mode::Info => self.open_meta(cx),
            Mode::Check => {
                self.issues = self.book.as_ref().map(|b| b.borrow().check());
            }
            Mode::Find => self.open_find(cx),
            Mode::Contents => self.reload_contents(),
            Mode::Read => {}
        }
        cx.notify();
    }

    fn open_meta(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let m = book.borrow().meta().unwrap_or_default();
        let field = |text: &str, cx: &mut Context<Self>| {
            cx.new(|cx| TextField::new(text, text.len()..text.len(), cx))
        };
        self.meta = vec![
            ("Title", field(&m.title, cx)),
            ("Authors (comma between)", field(&m.creators.join(", "), cx)),
            ("Language", field(&m.language, cx)),
            ("Publisher", field(&m.publisher, cx)),
            ("Date", field(&m.date, cx)),
            (
                "Subjects (comma between)",
                field(&m.subjects.join(", "), cx),
            ),
            ("Description", field(&m.description, cx)),
        ];
        self.read_cover();
    }

    /// The cover picture and the counts, read from the book again.
    fn read_cover(&mut self) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let b = book.borrow();
        self.cover = b.cover_path().and_then(|p| {
            let f = crate::epub_peek::picture_format(media_guess(&p))?;
            Some(Arc::new(gpui::Image::from_bytes(f, b.file(&p)?.to_vec())))
        });
        self.stats = b.stats().ok();
    }

    /// Replace cover…: an image picked on the computer becomes the cover.
    fn pick_cover(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as the cover".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(files))) = picked.await else {
                return;
            };
            let Some(file) = files.into_iter().next() else {
                return;
            };
            let read = cx
                .background_executor()
                .spawn({
                    let file = file.clone();
                    async move { std::fs::read(&file) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(book) = this.book.clone() else {
                    return;
                };
                let ext = file
                    .extension()
                    .map(|x| x.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let done = match read {
                    Ok(data) => book
                        .borrow_mut()
                        .set_cover(data, &ext)
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(format!("Couldn't read {}: {e}", file.display())),
                };
                this.note = Some(match done {
                    Ok(()) => (
                        "Cover changed in the book. Save the book to write it.".into(),
                        false,
                    ),
                    Err(e) => (e, true),
                });
                this.read_cover();
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_meta(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let get = |i: usize| {
            self.meta
                .get(i)
                .map_or(String::new(), |f| f.1.read(cx).text().trim().to_string())
        };
        let list = |s: String| -> Vec<String> {
            s.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        };
        let old = book.borrow().meta().unwrap_or_default();
        let m = Meta {
            title: get(0),
            creators: list(get(1)),
            language: get(2),
            publisher: get(3),
            date: get(4),
            subjects: list(get(5)),
            description: get(6),
            ..old
        };
        let r = book.borrow_mut().set_meta(&m);
        self.note = Some(match r {
            Ok(()) => (
                "Changed in the book. Save the book to write it.".into(),
                false,
            ),
            Err(e) => (e.to_string(), true),
        });
        cx.notify();
    }

    fn open_find(&mut self, cx: &mut Context<Self>) {
        if self.find.is_some() {
            return;
        }
        let f = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Find in the whole book");
            f
        });
        let r = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Replace with");
            f
        });
        let subs = vec![cx.subscribe(&f, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Submit(_) | FieldEvent::Changed(_) = ev {
                this.search(cx)
            }
        })];
        self.find = Some((f, r, subs));
    }

    fn query(&self, cx: &Context<Self>) -> Option<(Query, String)> {
        let (f, r, _) = self.find.as_ref()?;
        let text = f.read(cx).text().to_string();
        if text.is_empty() {
            return None;
        }
        let with = r.read(cx).text().to_string();
        let q = Query {
            find: text,
            replace: with.clone(),
            match_case: self.find_opts.case,
            whole_word: self.find_opts.word,
            regex: self.find_opts.regex,
            preserve_case: self.keep_case,
        };
        Some((q, with))
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.hits.clear();
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            cx.notify();
            return;
        };
        match book.borrow().find(&q) {
            Ok(found) => {
                self.hits = found
                    .hits
                    .iter()
                    .flat_map(|h| {
                        let label = if h.label.is_empty() {
                            h.path.clone()
                        } else {
                            h.label.clone()
                        };
                        h.snippets.iter().map(move |s| {
                            (label.clone(), format!("{}{}{}", s.before, s.text, s.after))
                        })
                    })
                    .collect();
                self.note = Some((format!("{} found.", found.total), false));
            }
            Err(e) => self.note = Some((e.to_string(), true)),
        }
        cx.notify();
    }

    /// Flips one of the find options (case, whole word, regex; preserve case), then finds again.
    fn set_find_opt(&mut self, flip: fn(&mut FindOpts, &mut bool), cx: &mut Context<Self>) {
        flip(&mut self.find_opts, &mut self.keep_case);
        self.search(cx);
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        let (Some(book), Some((q, _))) = (self.book.clone(), self.query(cx)) else {
            return;
        };
        let r = book.borrow_mut().replace_all(&q);
        self.note = Some(match r {
            Ok(n) => (format!("Replaced {n}. Save the book to write it."), false),
            Err(e) => (e.to_string(), true),
        });
        let at = self.at;
        self.show(at, cx);
        self.search(cx);
    }

    /// Save a copy on the computer…: the book as it is now, edits and all, written where it's
    /// saved; the book itself isn't changed.
    fn save_copy(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        if !self.commit_chapter(cx) {
            return;
        }
        let bytes = match book.borrow().to_bytes() {
            Ok(b) => b,
            Err(e) => {
                self.note = Some((e.to_string(), true));
                cx.notify();
                return;
            }
        };
        let home = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let to = cx.prompt_for_new_path(&home, Some(&self.name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = to.await else {
                return;
            };
            let done = cx
                .background_executor()
                .spawn({
                    let dest = dest.clone();
                    async move { std::fs::write(&dest, bytes) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match done {
                    Ok(()) => (format!("Copy saved to {}.", dest.display()), false),
                    Err(e) => (format!("Couldn't write {}: {e}", dest.display()), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        if self.saving {
            return;
        }
        let (bytes, version) = {
            let b = book.borrow();
            (b.to_bytes(), b.version.clone())
        };
        let bytes = match bytes {
            Ok(b) => b,
            Err(e) => {
                self.note = Some((e.to_string(), true));
                cx.notify();
                return;
            }
        };
        self.saving = true;
        self.note = Some(("Saving…".into(), false));
        cx.notify();
        let (dev, path) = (self.dev.clone(), self.path.clone());
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { dev.write(&path, &bytes, Some(&version), false) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match done {
                    Ok(w) => {
                        if let Some(b) = &this.book {
                            let mut b = b.borrow_mut();
                            b.version = w.version;
                            b.dirty = false;
                        }
                        this.note = Some((
                            format!(
                                "Saved. The old one is backed up on {}.",
                                ferry_core::platform::COMPUTER
                            ),
                            false,
                        ));
                        cx.emit(BookEvent::Saved);
                        if this.close_after_save {
                            cx.emit(BookEvent::Close);
                        }
                    }
                    Err(e) => {
                        this.close_after_save = false;
                        this.note = Some((e.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn body(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let heading = |words: &'static str| {
            div()
                .pt_4()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(words)
        };
        match self.mode {
            Mode::Source => match &self.editor {
                Some((ed, _)) => div().size_full().child(ed.clone()).into_any_element(),
                None => div().p_4().child("No chapter.").into_any_element(),
            },
            Mode::Contents => self.contents_view(cx),
            Mode::Read => div()
                .id("book-text")
                .size_full()
                .overflow_y_scroll()
                .px_8()
                .py_4()
                .flex()
                .flex_col()
                .gap_3()
                .max_w(px(760.))
                .children(self.text.iter().map(|(h, words)| {
                    if *h == PICTURE {
                        return picture_block(self.pictures.get(words));
                    }
                    div()
                        .when(*h > 0, |d| {
                            d.font_weight(gpui::FontWeight::BOLD).text_size(px(match h {
                                1 => 22.,
                                2 => 19.,
                                _ => 16.,
                            }))
                        })
                        .child(words.clone())
                        .into_any_element()
                }))
                .into_any_element(),
            Mode::Info => div()
                .id("book-info")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .max_w(px(640.))
                .children(self.meta.iter().map(|(label, f)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().text_color(t.muted).child(*label))
                        .child(f.clone())
                }))
                .child(div().pt_2().child(word_button(
                    "meta-apply",
                    None,
                    "Change",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.apply_meta(cx)),
                )))
                .child(heading("Cover"))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_3()
                        .items_start()
                        .child(match self.cover.clone() {
                            Some(c) => gpui::img(c)
                                .w(px(120.))
                                .max_h(px(180.))
                                .object_fit(gpui::ObjectFit::Contain)
                                .into_any_element(),
                            None => div()
                                .w(px(120.))
                                .h(px(160.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .border_1()
                                .border_color(t.line_strong)
                                .text_xs()
                                .text_color(t.muted)
                                .child("No cover image")
                                .into_any_element(),
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(div().text_xs().text_color(t.muted).child(format!(
                                    "Pick an image on {} (JPEG, PNG, GIF, WebP or SVG).",
                                    ferry_core::platform::COMPUTER
                                )))
                                .child(div().child(word_button(
                                    "book-cover",
                                    None,
                                    if self.cover.is_some() {
                                        "Replace cover…"
                                    } else {
                                        "Add a cover…"
                                    },
                                    false,
                                    t,
                                    cx.listener(|this, _, _, cx| this.pick_cover(cx)),
                                ))),
                        ),
                )
                .child(heading("Package"))
                .children(self.stats.clone().map(|s| {
                    let row = |k: &'static str, v: String| {
                        div()
                            .flex()
                            .flex_row()
                            .gap_3()
                            .child(div().w(px(120.)).text_color(t.muted).child(k))
                            .child(div().flex_1().min_w_0().child(v))
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_sm()
                        .child(row(
                            "EPUB version",
                            if s.version.is_empty() {
                                "unknown".into()
                            } else {
                                s.version
                            },
                        ))
                        .child(row("Chapters", s.chapters.to_string()))
                        .child(row(
                            "Files",
                            format!("{} ({})", s.files, crate::folder::human_size(s.bytes)),
                        ))
                        .child(row("Images", s.images.to_string()))
                        .child(row("Stylesheets", s.styles.to_string()))
                        .child(row("Fonts", s.fonts.to_string()))
                        .child(row("Where", self.path.clone()))
                }))
                .into_any_element(),
            Mode::Check => div()
                .id("book-check")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .flex()
                .flex_col()
                .gap_1()
                .children(match &self.issues {
                    Some(v) if v.is_empty() => vec![div()
                        .text_color(t.ok)
                        .child("Nothing wrong found.")
                        .into_any_element()],
                    Some(v) => v
                        .iter()
                        .map(|i| {
                            div()
                                .text_color(if i.serious { t.danger } else { t.text })
                                .child(i.text.clone())
                                .into_any_element()
                        })
                        .collect(),
                    None => vec![],
                })
                .into_any_element(),
            Mode::Find => {
                let Some((f, r, _)) = &self.find else {
                    return div().into_any_element();
                };
                let o = self.find_opts;
                let opt = |id: &'static str,
                           glyph: &'static str,
                           label: &'static str,
                           on: bool,
                           flip: fn(&mut FindOpts, &mut bool)| {
                    toggle_button(
                        id,
                        glyph,
                        label,
                        on,
                        t,
                        cx.listener(move |this, _, _, cx| this.set_find_opt(flip, cx)),
                    )
                };
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .p_4()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .items_center()
                            .child(div().flex_1().flex().flex_col().child(f.clone()))
                            .child(opt("book-case", "Aa", "Match case", o.case, |o, _| {
                                o.case = !o.case
                            }))
                            .child(opt(
                                "book-word",
                                "ab",
                                "Match whole word",
                                o.word,
                                |o, _| o.word = !o.word,
                            ))
                            .child(opt(
                                "book-regex",
                                ".*",
                                "Use regular expression",
                                o.regex,
                                |o, _| o.regex = !o.regex,
                            ))
                            .child(div().flex_1().flex().flex_col().child(r.clone()))
                            .child(opt(
                                "book-keep",
                                "AB",
                                "Preserve case: Foo becomes Bar, FOO becomes BAR",
                                self.keep_case,
                                |_, k| *k = !*k,
                            ))
                            .child(word_button(
                                "book-replace",
                                None,
                                "Replace all",
                                false,
                                t,
                                cx.listener(|this, _, _, cx| this.replace_all(cx)),
                            )),
                    )
                    .child(
                        div()
                            .id("book-hits")
                            .flex_1()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(self.hits.iter().take(500).map(|(ch, s)| {
                                div()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(t.line)
                                    .child(div().text_xs().text_color(t.muted).child(ch.clone()))
                                    .child(div().truncate().child(s.clone()))
                            })),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for BookView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let tab = |m: Mode, words: &'static str, cx: &mut Context<Self>| {
            let on = self.mode == m;
            div()
                .id(words)
                .px_2()
                .h(px(24.))
                .flex()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(if on { t.accent } else { t.line_strong })
                .when(on, |d| d.bg(t.selected))
                .child(words)
                .on_click(cx.listener(move |this, _, _, cx| this.set_mode(m, cx)))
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
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::FileText, t.muted))
                    .child(div().truncate().child(format!(
                        "{}{}",
                        self.name,
                        if dirty { " (changed)" } else { "" }
                    )))
                    .child(div().flex_1())
                    .child(icon_button(
                        "book-prev",
                        Icon::Prev,
                        "Previous chapter",
                        self.at > 0,
                        t,
                        cx.listener(|this, _, _, cx| this.go(-1, cx)),
                    ))
                    .child(icon_button(
                        "book-next",
                        Icon::Next,
                        "Next chapter",
                        self.at + 1 < self.chapters.len(),
                        t,
                        cx.listener(|this, _, _, cx| this.go(1, cx)),
                    ))
                    .child(tab(Mode::Read, "Read", cx))
                    .child(tab(Mode::Source, "Edit the chapter", cx))
                    .child(tab(Mode::Contents, "Contents", cx))
                    .child(tab(Mode::Info, "Info", cx))
                    .child(tab(Mode::Find, "Find and replace", cx))
                    .child(tab(Mode::Check, "Check", cx))
                    .child(word_button(
                        "book-save",
                        Some(Icon::Save),
                        "Save the book",
                        dirty,
                        t,
                        cx.listener(|this, _, _, cx| this.save(cx)),
                    ))
                    .child(word_button(
                        "book-copy",
                        None,
                        format!("Save a copy on {}…", ferry_core::platform::COMPUTER),
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.save_copy(cx)),
                    ))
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
                        .child(word_button(
                            "book-discard",
                            None,
                            "Close without saving",
                            false,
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
                            cx.listener(|this, _, window, cx| this.save_and_close(window, cx)),
                        )),
                )
            })
            .when_some(self.note.clone(), |d, (w, bad)| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_color(if bad { t.danger } else { t.ok })
                        .child(w),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .id("book-chapters")
                            .w(px(240.))
                            .flex_none()
                            .h_full()
                            .overflow_y_scroll()
                            .border_r_1()
                            .border_color(t.line)
                            .children(self.chapters.iter().enumerate().map(|(i, c)| {
                                let on = i == self.at;
                                div()
                                    .id(("chapter", i))
                                    .pl(px(8. + 12. * c.depth.saturating_sub(1) as f32))
                                    .pr_2()
                                    .py_1()
                                    .truncate()
                                    .when(on, |d| d.bg(t.selected))
                                    .hover(|s| s.bg(t.hover))
                                    .child(if c.label.is_empty() {
                                        c.path.clone()
                                    } else {
                                        c.label.clone()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| this.show(i, cx)))
                            })),
                    )
                    .child(div().flex_1().min_w_0().h_full().child(body)),
            )
    }
}

/// The level `blocks` gives a picture; its words are the picture's address, as written.
pub const PICTURE: u8 = u8::MAX;

/// A chapter's body as text, block by block: (heading level, 0 for others; its words), and its
/// pictures (`PICTURE`). Other tags are dropped, the usual entities written out.
pub fn blocks(html: &str) -> Vec<(u8, String)> {
    const BLOCKS: &[&str] = &[
        "p",
        "div",
        "li",
        "br",
        "blockquote",
        "tr",
        "section",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "dt",
        "dd",
        "pre",
        "figcaption",
        "td",
        "th",
    ];
    let mut out: Vec<(u8, String)> = vec![];
    let mut cur = String::new();
    let mut level = 0u8;
    let mut rest = html;
    let flush = |cur: &mut String, level: u8, out: &mut Vec<(u8, String)>| {
        let words = cur.split_whitespace().collect::<Vec<_>>().join(" ");
        if !words.is_empty() {
            out.push((level, words));
        }
        cur.clear();
    };
    while let Some(i) = rest.find('<') {
        cur.push_str(&entities(&rest[..i]));
        let Some(j) = rest[i..].find('>') else {
            rest = "";
            break;
        };
        let tag = &rest[i + 1..i + j];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        if !closing && (name == "img" || name == "image") {
            flush(&mut cur, level, &mut out);
            if let Some(src) = attr(tag, &["src", "xlink:href", "href"]) {
                out.push((PICTURE, entities(src)));
            }
        } else if BLOCKS.contains(&name.as_str()) {
            flush(&mut cur, level, &mut out);
            level = match (closing, name.as_bytes()) {
                (false, [b'h', d]) if d.is_ascii_digit() => d - b'0',
                _ => 0,
            };
        }
        rest = &rest[i + j + 1..];
    }
    cur.push_str(&entities(rest));
    flush(&mut cur, level, &mut out);
    out
}

/// The value of the first of `names` the tag (what's between < and >) has.
fn attr<'a>(tag: &'a str, names: &[&str]) -> Option<&'a str> {
    for n in names {
        let mut from = 0;
        while let Some(k) = tag[from..].find(n) {
            let at = from + k;
            from = at + n.len();
            if !tag[..at].ends_with(char::is_whitespace) {
                continue;
            }
            let Some(rest) = tag[from..].trim_start().strip_prefix('=') else {
                continue;
            };
            let rest = rest.trim_start();
            if let Some(q) = rest.chars().next().filter(|q| *q == '"' || *q == '\'') {
                let v = &rest[1..];
                return v.find(q).map(|e| &v[..e]);
            }
        }
    }
    None
}

/// `blocks`' pictures in the chapter at `chapter`, with their addresses turned into paths in the
/// book (those outside it dropped); and those paths.
pub fn picture_paths(chapter: &str, blocks: Vec<(u8, String)>) -> (Vec<(u8, String)>, Vec<String>) {
    let mut paths = vec![];
    let blocks = blocks
        .into_iter()
        .filter_map(|(h, w)| {
            if h != PICTURE {
                return Some((h, w));
            }
            let p = ferry_core::books::epub::resolve(chapter, &w)?;
            paths.push(p.clone());
            Some((h, p))
        })
        .collect();
    (blocks, paths)
}

/// A picture of a chapter, read: as wide as the text at most.
pub fn picture_block(image: Option<&Arc<gpui::Image>>) -> gpui::AnyElement {
    match image {
        Some(i) => div()
            .flex()
            .justify_center()
            .child(gpui::img(i.clone()).max_w_full())
            .into_any_element(),
        None => div().into_any_element(),
    }
}

/// A picture's bytes, read as its type (by its name) says, if GPUI can show it.
pub fn picture_of(path: &str, bytes: Vec<u8>) -> Option<Arc<gpui::Image>> {
    let f = crate::epub_peek::picture_format(media_guess(path))?;
    Some(Arc::new(gpui::Image::from_bytes(f, bytes)))
}

fn entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find(';').filter(|j| *j <= 10) else {
            out.push('&');
            rest = after;
            continue;
        };
        let name = &after[..j];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16)
                .ok()
                .and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => out.push(c),
            None => out.push_str(&rest[i..i + j + 2]),
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_chapter_becomes_blocks_of_text() {
        let b = super::blocks(
            "<p>a</p><img alt=\"x\" src=\"../i/one.png\"/><svg><image width=\"2\" xlink:href='two.jpg'/></svg><p>b</p>",
        );
        let pic = super::PICTURE;
        assert_eq!(
            b,
            vec![
                (0, "a".into()),
                (pic, "../i/one.png".into()),
                (pic, "two.jpg".into()),
                (0, "b".into())
            ]
        );
        let (b, paths) = super::picture_paths("t/ch.xhtml", b);
        assert_eq!(
            paths,
            vec!["i/one.png".to_string(), "t/two.jpg".to_string()]
        );
        assert_eq!(b[1], (pic, "i/one.png".into()));
        let b = super::blocks(
            "<h1 class=\"t\">One &amp; only</h1>\n<p>First  <em>line</em>.</p><p>Second&#x2014;more&nbsp;x</p>",
        );
        assert_eq!(
            b,
            vec![
                (1, "One & only".to_string()),
                (0, "First line.".to_string()),
                // A no-break space is a space between words like the others.
                (0, "Second\u{2014}more x".to_string())
            ]
        );
    }
}
