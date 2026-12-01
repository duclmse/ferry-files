//! The Contents tab beside the editor: the chapters in reading order, each with its entries in
//! the table of contents.

use super::*;

impl Ep {
    /// The Contents tab: opens the pane on it, or closes the pane when it's showing.
    pub(super) fn show_chapters(self) {
        if self.outline.get_untracked() && !self.finding.get_untracked() {
            self.toggle_outline();
        } else {
            self.finding.set(false);
            if !self.outline.get_untracked() {
                self.toggle_outline();
            }
        }
    }

    /// Opens an entry of the contents: its chapter, at its place.
    pub(super) fn open_entry(self, path: String, fragment: Option<String>) {
        let here = self
            .view
            .with_untracked(|v| matches!(v, View::Chapter(p) if *p == path));
        if here {
            if let Some(f) = fragment {
                self.scroll_to(&f);
            }
        } else {
            self.anchor.set_value(fragment);
            self.go(View::Chapter(path));
        }
    }

    pub(super) fn scroll_to(self, id: &str) {
        if let Some(el) = self.frame_doc().and_then(|d| d.get_element_by_id(id)) {
            el.scroll_into_view_with_bool(true);
        }
    }

    /// Adds the cursor's place in the open chapter to the contents (see `epub_toc_add`).
    pub(super) fn toc_add(self, label: String, level: &'static str) {
        let View::Chapter(path) = self.view.get_untracked() else {
            return self.say(
                "Open a chapter and click where the entry should go first.",
                "error",
            );
        };
        let cut = match self.cut(true) {
            Ok(c) => c,
            Err(e) => return self.say(e, "error"),
        };
        self.act(move || async move {
            let mut args = cut;
            args["id"] = json!(self.id());
            args["path"] = json!(path);
            args["label"] = json!(label);
            args["level"] = json!(level);
            let b = call::<Book>("epub_toc_add", args).await?;
            let added = b.toc.len()
                > self
                    .book
                    .with_untracked(|o| o.as_ref().map_or(0, |o| o.toc.len()));
            self.book.set(Some(b));
            // The place may have been given an id.
            self.load_chapter(&path).await?;
            if added {
                self.say(
                    format!(
                        "Added to the contents. Save to write the book to {}.",
                        self.place()
                    ),
                    "ok",
                );
            }
            Ok(())
        });
    }

    /// Moves an entry of the contents, with what's under it, a level in or out.
    pub(super) fn toc_shift(self, index: usize, inward: bool) {
        self.act(move || async move {
            let b = call::<Book>(
                "epub_toc_shift",
                json!({ "id": self.id(), "index": index, "inward": inward }),
            )
            .await?;
            self.book.set(Some(b));
            self.say(
                format!(
                    "Moved a level {}. Save to write the book to {}.",
                    if inward { "in" } else { "out" },
                    self.place()
                ),
                "ok",
            );
            Ok(())
        });
    }

    /// Gives an entry of the contents a new name.
    pub(super) fn toc_rename(self, index: usize, label: String) {
        let same = self.book.with_untracked(|b| {
            b.as_ref()
                .and_then(|b| b.toc.get(index))
                .is_some_and(|e| e.label == label.trim())
        });
        if same {
            return;
        }
        self.act(move || async move {
            let b = call::<Book>(
                "epub_toc_rename",
                json!({ "id": self.id(), "index": index, "label": label }),
            )
            .await?;
            self.book.set(Some(b));
            self.say(
                format!("Entry renamed. Save to write the book to {}.", self.place()),
                "ok",
            );
            Ok(())
        });
    }

    /// Moves a chapter one place earlier or later in reading order, with its contents entries.
    pub(super) fn move_chapter(self, path: String, later: bool) {
        self.act(move || async move {
            let b = call::<Book>(
                "epub_move_chapter",
                json!({ "id": self.id(), "path": path, "later": later }),
            )
            .await?;
            self.book.set(Some(b));
            self.say(
                format!(
                    "Chapter moved {}. Save to write the book to {}.",
                    if later { "down" } else { "up" },
                    self.place()
                ),
                "ok",
            );
            Ok(())
        });
    }

