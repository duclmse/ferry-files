//! The Pages panel: the pages as thumbnails, picked to turn, delete, move (dragged, or a step at a
//! time) and take into a PDF of their own. The changes are to a draft, which can be undone, till
//! they're saved into the PDF (`ferry_core::preview::pdf_pages`); the reader shows the pages as
//! saved. Pages and contents aren't edited at once, as each saves the PDF as it was read.

use super::draw::to_image;
use super::*;
use crate::scrollbar::Scrollbars;
use crate::theme::{Theme, size};
use crate::widgets::{danger_icon_button, danger_word_button, word_button};
use ferry_core::device::basename;
use ferry_core::preview::pdf_pages::{self, Pick};
use ferry_core::preview::pdf_write::Watch;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// How many changes can be undone.
const UNDO_MAX: usize = 50;
/// A thumbnail's row, and the most its picture takes of it.
const ROW_H: f32 = 132.0;
const THUMB: [f32; 2] = [100.0, 100.0];
/// Thumbnails kept, some 200 KB each.
const THUMBS_MAX: usize = 100;

/// A page as drawn in the panel: which (from 0), and its turns.
type Thumb = (usize, u8);

#[derive(Default)]
pub(super) struct Pages {
    draft: Option<Draft>,
    /// The pages picked, by where they are now.
    pub picked: BTreeSet<usize>,
    /// Where a shift-click picks from.
    anchor: Option<usize>,
    /// The keys (Delete, ⌘A) are for the thumbnails, not the reader: one was clicked last.
    pub keys: bool,
    /// Where the pages dragged would go: before the one now there.
    over: Option<usize>,
    scroll: gpui::UniformListScrollHandle,
    /// None for one that couldn't be drawn.
    thumbs: HashMap<Thumb, Option<Arc<RenderImage>>>,
    /// Those in view not drawn yet, and the one being drawn.
    wanted: Vec<Thumb>,
    drawing: Option<Thumb>,
    working: Option<Working>,
    /// What was made.
    pub said: Option<String>,
}

struct Draft {
    picks: Vec<Pick>,
    /// The PDF's version, once it's known its pages can be changed.
    version: Option<String>,
    /// The pages before each change, and those picked.
    undo: Vec<(Vec<Pick>, BTreeSet<usize>)>,
}

struct Working {
    what: &'static str,
    saving: bool,
    percent: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

/// Pages being dragged: those picked with the one at `at`, or it alone.
#[derive(Clone)]
struct PageDrag {
    view: gpui::EntityId,
    at: usize,
    n: usize,
}

impl Render for PageDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match self.n {
            1 => format!("Page {}", self.at + 1),
            n => format!("{n} pages"),
        };
        drag_label(label, theme(cx))
    }
}

/// What's beside the pointer while something in a panel is dragged.
pub(super) fn drag_label(label: impl Into<SharedString>, t: Theme) -> gpui::Div {
    div()
        .max_w(px(240.))
        .px_2()
        .py_0p5()
        .rounded(size::r6())
        .bg(t.accent)
        .text_color(t.on_accent)
        .text_xs()
        .truncate()
        .child(label.into())
}

/// The page at `k` of a PDF not changed.
fn as_is(k: usize) -> Pick {
    Pick {
        file: 0,
        page: k,
        turn: 0,
    }
}

impl Pages {
    fn changed(&self, count: usize) -> bool {
        (self.draft.as_ref()).is_some_and(|d| {
            d.picks.len() != count || (d.picks.iter().enumerate()).any(|(k, p)| *p != as_is(k))
        })
    }

    pub fn saving(&self) -> bool {
        self.working.as_ref().is_some_and(|w| w.saving)
    }

    pub fn take_images(&mut self) -> impl Iterator<Item = Arc<RenderImage>> + use<> {
        self.wanted.clear();
        std::mem::take(&mut self.thumbs).into_values().flatten()
    }

    /// Forgets the changes, and what was picked among them.
    pub fn forget(&mut self) {
        self.draft = None;
        self.picked.clear();
        self.anchor = None;
    }
}

impl PdfView {
    /// How many pages there are with the changes made.
    pub(super) fn pages_count(&self) -> usize {
        (self.thumbs.draft.as_ref()).map_or(self.sizes.len(), |d| d.picks.len())
    }

