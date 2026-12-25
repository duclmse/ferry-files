//! Editing the contents list (the PDF's outline, or bookmarks) in the Contents panel: headings
//! added, named, moved with those under them, sent to another page and deleted, then saved into
//! the PDF (`ferry_core::preview::pdf_outline`). Each change can be undone till it's saved, so
//! deleting doesn't ask first; leaving with changes does.

use super::*;
use crate::scrollbar::Scrollbars;
use crate::theme::Theme;
use crate::widgets::{danger_icon_button, danger_word_button, word_button};
use ferry_core::device::Entry;
use ferry_core::preview::pdf_outline::{self, Item, Move};

/// How many changes can be undone. Those before them are kept as made.
const UNDO_MAX: usize = 50;

/// What a heading added is called until it's named.
const NEW: &str = "New heading";

/// How much further in each level is, and the first.
const INDENT: f32 = 12.0;
const FIRST: f32 = 8.0;

/// A heading being dragged, by its place in the list.
#[derive(Clone)]
struct HeadingDrag {
    view: gpui::EntityId,
    at: usize,
    title: SharedString,
}

impl Render for HeadingDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        super::pages::drag_label(self.title.clone(), theme(cx))
    }
}

/// The file whose contents can be edited here: one read from its own place, and not from an
/// archive or a device that is only read.
pub(super) struct Editable {
    pub key: String,
    pub dev: Arc<Device>,
    pub entry: Entry,
}

#[derive(Default)]
pub(super) enum Edit {
    #[default]
    Off,
    /// The PDF's own list is being read.
    Opening,
    On(Box<Draft>),
}

/// The list being edited.
pub(super) struct Draft {
    pub items: Vec<Item>,
    /// The PDF's version it was read from: saving checks it's still that.
    version: String,
    /// The heading picked.
    pub at: Option<usize>,
    /// The list before each change since it was saved, and what was picked.
    undo: Vec<(Vec<Item>, Option<usize>)>,
    /// The picked heading's name being typed, and whether it was just added.
    naming: Option<Naming>,
    pub saving: bool,
}

struct Naming {
    field: Entity<TextField>,
    added: bool,
    _sub: Subscription,
}

impl Draft {
    fn new(items: Vec<Item>, version: String) -> Self {
        Draft {
            items,
            version,
            at: None,
            undo: vec![],
            naming: None,
            saving: false,
        }
    }

    /// Keeps the list as it is, to go back to.
    fn keep(&mut self) {
        if self.undo.len() >= UNDO_MAX {
            self.undo.remove(0);
        }
        self.undo.push((self.items.clone(), self.at));
    }

    /// Names the picked heading `name`; an empty one is left as it was, or taken out again when
    /// it was just added.
    fn name(&mut self, name: &str, added: bool) {
        let name = name.trim();
        let Some(k) = self.at.filter(|k| *k < self.items.len()) else {
            return;
        };
        if name.is_empty() {
            if added {
                self.take_back();
            }
        } else if self.items[k].title != name {
            // Adding and naming a heading are undone as one.
            if !added {
                self.keep();
            }
            self.items[k].title = name.to_string();
        }
    }

    fn take_back(&mut self) {
        if let Some((items, at)) = self.undo.pop() {
            self.items = items;
            self.at = at;
        }
    }
}

fn indent(level: usize) -> f32 {
    FIRST + level.saturating_sub(1) as f32 * INDENT
}

/// The headings that go to a page here, as the panel and the bar's menu list them.
fn headings(items: &[Item]) -> Vec<pdf::Heading> {
    items
        .iter()
        .filter_map(|h| {
            Some(pdf::Heading {
                title: h.title.clone(),
                level: h.level,
                page: h.page?,
            })
        })
        .collect()
}

impl PdfView {
    /// Lets the contents be edited: `entry`, on `dev`, is the PDF shown.
    pub fn allow_edits(&mut self, key: String, dev: Arc<Device>, entry: Entry) {
        if dev.only_read() || ferry_core::inside::is_inside(&entry.path) {
            return;
        }
        self.editable = Some(Editable { key, dev, entry });
    }

    /// The file edited here, as last saved.
    pub fn edited_file(&self) -> Option<(String, Arc<Device>, Entry)> {
        let e = self.editable.as_ref()?;
        Some((e.key.clone(), e.dev.clone(), e.entry.clone()))
    }