    pub(super) fn toc_remove(self, index: usize) {
        self.act(move || async move {
            let label = self.book.with_untracked(|b| {
                b.as_ref()
                    .and_then(|b| b.toc.get(index))
                    .map(|e| e.label.clone())
                    .unwrap_or_default()
            });
            let b = call::<Book>(
                "epub_toc_remove",
                json!({ "id": self.id(), "index": index }),
            )
            .await?;
            self.book.set(Some(b));
            self.say(
                format!(
                    "Took “{label}” out of the contents. Save to write the book to {}.",
                    self.place()
                ),
                "ok",
            );
            Ok(())
        });
    }
}

/// A row of the Contents tab: a chapter (with its own entry in the table of contents, the one
/// its name comes from, when it has one), or another entry of the contents.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    Chapter { at: usize, entry: Option<usize> },
    Entry(usize),
}

/// The Contents tab's rows: the chapters in reading order, each followed by the other entries
/// of the contents that point into it, in the contents' order; then any entries that point to
/// no chapter. A chapter's own entry is its first, as its name is (`toc_labels`).
pub(super) fn contents_rows(chapters: &[ChapterRef], toc: &[TocEntry]) -> Vec<Row> {
    let mut used = vec![false; toc.len()];
    let mut out = vec![];
    for (at, c) in chapters.iter().enumerate() {
        let entry = toc.iter().position(|e| e.path == c.path);
        if let Some(k) = entry {
            used[k] = true;
        }
        out.push(Row::Chapter { at, entry });
        for (k, e) in toc.iter().enumerate() {
            if e.path == c.path && !used[k] {
                used[k] = true;
                out.push(Row::Entry(k));
            }
        }
    }
    out.extend((0..toc.len()).filter(|&k| !used[k]).map(Row::Entry));
    out
}