    pub(super) fn pick_at(&self, k: usize) -> Option<Pick> {
        match &self.thumbs.draft {
            Some(d) => d.picks.get(k).copied(),
            None => (k < self.sizes.len()).then(|| as_is(k)),
        }
    }

    /// Whether the pages have changes not saved, or being saved.
    pub(super) fn pages_unsaved(&self) -> bool {
        self.thumbs.saving() || self.thumbs.changed(self.sizes.len())
    }

    /// Whether the thumbnails have the keys.
    pub(super) fn pages_keys(&self) -> bool {
        self.outline_on && self.side == Side::Pages && self.thumbs.keys
    }

    pub(super) fn pick_all_pages(&mut self, cx: &mut Context<Self>) {
        self.thumbs.picked = (0..self.pages_count()).collect();
        cx.notify();
    }

    /// Makes a change to the pages and to which are picked; `change` says whether it did.
    fn change_pages(
        &mut self,
        change: impl FnOnce(&mut Vec<Pick>, &mut BTreeSet<usize>) -> bool,
        cx: &mut Context<Self>,
    ) {
        if self.editable.is_none() || self.thumbs.working.is_some() {
            return;
        }
        if self.contents_unsaved() {
            self.error = Some("Save or discard the changes to the contents first.".into());
            return cx.notify();
        }
        let was: Vec<Pick> = (0..self.pages_count())
            .filter_map(|k| self.pick_at(k))
            .collect();
        let picked = self.thumbs.picked.clone();
        let mut picks = was.clone();
        if !change(&mut picks, &mut self.thumbs.picked) {
            return;
        }
        self.edit = Default::default();
        self.error = None;
        self.thumbs.said = None;
        self.thumbs.anchor = self.thumbs.picked.first().copied();
        if self.thumbs.draft.is_none() {
            self.thumbs.draft = Some(Draft {
                picks: vec![],
                version: None,
                undo: vec![],
            });
            self.check_pages(cx);
        }
        if let Some(d) = &mut self.thumbs.draft {
            if d.undo.len() >= UNDO_MAX {
                d.undo.remove(0);
            }
            d.undo.push((was, picked));
            d.picks = picks;
        }
        if let Some(k) = self.thumbs.anchor {
            self.thumbs
                .scroll
                .scroll_to_item(k, gpui::ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// Finds out whether the PDF's pages can be changed: not when it's encrypted or signed.
    fn check_pages(&mut self, cx: &mut Context<Self>) {
        let Some((_, dev, entry)) = self.edited_file() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    let version = pdf_pages::open(&dev, &entry.path)?;
                    same_file(&dev, &entry)?;
                    Ok(version)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok(v) => {
                        if let Some(d) = &mut this.thumbs.draft {
                            d.version = Some(v);
                        }
                    }
                    Err(e) => {
                        this.error = Some(e);
                        this.drop_pages(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn turn_pages(&mut self, by: u8, cx: &mut Context<Self>) {
        self.change_pages(
            |picks, picked| {
                for &k in picked.iter() {
                    if let Some(p) = picks.get_mut(k) {
                        p.turn = (p.turn + by) % 4;
                    }
                }
                !picked.is_empty()
            },
            cx,
        );
    }

    /// Deletes the pages picked; not all there are, as a PDF has at least one.
    pub(super) fn delete_pages(&mut self, cx: &mut Context<Self>) {
        self.change_pages(
            |picks, picked| {
                let Some(first) = picked
                    .first()
                    .copied()
                    .filter(|_| picked.len() < picks.len())
                else {
                    return false;
                };
                let mut k = 0;
                picks.retain(|_| {
                    k += 1;
                    !picked.contains(&(k - 1))
                });
                *picked = [first.min(picks.len() - 1)].into();
                true
            },
            cx,
        );
    }

    /// Moves the pages at `which` together before the one now at `to`.
    pub(super) fn put_pages(&mut self, which: BTreeSet<usize>, to: usize, cx: &mut Context<Self>) {
        self.change_pages(
            |picks, picked| match pdf_pages::put(picks, &which, to) {
                Some(now) => {
                    *picked = now;
                    true
                }
                None => false,
            },
            cx,
        );
    }

    /// Moves the pages picked a step up or down.
    fn step_pages(&mut self, down: bool, cx: &mut Context<Self>) {
        let which = self.thumbs.picked.clone();
        if let (Some(first), Some(last)) = (which.first().copied(), which.last().copied()) {
            let to = match down {
                true => last + 2,
                false => first.saturating_sub(1),
            };
            self.put_pages(which, to, cx);
        }
    }

    /// Whether there was a change to undo.
    pub(super) fn undo_pages(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = &mut self.thumbs.draft else {
            return false;
        };
        if self.thumbs.working.is_none()
            && let Some((picks, picked)) = d.undo.pop()
        {
            d.picks = picks;
            self.thumbs.anchor = picked.first().copied();
            self.thumbs.picked = picked;
            cx.notify();
        }
        true
    }

    /// Runs `job` off the UI thread, saying `what` and how far it is, with Stop.
    fn run_pages<T: Send + 'static>(
        &mut self,
        what: &'static str,
        saving: bool,
        job: impl FnOnce(Watch) -> T + Send + 'static,
        after: impl FnOnce(&mut Self, T, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (percent, stop) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        self.thumbs.working = Some(Working {
            what,
            saving,
            percent: percent.clone(),
            stop: stop.clone(),
        });
        self.thumbs.said = None;
        self.error = None;
        cx.notify();
        let stopped = stop.clone();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let far = |f: f64| percent.store((f * 100.0) as usize, Ordering::Relaxed);
                    job(Watch {
                        stop: &stop,
                        far: &far,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.thumbs.working = None;
                after(this, done, stopped.load(Ordering::Relaxed), cx);
                cx.notify();
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                let on = this.update(cx, |this, cx| {
                    cx.notify();
                    this.thumbs.working.is_some()
                });
                if !matches!(on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Writes the pages into the PDF, and shows it as it is then.
    pub(super) fn save_pages(&mut self, cx: &mut Context<Self>) {
        if self.thumbs.working.is_some() || !self.pages_unsaved() {
            return;
        }
        let (Some((_, dev, entry)), Some(d)) = (self.edited_file(), &self.thumbs.draft) else {
            return;
        };
        let Some(version) = d.version.clone() else {
            return;
        };
        let (picks, src) = (d.picks.clone(), self.src.clone());
        let kept = picks.clone();
        self.run_pages(
            "Saving",
            true,
            move |watch| {
                let saved = pdf_pages::save(&dev, &entry.path, &picks, &version, watch)?;
                let entry = match saved.entry {
                    Some(e) => e,
                    None => (dev.stat(&entry.path).ok().flatten())
                        .ok_or("Saved, but it couldn't be read again.")?,
                };
                let mut src = src;
                src.key.size = entry.size;
                src.key.mtime = entry.mtime;
                let read = src.doc().map(|doc| {
                    let outline = pdf::outline(&doc).map(|o| o.headings).unwrap_or_default();
                    (pdfium::sizes(&doc), outline)
                });
                Ok((src, entry, read))
            },
            move |this, done: Result<_, String>, stopped, cx| {
                let (src, entry, read) = match done {
                    Ok(done) => done,
                    Err(_) if stopped => {
                        this.thumbs.said = Some("Stopped: nothing was saved.".into());
                        return;
                    }
                    Err(e) => {
                        this.error = Some(e);
                        return;
                    }
                };
                match read {
                    Ok((sizes, outline)) => this.reopened(src, sizes, outline, &kept, cx),
                    Err(e) => {
                        this.error = Some(format!("Saved, but it couldn't be read again: {e}"))
                    }
                }
                this.thumbs.forget();
                if let Some(e) = &mut this.editable {
                    e.entry = entry;
                }
                cx.emit(PdfEvent::Saved);
            },
            cx,
        );
    }

    /// Shows the PDF as saved, its pages those `picks` were: at the page in view before, or the
    /// next one still there.
    fn reopened(
        &mut self,
        src: Source,
        sizes: Vec<[f32; 2]>,
        outline: Vec<pdf::Heading>,
        picks: &[Pick],
        cx: &mut Context<Self>,
    ) {
        if let Some(a) = &mut self.anchor {
            let at = |p: usize| picks.iter().position(|k| k.page == p);
            a.page = (a.page..self.sizes.len())
                .find_map(at)
                .or_else(|| (0..a.page).rev().find_map(at))
                .unwrap_or(0)
                .min(sizes.len().saturating_sub(1));
            self.fit_ref = a.page;
        }
        self.src = src;
        self.list.reset(sizes.len());
        self.sizes = sizes;
        self.outline = outline;
        self.widest.set(None);
        self.laid = None;
        self.saved = None;
        self.baseline = false;
        self.sel = None;
        self.all = false;
        self.texts.clear();
        self.reading.clear();
        self.links.clear();
        self.links_asked.clear();
        self.hover = None;
        self.clear_found();
        self.query = None;
        self.info = None;
        self.redraw();
        cx.notify();
    }

    /// Saves the pages picked, as they're turned here, as a PDF of their own beside this one.
    pub(super) fn extract_pages(&mut self, cx: &mut Context<Self>) {
        let Some((_, dev, entry)) = self.edited_file() else {
            return;
        };
        let picks: Vec<Pick> = (self.thumbs.picked.iter())
            .filter_map(|k| self.pick_at(*k))
            .collect();
        if picks.is_empty() || self.thumbs.working.is_some() {
            return;
        }
        self.run_pages(
            "Extracting",
            false,
            move |watch| {
                same_file(&dev, &entry)?;
                pdf_pages::extract(&dev, &entry.path, &picks, watch)
            },
            |this, made: Result<String, String>, stopped, cx| match made {
                Ok(path) => {
                    this.thumbs.said = Some(format!("Made {}.", basename(&path)));
                    cx.emit(PdfEvent::Made);
                }
                Err(_) if stopped => {
                    this.thumbs.said = Some("Stopped: nothing was made.".into());
                }
                Err(e) => this.error = Some(e),
            },
            cx,
        );
    }

    /// Asks before the changes go.
    pub(super) fn end_pages(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            "Discard the changes to the pages?",
            "The PDF keeps the pages it had when last saved.",
            "Discard",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.error = None;
                    this.drop_pages(cx)
                });
            },
        )
        .icon(Icon::Trash)
        .danger()
        .show(cx);
    }

    fn drop_pages(&mut self, cx: &mut Context<Self>) {
        if self.thumbs.saving() {
            return;
        }
        self.thumbs.forget();
        cx.emit(PdfEvent::Dropped);
        cx.notify();
    }

    /// Draws the thumbnails wanted, one at a time: the reader's own pages come first.
    fn draw_thumbs(&mut self, cx: &mut Context<Self>) {
        if self.thumbs.drawing.is_some() || self.thumbs.wanted.is_empty() {
            return;
        }
        let at = self.thumbs.wanted.remove(0);
        self.thumbs.drawing = Some(at);
        let (src, night, redraws) = (self.src.clone(), self.night, self.redraws);
        let (page, turn) = at;
        // Twice as sharp as its place, for screens with two pixels a point.
        let [w, h] = self.sizes.get(page).copied().unwrap_or([1.0, 1.0]);
        let across = (w * fitting(w, h, turn) * 2.0).round().max(8.0) as u32;
        cx.spawn(async move |this, cx| {
            let drawn = cx
                .background_executor()
                .spawn(async move {
                    to_image(
                        pdfium::render(&*src.doc()?, page, across, None)?,
                        turn,
                        night,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.thumbs.drawing = None;
                if this.redraws == redraws {
                    if let Some(Some(old)) = this.thumbs.thumbs.insert(at, drawn.ok()) {
                        this.doomed.push(old);
                    }
                } else if let Ok(img) = drawn {
                    this.doomed.push(img);
                }
                this.draw_thumbs(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks for the thumbnails of the rows in view, and lets go of others when there are many.
    fn want_thumbs(&mut self, rows: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let seen: Vec<Thumb> = rows
            .filter_map(|k| self.pick_at(k))
            .map(|p| (p.page, p.turn))
            .collect();
        if self.thumbs.thumbs.len() > THUMBS_MAX {
            let far: Vec<Thumb> = (self.thumbs.thumbs.keys())
                .filter(|k| !seen.contains(k))
                .copied()
                .collect();
            for k in far {
                self.doomed.extend(self.thumbs.thumbs.remove(&k).flatten());
            }
        }
        self.thumbs.wanted = seen
            .into_iter()
            .filter(|k| !self.thumbs.thumbs.contains_key(k) && self.thumbs.drawing != Some(*k))
            .collect();
        self.draw_thumbs(cx);
    }

    /// The Pages panel.
    pub(super) fn pages_panel(
        &self,
        col: gpui::Stateful<gpui::Div>,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        col.when(self.editable.is_some(), |c| c.child(self.pages_bar(t, cx)))
            .child(
                uniform_list(
                    "pdf-thumbs",
                    self.pages_count(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        this.want_thumbs(range.clone(), cx);
                        range
                            .filter_map(|k| this.thumb_row(k, t, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.thumbs.scroll)
                .flex_1()
                .min_h_0()
                .scrollbars(),
            )
    }

    fn pages_bar(&self, t: Theme, cx: &mut Context<Self>) -> gpui::Div {
        let p = &self.thumbs;
        let n = self.pages_count();
        let free = p.working.is_none();
        let some = free && !p.picked.is_empty();
        let mac = crate::pane::keys;
        let row = || {
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .px_1()
                .pb_1()
        };
        let note = |s: String| {
            div()
                .min_w_0()
                .px_1()
                .text_xs()
                .text_color(t.muted)
                .child(s)
        };
        let undo = p.draft.as_ref().is_some_and(|d| !d.undo.is_empty());
        let foot = if let Some(w) = &p.working {
            let stop = w.stop.clone();
            let percent = w.percent.load(Ordering::Relaxed);
            Some(
                row()
                    .child(note(format!("{}… {percent}%", w.what)))
                    .child(icon_button(
                        "pdf-pages-stop",
                        Icon::Stop,
                        "Stop",
                        true,
                        t,
                        move |_, _, _| stop.store(true, Ordering::Relaxed),
                    )),
            )
        } else if self.pages_unsaved() {
            let ready = p.draft.as_ref().is_some_and(|d| d.version.is_some());
            Some(if ready {
                row()
                    .gap_1()
                    .child(word_button(
                        "pdf-pages-save",
                        Some(Icon::Save),
                        "Save",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.save_pages(cx)),
                    ))
                    .child(danger_word_button(
                        "pdf-pages-discard",
                        None,
                        "Discard",
                        t,
                        cx.listener(|this, _, _, cx| this.end_pages(cx)),
                    ))
                    .child(note("Shown in the reader once saved.".into()))
            } else {
                row().child(note("Reading…".into()))
            })
        } else {
            p.said.clone().map(|s| row().child(note(s)))
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(t.line)
            .child(
                row()
                    .child(icon_button(
                        "pdf-pages-left",
                        Icon::TurnLeft,
                        "Turn the pages picked left",
                        some,
                        t,
                        cx.listener(|this, _, _, cx| this.turn_pages(3, cx)),
                    ))
                    .child(icon_button(
                        "pdf-pages-right",
                        Icon::TurnRight,
                        "Turn the pages picked right",
                        some,
                        t,
                        cx.listener(|this, _, _, cx| this.turn_pages(1, cx)),
                    ))
                    .child(icon_button(
                        "pdf-pages-up",
                        Icon::ArrowUp,
                        "Move up (or drag)",
                        some && p.picked.first() > Some(&0),
                        t,
                        cx.listener(|this, _, _, cx| this.step_pages(false, cx)),
                    ))
                    .child(icon_button(
                        "pdf-pages-down",
                        Icon::ArrowDown,
                        "Move down (or drag)",
                        some && p.picked.last().is_some_and(|k| k + 1 < n),
                        t,
                        cx.listener(|this, _, _, cx| this.step_pages(true, cx)),
                    ))
                    .child(icon_button(
                        "pdf-pages-extract",
                        Icon::FilePlus,
                        "Extract the pages picked to a new PDF beside this one",
                        some,
                        t,
                        cx.listener(|this, _, _, cx| this.extract_pages(cx)),
                    ))
                    .child(danger_icon_button(
                        "pdf-pages-delete",
                        Icon::Trash,
                        if p.picked.len() < n {
                            "Delete the pages picked"
                        } else {
                            "A PDF needs at least one page"
                        },
                        some && p.picked.len() < n,
                        t,
                        cx.listener(|this, _, _, cx| this.delete_pages(cx)),
                    ))
                    .child(icon_button(
                        "pdf-pages-undo",
                        Icon::Restore,
                        mac("Undo (⌘Z)", "Undo (Ctrl+Z)"),
                        free && undo,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.undo_pages(cx);
                        }),
                    )),
            )
            .children(foot)
    }

    /// Picks the page at `k` as a click with those keys down does, and goes to it.
    pub(super) fn click_thumb(&mut self, k: usize, m: gpui::Modifiers, cx: &mut Context<Self>) {
        let p = &mut self.thumbs;
        p.keys = true;
        if m.shift {
            let from = p.anchor.unwrap_or(k);
            p.picked = (from.min(k)..=from.max(k)).collect();
        } else if m.secondary(cx) {
            if !p.picked.remove(&k) {
                p.picked.insert(k);
            }
            p.anchor = Some(k);
        } else {
            p.picked = [k].into();
            p.anchor = Some(k);
            if let Some(at) = self.pick_at(k) {
                self.go_page(at.page + 1, cx);
            }
        }
        cx.notify();
    }

    fn thumb_row(&self, k: usize, t: Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let at = self.pick_at(k)?;
        let picked = self.thumbs.picked.contains(&k);
        let [w, h] = self.sizes.get(at.page).copied()?;
        let s = fitting(w, h, at.turn);
        let (w, h) = match at.turn % 2 {
            1 => (h * s, w * s),
            _ => (w * s, h * s),
        };
        let image = (self.thumbs.thumbs.get(&(at.page, at.turn)).cloned()).flatten();
        let last = k + 1 == self.pages_count();
        let over = self.thumbs.over.filter(|_| cx.has_active_drag());
        let line = || drop_line(0.0, t);
        let drag = PageDrag {
            view: cx.entity_id(),
            at: k,
            n: if picked { self.thumbs.picked.len() } else { 1 },
        };
        Some(
            div()
                .id(("pdf-thumb", k))
                .debug_selector(move || format!("thumb-{k}"))
                .relative()
                .w_full()
                .h(px(ROW_H))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_1()
                .text_xs()
                .text_color(if picked { t.text } else { t.muted })
                .map(|d| match picked {
                    true => d.bg(t.selected),
                    false => d.hover(|s| s.bg(t.hover)),
                })
                .child(
                    div()
                        .w(px(w))
                        .h(px(h))
                        .bg(if self.night {
                            gpui::black()
                        } else {
                            gpui::white()
                        })
                        .border_1()
                        .border_color(t.line)
                        .when_some(image, |d, i| {
                            d.child(img(i).size_full().object_fit(ObjectFit::Fill))
                        }),
                )
                .child((k + 1).to_string())
                .when(over == Some(k), |d| d.child(line().top_0()))
                .when(last && over == Some(k + 1), |d| d.child(line().bottom_0()))
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.click_thumb(k, ev.modifiers(), cx);
                }))
                .when(self.editable.is_some(), |d| {
                    d.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                        .on_drag_move(cx.listener(
                            move |this, e: &gpui::DragMoveEvent<PageDrag>, _, cx| {
                                if !e.bounds.contains(&e.event.position) {
                                    return;
                                }
                                let low = e.event.position.y > e.bounds.center().y;
                                let over = Some(k + low as usize);
                                if this.thumbs.over != over {
                                    this.thumbs.over = over;
                                    cx.notify();
                                }
                            },
                        ))
                        .on_drop(cx.listener(|this, d: &PageDrag, _, cx| {
                            cx.stop_propagation();
                            let to = this.thumbs.over.take();
                            if let Some(to) = to.filter(|_| d.view == cx.entity_id()) {
                                let which = match this.thumbs.picked.contains(&d.at) {
                                    true => this.thumbs.picked.clone(),
                                    false => [d.at].into(),
                                };
                                this.thumbs.keys = true;
                                this.put_pages(which, to, cx);
                            }
                            cx.notify();
                        }))
                })
                .into_any_element(),
        )
    }
}

/// Where what's dragged would go, `indent` from the left.
pub(super) fn drop_line(indent: f32, t: Theme) -> gpui::Div {
    div()
        .absolute()
        .left(px(indent))
        .right_0()
        .h(px(2.))
        .bg(t.accent)
}

/// Pixels a point for a page's thumbnail, turned as it is.
fn fitting(w: f32, h: f32, turn: u8) -> f32 {
    let (w, h) = if turn % 2 == 1 { (h, w) } else { (w, h) };
    (THUMB[0] / w.max(1.0)).min(THUMB[1] / h.max(1.0))
}

/// Refuses when the file isn't the one shown any more: pages are named by their numbers in it.
fn same_file(dev: &Device, shown: &ferry_core::device::Entry) -> Result<(), String> {
    match dev.stat(&shown.path).map_err(|e| e.to_string())? {
        Some(e) if (e.size, e.mtime) == (shown.size, shown.mtime) => Ok(()),
        Some(_) => Err("The PDF was changed elsewhere. Open it again.".into()),
        None => Err("This PDF isn't there any more.".into()),
    }
}