    /// Whether this is the PDF at `path` on the device `key`, open to edits.
    pub fn is_file(&self, key: &str, path: &str) -> bool {
        (self.editable.as_ref()).is_some_and(|e| e.key == key && e.entry.path == path)
    }

    /// Whether the contents or the pages have changes not saved, or being saved.
    pub fn unsaved(&self) -> bool {
        self.contents_unsaved() || self.pages_unsaved()
    }

    pub(super) fn contents_unsaved(&self) -> bool {
        match &self.edit {
            Edit::On(d) => d.saving || !d.undo.is_empty() || d.naming.is_some(),
            _ => false,
        }
    }

    /// Reads the PDF's own list, to edit it.
    pub(super) fn start_edit(&mut self, cx: &mut Context<Self>) {
        let Some((_, dev, entry)) = self.edited_file() else {
            return;
        };
        if !matches!(self.edit, Edit::Off) {
            return;
        }
        if self.pages_unsaved() {
            self.error = Some("Save or discard the changes to the pages first.".into());
            return cx.notify();
        }
        self.thumbs.forget();
        self.edit = Edit::Opening;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { pdf_outline::open(&dev, &entry.path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // The pages were changed meanwhile.
                if !matches!(this.edit, Edit::Opening) {
                    return;
                }
                this.edit = match read {
                    Ok((items, version)) => Edit::On(Box::new(Draft::new(items, version))),
                    Err(e) => {
                        this.error = Some(e);
                        Edit::Off
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The list being edited, when it can be changed now (it's not being saved), with the name
    /// being typed taken in.
    fn draft(&mut self, cx: &mut Context<Self>) -> Option<&mut Draft> {
        self.end_naming(true, cx);
        cx.notify();
        match &mut self.edit {
            Edit::On(d) if !d.saving => Some(d),
            _ => None,
        }
    }

    /// Ends typing a heading's name, taking it in or (Escape) not.
    fn end_naming(&mut self, take: bool, cx: &mut Context<Self>) {
        let Edit::On(d) = &mut self.edit else {
            return;
        };
        let Some(n) = d.naming.take() else {
            return;
        };
        let name = if take {
            n.field.read(cx).text().to_string()
        } else {
            String::new()
        };
        d.name(&name, n.added);
        cx.notify();
    }

    /// Shows the picked heading's name in a field, to type another.
    fn start_naming(&mut self, added: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.draft(cx) else {
            return;
        };
        let Some(title) = d.at.and_then(|k| d.items.get(k)).map(|h| h.title.clone()) else {
            return;
        };
        let field = cx.new(|cx| {
            let mut f = TextField::new(&title, 0..title.len(), cx);
            f.set_hint("Heading");
            f.set_in_row();
            f
        });
        window.focus(&field.focus_handle(cx), cx);
        let sub = cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(_) => {
                this.end_naming(true, cx);
                this.focus_pages = true;
            }
            FieldEvent::Cancel => {
                this.end_naming(false, cx);
                this.focus_pages = true;
            }
            FieldEvent::Changed(_) => {}
        });
        if let Edit::On(d) = &mut self.edit {
            d.naming = Some(Naming {
                field,
                added,
                _sub: sub,
            });
        }
    }

    /// Adds a heading for the page in view, to be named at once.
    pub(super) fn add_heading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.page_now().min(self.sizes.len()).max(1);
        let Some(d) = self.draft(cx) else {
            return;
        };
        d.keep();
        let at = pdf_outline::add(&mut d.items, NEW.into(), page);
        d.at = Some(at);
        self.edit_scroll
            .scroll_to_item(at, gpui::ScrollStrategy::Center);
        self.start_naming(true, window, cx);
    }

    /// Sends the picked heading to the page in view.
    pub(super) fn heading_here(&mut self, cx: &mut Context<Self>) {
        let page = self.page_now().min(self.sizes.len()).max(1);
        if let Some(d) = self.draft(cx)
            && let Some(k) = d.at
            && d.items[k].page != Some(page)
        {
            d.keep();
            d.items[k].go_to(page);
        }
    }

    pub(super) fn move_heading(&mut self, m: Move, cx: &mut Context<Self>) {
        let Some(d) = self.draft(cx) else {
            return;
        };
        let Some(k) = d.at.filter(|k| pdf_outline::can_move(&d.items, *k, m)) else {
            return;
        };
        d.keep();
        d.at = pdf_outline::shift(&mut d.items, k, m);
        if let Some(at) = d.at {
            self.edit_scroll
                .scroll_to_item(at, gpui::ScrollStrategy::Nearest);
        }
    }

    /// Puts the heading at `k`, with those under it, before the one now at `to`.
    pub(super) fn put_heading(
        &mut self,
        k: usize,
        to: usize,
        level: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.draft(cx) else {
            return;
        };
        let mut items = d.items.clone();
        if let Some(at) = pdf_outline::put(&mut items, k, to, level) {
            d.keep();
            d.items = items;
            d.at = Some(at);
        }
    }

    /// A heading is dragged over the row `k`: it would go above or under it, as deep as it's
    /// dragged across.
    fn heading_dragged(
        &mut self,
        k: usize,
        e: &gpui::DragMoveEvent<HeadingDrag>,
        cx: &mut Context<Self>,
    ) {
        if !e.bounds.contains(&e.event.position) {
            return;
        }
        let (from, mine) = (e.drag(cx).at, e.drag(cx).view == cx.entity_id());
        let Edit::On(d) = &self.edit else {
            return;
        };
        let over = (mine && from < d.items.len())
            .then(|| {
                let to = k + (e.event.position.y > e.bounds.center().y) as usize;
                let x: f32 = (e.event.position.x - e.bounds.left()).into();
                let steps = ((x - self.grabbed.get()) / INDENT).round();
                let level = (d.items[from].level as f32 + steps).max(1.0) as usize;
                Some((to, pdf_outline::landing(&d.items, from, to, level)?))
            })
            .flatten();
        if self.heading_over != over {
            self.heading_over = over;
            cx.notify();
        }
    }

    /// Deletes the picked heading and those under it.
    pub(super) fn delete_heading(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft(cx) else {
            return;
        };
        if let Some(k) = d.at {
            d.keep();
            let end = pdf_outline::end(&d.items, k);
            d.items.drain(k..end);
            d.at = (!d.items.is_empty()).then(|| k.min(d.items.len() - 1));
        }
    }

    pub(super) fn undo_heading(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.draft(cx) {
            d.take_back();
        }
    }

    /// Writes the list into the PDF, and reads it again from there.
    pub(super) fn save_contents(&mut self, cx: &mut Context<Self>) {
        let Some((_, dev, entry)) = self.edited_file() else {
            return;
        };
        let Some(d) = self.draft(cx) else {
            return;
        };
        if d.undo.is_empty() {
            return;
        }
        d.saving = true;
        let (items, version) = (d.items.clone(), d.version.clone());
        self.error = None;
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let saved = pdf_outline::save(&dev, &entry.path, &items, &version)?;
                    // The headings added are the PDF's own now.
                    Ok((saved, pdf_outline::open(&dev, &entry.path)))
                })
                .await;
            let _ = this.update(cx, |this, cx| this.contents_saved(done, cx));
        })
        .detach();
    }

    #[allow(clippy::type_complexity)]
    fn contents_saved(
        &mut self,
        done: Result<(pdf_outline::Saved, Result<(Vec<Item>, String), String>), String>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Edit::On(d) = &mut self.edit else {
            return;
        };
        d.saving = false;
        let (saved, again) = match done {
            Ok(done) => done,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.outline = headings(&d.items);
        match again {
            Ok((items, version)) => {
                let at = d.at.filter(|k| *k < items.len());
                **d = Draft::new(items, version);
                d.at = at;
            }
            Err(e) => {
                self.edit = Edit::Off;
                self.error = Some(format!("Saved, but it couldn't be read again: {e}"));
            }
        }
        // The same pages in a file of another size and time: the reader stays where it is.
        self.info = None;
        if self.side == Side::Info && self.outline_on {
            self.want_info(cx);
        }
        if let Some(entry) = saved.entry {
            self.src.key.size = entry.size;
            self.src.key.mtime = entry.mtime;
            if let Some(p) = &mut self.saved {
                let k = &self.src.key;
                p.key = places::key(&k.src, &k.path, k.size, k.mtime);
                let p = p.clone();
                std::thread::spawn(move || places::save(p));
            }
            if let Some(e) = &mut self.editable {
                e.entry = entry;
            }
        }
        cx.emit(PdfEvent::Saved);
    }

    /// Ends editing: at once with nothing to lose, else once asked.
    pub(super) fn end_edit(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft(cx) else {
            return;
        };
        if d.undo.is_empty() {
            return self.drop_edit(cx);
        }
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            "Discard the changes to the contents?",
            "The PDF keeps the contents it had when last saved.",
            "Discard",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.drop_edit(cx));
            },
        )
        .icon(Icon::Trash)
        .danger()
        .show(cx);
    }

    fn drop_edit(&mut self, cx: &mut Context<Self>) {
        if matches!(&self.edit, Edit::On(d) if d.saving) {
            return;
        }
        self.edit = Edit::Off;
        self.error = None;
        cx.emit(PdfEvent::Dropped);
        cx.notify();
    }

    /// Above the headings: Edit, or while editing its buttons.
    pub(super) fn edit_bar(&self, t: Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.editable.as_ref()?;
        let row = || {
            div()
                .flex_none()
                .flex()
                .flex_row()
                .flex_wrap()
                .px_1()
                .pb_1()
        };
        let d = match &self.edit {
            Edit::Off => {
                return Some(
                    row()
                        .child(word_button(
                            "pdf-contents-edit",
                            Some(Icon::Edit),
                            "Edit",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| this.start_edit(cx)),
                        ))
                        .into_any_element(),
                );
            }
            Edit::Opening => {
                return Some(
                    row()
                        .px_2()
                        .text_xs()
                        .text_color(t.subtle)
                        .child("Reading…")
                        .into_any_element(),
                );
            }
            Edit::On(d) => d,
        };
        let free = !d.saving;
        let on = free && d.at.is_some();
        let can = |m| on && d.at.is_some_and(|k| pdf_outline::can_move(&d.items, k, m));
        let mac = crate::pane::keys;
        let mover = |id: &'static str, i: Icon, label: &'static str, m, cx: &mut Context<Self>| {
            icon_button(
                id,
                i,
                label,
                can(m),
                t,
                cx.listener(move |this, _, _, cx| this.move_heading(m, cx)),
            )
            .into_any_element()
        };
        let unsaved = self.contents_unsaved();
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .border_b_1()
                .border_color(t.line)
                .child(
                    row()
                        .child(icon_button(
                            "pdf-heading-add",
                            Icon::ContentsPlus,
                            "Add a heading for the page in view",
                            free,
                            t,
                            cx.listener(|this, _, window, cx| this.add_heading(window, cx)),
                        ))
                        .child(icon_button(
                            "pdf-heading-rename",
                            Icon::Rename,
                            "Rename (double-click)",
                            on,
                            t,
                            cx.listener(|this, _, window, cx| this.start_naming(false, window, cx)),
                        ))
                        .child(icon_button(
                            "pdf-heading-here",
                            Icon::Pin,
                            "Link to the page in view",
                            on,
                            t,
                            cx.listener(|this, _, _, cx| this.heading_here(cx)),
                        ))
                        .child(mover(
                            "pdf-heading-up",
                            Icon::ArrowUp,
                            "Move up",
                            Move::Up,
                            cx,
                        ))
                        .child(mover(
                            "pdf-heading-down",
                            Icon::ArrowDown,
                            "Move down",
                            Move::Down,
                            cx,
                        ))
                        .child(mover(
                            "pdf-heading-out",
                            Icon::Outdent,
                            "Out of the heading it's under",
                            Move::Out,
                            cx,
                        ))
                        .child(mover(
                            "pdf-heading-in",
                            Icon::Indent,
                            "Under the heading before it",
                            Move::In,
                            cx,
                        ))
                        .child(danger_icon_button(
                            "pdf-heading-delete",
                            Icon::Trash,
                            "Delete, with the headings under it",
                            on,
                            t,
                            cx.listener(|this, _, _, cx| this.delete_heading(cx)),
                        ))
                        .child(icon_button(
                            "pdf-heading-undo",
                            Icon::Restore,
                            mac("Undo (⌘Z)", "Undo (Ctrl+Z)"),
                            free && !d.undo.is_empty(),
                            t,
                            cx.listener(|this, _, _, cx| this.undo_heading(cx)),
                        )),
                )
                .child(if d.saving {
                    row().px_2().text_xs().text_color(t.subtle).child("Saving…")
                } else if unsaved {
                    row()
                        .gap_1()
                        .child(word_button(
                            "pdf-contents-save",
                            Some(Icon::Save),
                            "Save",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.save_contents(cx)),
                        ))
                        .child(danger_word_button(
                            "pdf-contents-discard",
                            None,
                            "Discard",
                            t,
                            cx.listener(|this, _, _, cx| this.end_edit(cx)),
                        ))
                } else {
                    row().child(word_button(
                        "pdf-contents-done",
                        Some(Icon::Check),
                        "Done",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.end_edit(cx)),
                    ))
                })
                .into_any_element(),
        )
    }

    /// The headings being edited: a click picks one and goes to its page, a second names it.
    pub(super) fn edit_list(&self, d: &Draft, cx: &mut Context<Self>) -> gpui::AnyElement {
        uniform_list(
            "pdf-edit-headings",
            d.items.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let t = theme(cx);
                range
                    .filter_map(|k| this.edit_row(k, t, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.edit_scroll)
        .flex_1()
        .min_h_0()
        .scrollbars()
        .into_any_element()
    }

    fn edit_row(&self, k: usize, t: Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let Edit::On(d) = &self.edit else {
            return None;
        };
        let h = d.items.get(k)?;
        let picked = d.at == Some(k);
        let row = div()
            .id(("pdf-edit-heading", k))
            .w_full()
            .h(px(HEADING_H))
            .flex()
            .items_center()
            .gap_2()
            .relative()
            .pl(px(indent(h.level)))
            .pr_2()
            .text_xs()
            .when(picked, |r| r.bg(t.selected));
        if let Some(n) = d.naming.as_ref().filter(|_| picked) {
            return Some(
                row.child(crate::text_field::in_row(n.field.clone()))
                    .into_any_element(),
            );
        }
        let title = SharedString::from(h.title.clone());
        let to = match (h.page, &h.link) {
            (Some(p), _) => p.to_string(),
            (None, Some(_)) => "link".into(),
            (None, None) => "—".into(),
        };
        let tip = match (&h.page, &h.link) {
            (None, Some(l)) => SharedString::from(format!("{title}\n{l}")),
            (None, None) => SharedString::from(format!("{title}\nGoes to no page")),
            _ => title.clone(),
        };
        let page = h.page;
        let over = self.heading_over.filter(|_| cx.has_active_drag());
        let line = |to| {
            over.filter(|o| o.0 == to)
                .map(|(_, level)| super::pages::drop_line(indent(level), t))
        };
        let last = k + 1 == d.items.len();
        let grabbed = self.grabbed.clone();
        let drag = HeadingDrag {
            view: cx.entity_id(),
            at: k,
            title: title.clone(),
        };
        Some(
            row.debug_selector(move || format!("heading-{k}"))
                .children(line(k).map(|l| l.top_0()))
                .children(line(k + 1).filter(|_| last).map(|l| l.bottom_0()))
                .on_drag(drag, move |d, at, _, cx| {
                    grabbed.set(at.x.into());
                    cx.new(|_| d.clone())
                })
                .on_drag_move(cx.listener(move |this, e, _, cx| this.heading_dragged(k, e, cx)))
                .on_drop(cx.listener(|this, h: &HeadingDrag, _, cx| {
                    cx.stop_propagation();
                    let over = this.heading_over.take();
                    // Taking in a name typed can take a new heading out again.
                    let same = matches!((this.draft(cx), h.at), (Some(d), at)
                        if d.items.get(at).is_some_and(|i| i.title == *h.title));
                    if let Some((to, level)) = over
                        && same
                        && h.view == cx.entity_id()
                    {
                        this.put_heading(h.at, to, level, cx);
                    }
                    cx.notify();
                }))
                .hover(|s| s.bg(t.hover))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(div().flex_none().text_color(t.subtle).child(to))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    // Taking in a name typed can take a new heading out again.
                    let Some(d) = this.draft(cx).filter(|d| k < d.items.len()) else {
                        return;
                    };
                    d.at = Some(k);
                    if ev.click_count() >= 2 {
                        return this.start_naming(false, window, cx);
                    }
                    window.focus(&this.focus, cx);
                    if let Some(p) = page {
                        this.go_page(p, cx);
                    }
                }))
                .into_any_element(),
        )
    }
}