/// The Contents tab beside the editor: a form that adds the cursor's place to the table of
/// contents, Book info, then the chapters in reading order (a click opens one), each with the
/// entries of the contents inside it under it (a click goes to its place). Chapters and entries
/// are indented by their level in the contents. Each has a pencil at its end to rename it, and a
/// right-click opens its menu: move a chapter up or down, move either a level in or out, take an
/// entry out, rename.
#[component]
pub(super) fn ContentsView() -> impl IntoView {
    let ep = expect_context::<Ep>();
    let label = RwSignal::new(String::new());
    // As the EPUB nests its contents: beside the entry before it, a level up, or under it.
    let level = RwSignal::new("chapter");
    let in_chapter = move || ep.view.with(|v| matches!(v, View::Chapter(_)));
    let levels: [(&'static str, &'static str, &'static str); 3] = [
        (
            "section",
            "Section",
            "A level up from the entry before it (a part, say, holding what follows)",
        ),
        ("chapter", "Chapter", "At the level of the entry before it"),
        (
            "subsection",
            "Subsection",
            "A level in, under the entry before it",
        ),
    ];
    let add = move || {
        ep.toc_add(label.get_untracked(), level.get_untracked());
        label.set(String::new());
    };
    // The entry whose name is being changed.
    let editing = RwSignal::new(None::<usize>);
    // The menu of a chapter or an entry, where it opened.
    let menu = RwSignal::new(None::<RowMenu>);
    let away = window_event_listener(leptos::ev::mousedown, move |e| {
        let inside = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .is_some_and(|el| el.closest(".toc-menu").ok().flatten().is_some());
        if !inside {
            menu.set(None);
        }
    });
    let blur = window_event_listener(leptos::ev::blur, move |_| menu.set(None));
    let resize = window_event_listener(leptos::ev::resize, move |_| menu.set(None));
    let esc = window_event_listener(leptos::ev::keydown, move |e| {
        if e.key() == "Escape" && menu.get_untracked().is_some() {
            e.prevent_default();
            menu.set(None);
        }
    });
    on_cleanup(move || {
        away.remove();
        blur.remove();
        resize.remove();
        esc.remove();
    });
    let info_here = move || ep.view.with(|v| *v == View::Info);
    let rows = move || {
        let (chapters, toc) = ep.book.with(|b| {
            b.as_ref()
                .map(|b| (b.chapters.clone(), b.toc.clone()))
                .unwrap_or_default()
        });
        contents_rows(&chapters, &toc)
            .into_iter()
            .map(|r| match r {
                Row::Chapter { at, entry } => {
                    let c = &chapters[at];
                    let depth = entry.map_or(0, |k| toc[k].depth.saturating_sub(1));
                    let row = Row::Chapter { at, entry };
                    view! {
                        <li
                            role="treeitem"
                            class="toc-ch"
                            style=format!("--depth: {depth}")
                            on:contextmenu=move |ev| open_menu(menu, &ev, row.clone())
                        >
                            <OutlineChapter path=c.path.clone() label=c.label.clone() />
                        </li>
                    }
                    .into_any()
                }
                Row::Entry(k) => entry_row(ep, k, toc[k].clone(), editing, menu).into_any(),
            })
            .collect_view()
    };
    view! {
        <div class="toc-view">
            <form
                class="toc-add"
                on:submit=move |e| {
                    e.prevent_default();
                    add();
                }
            >
                <input
                    type="text"
                    class="toc-label"
                    aria-label="Name of the new entry"
                    spellcheck="false"
                    placeholder="New entry: the paragraph's text, or a name"
                    prop:value=move || label.get()
                    on:input=move |e| label.set(event_target_value(&e))
                    on:keydown=|e| e.stop_propagation()
                />
                <div class="toc-add-row">
                    <div class="seg toc-levels" role="radiogroup" aria-label="Level">
                        {levels
                            .into_iter()
                            .map(|(v, name, tip)| {
                                view! {
                                    <button
                                        type="button"
                                        role="radio"
                                        class:active=move || level.get() == v
                                        aria-checked=move || (level.get() == v).to_string()
                                        title=tip
                                        on:click=move |_| level.set(v)
                                    >
                                        {name}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                    <button
                        type="submit"
                        class="btn icon-only"
                        disabled=move || !in_chapter()
                        title=move || {
                            if in_chapter() {
                                "Add the cursor's place to the contents"
                            } else {
                                "Open a chapter and click where the entry should go"
                            }
                        }
                        aria-label="Add to the contents"
                    >
                        {ico(Icon::Plus)}
                    </button>
                </div>
            </form>
            <button
                class="pdf-head"
                class:here=info_here
                title="Book info"
                on:click=move |_| ep.go(View::Info)
            >
                <span class="name">"Book info"</span>
            </button>
            <div class="epub-outline-rule"></div>
            <ul class="toc-tree" role="tree">
                {rows}
            </ul>
            {move || menu.get().map(|m| row_menu(ep, m, editing, menu))}
        </div>
    }
}

/// The menu of a row of the Contents tab, and where it opened.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RowMenu {
    x: f64,
    y: f64,
    row: Row,
}

/// Opens the menu of `row` for a right-click at `ev`. In the name being changed, the text
/// field's own menu opens instead.
fn open_menu(menu: RwSignal<Option<RowMenu>>, ev: &web_sys::MouseEvent, row: Row) {
    let in_field = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .is_some_and(|el| el.closest("input").ok().flatten().is_some());
    if in_field {
        return;
    }
    ev.prevent_default();
    ev.stop_propagation();
    let rows = match row {
        Row::Chapter { entry: Some(_), .. } => 7,
        Row::Chapter { entry: None, .. } => 4,
        Row::Entry(_) => 6,
    };
    let (x, y) = crate::app::menu_at(ev, 240.0, rows);
    menu.set(Some(RowMenu { x, y, row }));
}

/// A chapter's menu (move up or down, a level out or in when it's in the contents, rename), or
/// an entry's (a level out or in, take it out of the contents, rename).
fn row_menu(
    ep: Ep,
    m: RowMenu,
    editing: RwSignal<Option<usize>>,
    menu: RwSignal<Option<RowMenu>>,
) -> impl IntoView {
    let busy = ep.busy.get_untracked();
    let item =
        move |icon: Icon, label: &'static str, enabled: bool, danger: bool, run: Box<dyn Fn()>| {
            view! {
                <button
                    role="menuitem"
                    class:danger=danger
                    disabled=!enabled || busy
                    on:click=move |_| {
                        menu.set(None);
                        run();
                    }
                >
                    {ico(icon)}
                    <span>{label}</span>
                </button>
            }
            .into_any()
        };
    let sep = || view! { <div class="sep"></div> }.into_any();
    let (chapters, toc) = ep.book.with_untracked(|b| {
        b.as_ref()
            .map(|b| (b.chapters.clone(), b.toc.clone()))
            .unwrap_or_default()
    });
    // Moving entry `k` of the contents a level out or in, with what's under it.
    let levels = move |k: usize, depth: usize| {
        [
            item(
                Icon::Outdent,
                "Move a level out",
                depth > 1,
                false,
                Box::new(move || ep.toc_shift(k, false)),
            ),
            item(
                Icon::Indent,
                "Move a level in",
                k > 0,
                false,
                Box::new(move || ep.toc_shift(k, true)),
            ),
        ]
    };
    let mut items = vec![];
    match m.row {
        Row::Chapter { at, entry } => {
            let Some(path) = chapters.get(at).map(|c| c.path.clone()) else {
                return None;
            };
            let n = chapters.len();
            let (p1, p2, p3) = (path.clone(), path.clone(), path);
            items.push(item(
                Icon::Up,
                "Move up",
                at > 0,
                false,
                Box::new(move || ep.move_chapter(p2.clone(), false)),
            ));
            items.push(item(
                Icon::Down,
                "Move down",
                at + 1 < n,
                false,
                Box::new(move || ep.move_chapter(p3.clone(), true)),
            ));
            if let Some(e) = entry.and_then(|k| toc.get(k).map(|e| (k, e.depth))) {
                items.push(sep());
                items.extend(levels(e.0, e.1));
            }
            items.push(sep());
            items.push(item(
                Icon::Rename,
                "Rename",
                true,
                false,
                Box::new(move || ep.start_rename(p1.clone())),
            ));
        }
        Row::Entry(k) => {
            let depth = toc.get(k)?.depth;
            items.extend(levels(k, depth));
            items.push(sep());
            items.push(item(
                Icon::Close,
                "Take out of the contents",
                true,
                true,
                Box::new(move || ep.toc_remove(k)),
            ));
            items.push(sep());
            items.push(item(
                Icon::Rename,
                "Rename",
                true,
                false,
                Box::new(move || editing.set(Some(k))),
            ));
        }
    }
    Some(view! {
        <div
            class="menu toc-menu"
            role="menu"
            style=format!("left:{}px;top:{}px", m.x, m.y)
            on:contextmenu=|e| {
                e.prevent_default();
                e.stop_propagation();
            }
        >
            {items}
        </div>
    })
}

/// An entry of the contents that isn't a chapter's own: its name (a click goes to its place;
/// a double-click or the pencil renames it). Its menu has the rest.
fn entry_row(
    ep: Ep,
    k: usize,
    e: TocEntry,
    editing: RwSignal<Option<usize>>,
    menu: RwSignal<Option<RowMenu>>,
) -> impl IntoView {
    let depth = e.depth;
    let name = e.label.clone();
    let (path, frag) = (
        StoredValue::new(e.path.clone()),
        StoredValue::new(e.fragment.clone()),
    );
    let head = move || {
        if editing.get() == Some(k) {
            let input = NodeRef::<html::Input>::new();
            input.on_load(move |el| {
                request_animation_frame(move || {
                    let _ = el.focus();
                    el.select();
                });
            });
            let done = move |keep: bool| {
                if editing.get_untracked() != Some(k) {
                    return;
                }
                editing.set(None);
                if let Some(el) = input.get_untracked().filter(|_| keep) {
                    ep.toc_rename(k, el.value());
                }
            };
            view! {
                <input
                    class="ch-name"
                    node_ref=input
                    type="text"
                    aria-label="Entry name"
                    prop:value=name.clone()
                    on:keydown=move |e| {
                        e.stop_propagation();
                        match e.key().as_str() {
                            "Enter" => done(true),
                            "Escape" => done(false),
                            _ => {}
                        }
                    }
                    on:blur=move |_| done(true)
                />
            }
            .into_any()
        } else {
            view! {
                <button
                    class="pdf-head"
                    title=name.clone()
                    on:click=move |_| ep.open_entry(path.get_value(), frag.get_value())
                    on:dblclick=move |_| editing.set(Some(k))
                >
                    <span class="name">{name.clone()}</span>
                </button>
            }
            .into_any()
        }
    };
    view! {
        <li
            role="treeitem"
            class="toc-entry"
            style=format!("--depth: {}", depth.saturating_sub(1))
            on:contextmenu=move |ev| open_menu(menu, &ev, Row::Entry(k))
        >
            {head}
            <button
                class="ch-rename"
                title="Rename this entry"
                aria-label="Rename this entry"
                disabled=move || ep.busy.get()
                on:click=move |_| editing.set(Some(k))
            >
                {ico(Icon::Rename)}
            </button>
        </li>
    }
}

/// A chapter in the Contents tab: opens it, and its name can be changed there (double-click,
/// the pencil, or Rename in its menu).
#[component]
pub(super) fn OutlineChapter(path: String, label: String) -> impl IntoView {
    let ep = expect_context::<Ep>();
    let path = StoredValue::new(path);
    let label = StoredValue::new(label);
    let editing = move || {
        ep.renaming
            .with(|r| path.with_value(|p| r.as_ref() == Some(p)))
    };
    let here = move || {
        ep.view
            .with(|v| matches!(v, View::Chapter(p) if path.with_value(|q| q == p)))
    };
    move || {
        if editing() {
            let input = NodeRef::<html::Input>::new();
            input.on_load(move |el| {
                request_animation_frame(move || {
                    let _ = el.focus();
                    el.select();
                });
            });
            let done = move |keep: bool| {
                if !editing() {
                    return;
                }
                match input.get_untracked().filter(|_| keep) {
                    Some(el) => ep.rename_chapter(path.get_value(), el.value()),
                    None => ep.renaming.set(None),
                }
            };
            view! {
                <input
                    class="ch-name"
                    node_ref=input
                    type="text"
                    aria-label="Chapter name"
                    prop:value=label.get_value()
                    on:keydown=move |e| {
                        e.stop_propagation();
                        match e.key().as_str() {
                            "Enter" => done(true),
                            "Escape" => done(false),
                            _ => {}
                        }
                    }
                    on:blur=move |_| done(true)
                />
            }
            .into_any()
        } else {
            let name = label.get_value();
            view! {
                <div class="epub-ch" class:here=here>
                    <button
                        class="pdf-head"
                        class:here=here
                        title=name.clone()
                        on:click=move |_| ep.go(View::Chapter(path.get_value()))
                        on:dblclick=move |_| ep.start_rename(path.get_value())
                    >
                        <span class="name">{name.clone()}</span>
                    </button>
                    <button
                        class="ch-rename"
                        title="Rename this chapter"
                        aria-label="Rename this chapter"
                        disabled=move || ep.busy.get()
                        on:click=move |_| ep.start_rename(path.get_value())
                    >
                        {ico(Icon::Rename)}
                    </button>
                </div>
            }
            .into_any()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(path: &str) -> ChapterRef {
        ChapterRef {
            path: path.into(),
            label: path.into(),
            depth: 1,
        }
    }

    fn entry(path: &str, fragment: Option<&str>, depth: usize) -> TocEntry {
        TocEntry {
            label: format!("{path}{}", fragment.unwrap_or("")),
            path: path.into(),
            fragment: fragment.map(Into::into),
            depth,
        }
    }

    #[test]
    fn chapters_hold_their_entries() {
        let chapters = [ch("a"), ch("b"), ch("c")];
        let toc = [
            entry("a", None, 1),
            entry("a", Some("s1"), 2),
            entry("c", Some("top"), 1),
            entry("c", Some("s2"), 2),
            entry("gone", None, 1),
            entry("a", Some("late"), 2),
        ];
        assert_eq!(
            contents_rows(&chapters, &toc),
            vec![
                Row::Chapter {
                    at: 0,
                    entry: Some(0)
                },
                Row::Entry(1),
                Row::Entry(5),
                Row::Chapter { at: 1, entry: None },
                Row::Chapter {
                    at: 2,
                    entry: Some(2)
                },
                Row::Entry(3),
                Row::Entry(4),
            ]
        );
    }
}
