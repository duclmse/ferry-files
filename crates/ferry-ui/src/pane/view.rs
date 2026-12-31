//! Drawing the files: the list, thumbnails, columns, the bar above them, the notice and status lines.

use super::*;
use crate::widgets::Named as _;

mod bars;
pub(in crate::pane) mod thumbs;

impl Pane {
    pub(super) fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let new_item = match &self.edit {
            Some((Edit::NewFolder(f), _)) => Some((Icon::Folder, f.clone())),
            Some((Edit::NewFile(f), _)) => Some((Icon::FileText, f.clone())),
            _ => None,
        };
        // Every group closed leaves no items, but their headings are still there to open.
        let headings = self.rows.iter().any(|r| matches!(r, Row::Head(..)));
        let body = if self.entries.is_empty() && !headings {
            let words = if self.loading {
                "Reading the folder…"
            } else if self.searching {
                "Searching…"
            } else if self.found.is_some() {
                "Nothing found."
            } else if !self.filter_text.is_empty() {
                "No name here has that in it. Press Enter to search the subfolders too."
            } else if self.diff_only && !self.all.is_empty() {
                "No differences: everything here is the same in the other pane."
            } else {
                "This folder is empty."
            };
            let i = if self.found.is_some() || !self.filter_text.is_empty() {
                Icon::Search
            } else {
                Icon::Folder
            };
            div()
                .flex_1()
                .child(crate::widgets::empty_state(i, words, None, t))
                .into_any_element()
        } else if self.view == View::Thumbs {
            self.tiles(cx)
        } else {
            // The list's and the column's rows have the groups' headings among the items.
            let headed = matches!(self.view, View::List | View::Columns);
            // The list has one empty row past its last, so that a right-click there is the
            // folder's even when the rows fill the pane; a column has its own room (`COL_ROOM`).
            let n = if headed {
                self.rows.len() + usize::from(self.view == View::List)
            } else {
                self.entries.len()
            };
            crate::scrollbar::uniform(
                crate::sticky::tree(
                    "files",
                    n,
                    &self.scroll,
                    t.bg,
                    {
                        let me = cx.entity().downgrade();
                        move |top, most, cx| {
                            let Some(this) = me.upgrade() else {
                                return vec![];
                            };
                            let this = this.read(cx);
                            if !this.tree_on() {
                                return vec![];
                            }
                            crate::sticky::stuck(top, most, this.rows.len(), |i| {
                                match this.rows[i] {
                                    Row::Item(j) => this.depth(j),
                                    Row::Head(..) => 0,
                                }
                            })
                        }
                    },
                    cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                        // Scrolled to the end of what's here: the next page.
                        if range.end + MORE_NEAR >= n && this.more() {
                            cx.defer_in(window, |this, _, cx| this.load_more(cx));
                        }
                        // Worked out once for the rows of this frame.
                        let cols = this.shown_cols(cx);
                        range
                            .map(|i| {
                                if !matches!(this.view, View::List | View::Columns) {
                                    return this.row(i, &cols, cx);
                                }
                                match this.rows.get(i).cloned() {
                                    Some(Row::Item(j)) => this.row(j, &cols, cx),
                                    Some(Row::Head(name, count)) => {
                                        let open = this.group_open(&name);
                                        head_row(i, name, count, open, cx)
                                    }
                                    None => div().into_any_element(),
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                // In columns, a sideways swipe scrolls the strip of them.
                .map(|mut l| {
                    if self.view == View::Columns {
                        l.style().restrict_scroll_to_axis = Some(true);
                    }
                    l
                }),
                Some(&self.scroll),
            )
            .into_any_element()
        };
        div()
            .id("list")
            .named(gpui::Role::ListBox, self.tab_name(cx))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            // A column's room above and below its rows, where a right-click is the folder's (a
            // full column has no space left); inset here, as the other columns are
            // (`strip::drop_into`).
            .when(self.view == View::Columns, |d| d.py(px(COL_ROOM)))
            .when_some(new_item, |d, (i, f)| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .h(px(row_h()))
                        .mx_1p5()
                        .px_2()
                        .rounded(crate::theme::size::r8())
                        .bg(t.selected)
                        .child(icon(i, t.accent))
                        .child(crate::text_field::in_row(f)),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(body)
                    .children(self.band_box(t)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev, _, cx| this.press(ev, cx)),
            )
            .when(self.bands(), |d| {
                d.on_drag(super::band::BandDrag(cx.entity_id()), |_, _, _, cx| {
                    cx.new(|_| gpui::Empty)
                })
                .on_drag_move(cx.listener(|this, ev, _, cx| this.band_moved(ev, cx)))
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev, _, cx| this.band_end(ev, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, ev, _, cx| this.band_end(ev, cx)),
            )
            .drag_over::<Dragged>(|s, _, _, cx| s.bg(theme(cx).hover))
            .on_drop(cx.listener(|this, d: &Dragged, window, cx| {
                let here = this.path.clone();
                this.dropped(d, here, window, cx)
            }))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                this.dropped_outside(paths, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev, _, cx| this.right_click(None, ev, cx)),
            )
    }

    /// The item `i` as a screen reader is told of it: its name, kind, size, date and tags, where
    /// it is in the list, and whether it's selected. The one the arrow keys are at has the
    /// reader's attention while the pane has the keyboard.
    pub(super) fn said_as(
        &self,
        i: usize,
        chosen: bool,
        d: gpui::Stateful<gpui::Div>,
    ) -> gpui::Stateful<gpui::Div> {
        let e = &self.entries[i];
        let mut said = vec![e.name.clone(), crate::folder::kind(e)];
        if !e.dir {
            said.push(crate::folder::human_size(e.size));
        }
        if e.mtime > 0 {
            said.push(crate::folder::date(e.mtime));
        }
        let tags = self.tagged.words(&e.path);
        if !tags.is_empty() {
            said.push(format!("tagged {tags}"));
        }
        d.named(gpui::Role::ListBoxOption, said.join(", "))
            .aria_selected(chosen)
            .aria_position_in_set(i + 1)
            .aria_size_of_set(self.entries.len())
            .when(self.tree_on(), |d| d.aria_level(self.depth(i) + 1))
            .when_some(self.turns(i).filter(|_| self.tree_on()), |d, (_, open)| {
                d.aria_expanded(open)
            })
            .when(self.cursor == Some(i), |d| d.aria_active_descendant())
    }

    pub(super) fn row(
        &self,
        i: usize,
        cols: &[(&'static str, f32)],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let e = &self.entries[i];
        let (e_dir, e_path) = (e.dir, e.path.clone());
        // A search's result on a disk that isn't connected: listed, but it can't be opened.
        let away = (self.found.is_some() && !e.dir)
            .then(|| crate::offline::disk_of(&e.path, cx))
            .flatten();
        // In the tree, the folders joined with it on its row come before its name; one of them
        // can be what's picked in its place.
        let over: &[Entry] = self.places.get(i).map_or(&[], |p| &p.over);
        let joined = self
            .joined_pick()
            .and_then(|j| over.iter().position(|o| o.path == j.path));
        let chosen = self.selected.contains(&i) && joined.is_none();
        let renaming = match &self.edit {
            Some((Edit::Rename(p, f), _)) => {
                crate::folder::around(over, e, p).map(|around| (around, f.clone()))
            }
            _ => None,
        };
        // In the list, files are dragged by their icon and name, and a drag from beside them
        // draws a rectangle to select with (`band`); elsewhere by the whole row.
        let hug = self.view == View::List && renaming.is_none();
        let name: gpui::AnyElement = match renaming {
            Some((around, f)) => crate::text_field::in_row_between(around, f).into_any_element(),
            None if hug => {
                let tail = super::strip::name_parts(&e.name, e.dir)
                    .1
                    .map_or(0, str::len);
                let whole = crate::folder::over_names(over) + &e.name;
                let name = crate::fitted::fitted(whole, tail).hug();
                if over.is_empty() {
                    name.into_any_element()
                } else {
                    let me = cx.entity().downgrade();
                    let names = over.iter().map(|o| o.name.clone()).collect();
                    crate::widgets::joined_name(name, names, joined, t, move |k, ev, _, cx| {
                        let _ = me.update(cx, |this, cx| this.right_click_joined(i, k, ev, cx));
                    })
                    .into_any_element()
                }
            }
            None => super::strip::col_name(&e.name, e.dir).into_any_element(),
        };
        let grab = div()
            .id(("grab", i))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .min_w_0()
            .when(!hug, |d| d.flex_1())
            .when(e.is_hidden(), |d| d.opacity(HIDDEN_DIM))
            .child(icon(
                if e.dir { Icon::Folder } else { Icon::File },
                if e.dir { t.accent } else { t.muted },
            ))
            .child(name)
            .children(super::tags::dots(self.tagged.of(&e.path), t))
            .children(away.map(|disk| {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(t.muted)
                    .child(format!("on {disk}, not connected"))
            }))
            .when(!hug, |d| {
                d.children(self.disk_at(&e.path).map(|s| {
                    let used = 1. - s.free as f32 / s.total.max(1) as f32;
                    let bar = 64.;
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .pr_2()
                        .child(
                            div().w(px(bar)).h(px(4.)).rounded_full().bg(t.line).child(
                                div()
                                    .h_full()
                                    .w(px(bar * used.clamp(0., 1.)))
                                    .rounded_full()
                                    // Nearly full, as Windows warns of it.
                                    .bg(if used > 0.9 { t.danger } else { t.accent }),
                            ),
                        )
                        .child(div().text_xs().text_color(t.muted).child(free_words(s)))
                }))
            })
            .when(hug, |d| {
                d.on_drag(self.dragged(i), |d: &Dragged, at, _, cx| {
                    super::drag::start_drag(d, at, cx)
                })
                .drags_out()
            });
        let mark = self.mark_of(e);
        // Under a group's heading (the list or column grouped): set in so each item's icon
        // starts right under the heading's name (`head_row`: inset, padding 4, arrow 16,
        // gap 4). An icon is at the inset + 8 (the row's padding) + this + 8 (the gap).
        let grouped = matches!(self.view, View::List | View::Columns)
            && !self.tree_on()
            && self.group != crate::folder::Group::None;
        // In the tree: a folder's arrow (or room for one), indented by its depth.
        let twisty = if grouped {
            Some(div().flex_none().w(px(8.)))
        } else {
            None
        };
        let twisty = twisty.or_else(|| {
            self.tree_on().then(|| {
                let depth = self.depth(i);
                let at = self.turns(i);
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .child(div().w(px(depth as f32 * 16.)))
                    .child(
                        div()
                            .id(("twisty", i))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(crate::theme::size::r4())
                            .when_some(at, |d, (path, open)| {
                                let label = if open { "Close" } else { "Open here" };
                                d.role(gpui::Role::Button)
                                    .aria_label(label)
                                    .aria_expanded(open)
                                    .child(crate::widgets::sized_icon(
                                        if open { Icon::Down } else { Icon::Right },
                                        12.,
                                        t.muted,
                                    ))
                                    .hover(|s| s.bg(t.hover_strong))
                                    .tooltip(move |_, cx| {
                                        crate::widgets::Tip::view(label.into(), cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_kids(path.clone(), cx)
                                    }))
                            }),
                    )
            })
        });
        let stripe = match mark {
            Some("only") => Some(t.accent),
            Some("newer") => Some(t.ok),
            Some("older") => Some(t.warn),
            Some("differs") => Some(t.danger),
            _ => None,
        };
        // Each row is inset from the list's sides, with round corners for its wash. Its wash
        // reaches as far as its cells do when they need more room than the list has (the
        // preview beside it, say), rather than stopping at the list's edge under them.
        let room = if cols.is_empty() {
            0.
        } else {
            let stripe = if self.cmp.is_some() { 7. } else { 0. };
            list_widths(cx).name + cols.iter().map(|(_, w)| w).sum::<f32>() + stripe
        };
        let inner = div()
            .id(i)
            .map(|d| self.said_as(i, chosen, d))
            .debug_selector(|| format!("row-{i}"))
            .size_full()
            .min_w(px(room))
            .flex()
            .flex_row()
            .items_center()
            .rounded(crate::theme::size::r8())
            .when(mark == Some("same"), |d| d.text_color(t.subtle))
            .when(self.cmp.is_some(), |d| {
                d.child(
                    div()
                        .w(px(3.))
                        .h(px(16.))
                        .ml_1()
                        .rounded_full()
                        .flex_none()
                        .when_some(stripe, |d, c| d.bg(c)),
                )
            })
            .when(chosen && self.active, |d| d.bg(t.selected))
            .when(chosen && !self.active, |d| d.bg(t.selected_idle))
            .when(!chosen, |d| {
                d.hover(|s| s.bg(t.hover)).active(|s| s.bg(t.hover_strong))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w(px(if cols.is_empty() {
                        0.
                    } else {
                        list_widths(cx).name
                    }))
                    .px_2()
                    .children(twisty)
                    .child(grab),
            )
            .children(cols.iter().map(|&(key, w)| {
                // A search result's folder, clicked, is opened in a new tab with it picked.
                if key == FOLDER_COL {
                    let text = self.shown_path(&within(&self.path, &dirname(&e.path)));
                    // An archive's folder by the archive's name ("pack.zip", not "pack.zip!").
                    let text = text
                        .split('/')
                        .map(ferry_core::inside::shown_name)
                        .collect::<Vec<_>>()
                        .join("/");
                    let hot = self.hot.is(&("found-folder", i).into());
                    return super::columns::link_cell(i, text, e_path.clone(), w, hot, t, cx)
                        .into_any_element();
                }
                if key == super::tags::TAGS_COL {
                    return cell(i, key, self.tagged.words(&e.path), w, t).into_any_element();
                }
                let text = match key {
                    SCRIPT_COL => self.script_value(&e.path),
                    "kind" => folder::kind(e),
                    "date" => folder::date(e.mtime),
                    _ if e.dir => String::new(),
                    _ => folder::human_size(e.size),
                };
                cell(i, key, text, w, t).into_any_element()
            }))
            .when(self.view == View::Columns, |d| {
                d.children(super::strip::col_end(e.dir, t).map(|c| div().pr_2().child(c)))
            })
            // Its whole name, which a narrow column cuts short. A found item's column has no
            // room for its folder either: there it's the whole path.
            .map(|d| {
                let tip: SharedString = if self.view == View::Columns && self.found.is_some() {
                    self.shown_path(&e_path).into()
                } else {
                    e.name.clone().into()
                };
                d.tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.click_row(i, ev, cx)))
            // A middle click opens a folder in a new tab.
            .when(e_dir, |d| {
                let path = e_path.clone();
                d.on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |_, _, _, cx| cx.emit(PaneEvent::OpenTab(path.clone()))),
                )
            })
            .when(!hug, |d| {
                d.on_drag(self.dragged(i), |d: &Dragged, at, _, cx| {
                    super::drag::start_drag(d, at, cx)
                })
                .drags_out()
            })
            .when(e_dir, |d| {
                let target = e_path.clone();
                d.drag_over::<Dragged>(move |s, _, _, cx| s.bg(theme(cx).selected))
                    .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
                        cx.stop_propagation();
                        this.dropped(d, target.clone(), window, cx)
                    }))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.right_click(Some(i), ev, cx)
                }),
            );
        div()
            .w_full()
            .h(px(row_h()))
            .px(px(ROW_INSET))
            .child(inner)
            .into_any_element()
    }

    pub(super) fn view_list(&mut self, _: &ViewList, _: &mut Window, cx: &mut Context<Self>) {
        self.set_view(View::List, cx);
    }

    pub(super) fn view_thumbs(&mut self, _: &ViewThumbs, _: &mut Window, cx: &mut Context<Self>) {
        self.set_view(View::Thumbs, cx);
    }

    pub(super) fn view_columns(&mut self, _: &ViewColumns, _: &mut Window, cx: &mut Context<Self>) {
        self.set_view(View::Columns, cx);
    }

    pub(super) fn view_code(&mut self, _: &ViewCode, _: &mut Window, cx: &mut Context<Self>) {
        self.set_view(View::Code, cx);
    }

    pub(super) fn toggle_view(&mut self, _: &ToggleView, _: &mut Window, cx: &mut Context<Self>) {
        let next = match self.view {
            View::List => View::Thumbs,
            View::Thumbs => View::Columns,
            View::Columns => View::Code,
            View::Code => View::List,
        };
        self.set_view(next, cx);
    }

    /// Shows the folder as `view`: the status bar's view buttons.
    pub(super) fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.from_view.picked();
        if self.view == view {
            return;
        }
        // A text file the preview showed is the Editor's to show, in its preview tab.
        let previewed = (view == View::Code && self.preview_on && self.selected.len() == 1)
            .then(|| self.chosen().into_iter().next())
            .flatten()
            .filter(|e| !e.dir);
        self.view = view;
        self.focus_next = true;
        if self.view == View::Columns && self.found.is_none() {
            // The columns start at the folder shown, not at the folders it's in.
            self.col_root = Some((self.src.clone(), self.path.clone()));
            self.load(cx);
        } else {
            // What's listed is laid out again, not read again: a search's results stay, in the
            // column view too.
            self.close_zip();
            self.drop_next_col();
            self.rearrange();
        }
        self.read_git(cx);
        if let Some(e) = previewed {
            self.if_text(e, |p, e, cx| p.preview_text(e.path, cx), |_, _, _| {}, cx);
        }
        cx.emit(PaneEvent::Moved);
        cx.notify();
    }

    pub(super) fn toggle_hidden(
        &mut self,
        _: &ToggleHidden,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hidden = !self.hidden;
        self.load(cx);
    }

    /// Asks how much room the device has, once for each device shown.
    pub(super) fn want_space(&mut self, cx: &mut Context<Self>) {
        if self.space_of == self.src {
            return;
        }
        self.space_of = self.src.clone();
        let (dev, src) = (self.dev.clone(), self.src.clone());
        cx.spawn(async move |this, cx| {
            let space = cx
                .background_executor()
                .spawn(async move { dev.space() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.src == src {
                    this.space = space;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The disk at `path`, when it's a drive ("/C:", as Windows' are listed in "/"): its space.
    /// Only in the list: a column or a tile has no room for it.
    pub(super) fn disk_at(&self, path: &str) -> Option<&ferry_core::device::Space> {
        let b = path.as_bytes();
        let drive = b.len() == 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':';
        (drive && self.view == View::List)
            .then(|| {
                self.space
                    .iter()
                    .find(|s| s.path.trim_end_matches('/') == path)
            })
            .flatten()
    }

    /// "12 GB free of 64 GB" for the storage holding the folder shown.
    pub(super) fn free_text(&self) -> Option<String> {
        let inside = |s: &ferry_core::device::Space| {
            !s.path.is_empty()
                && (self.path == s.path
                    || self
                        .path
                        .starts_with(&format!("{}/", s.path.trim_end_matches('/'))))
        };
        let s = self
            .space
            .iter()
            .filter(|s| inside(s))
            .max_by_key(|s| s.path.len())
            .or_else(|| self.space.first())?;
        Some(free_words(s))
    }
}

/// "12 GB free of 64 GB".
pub(super) fn free_words(s: &ferry_core::device::Space) -> String {
    format!(
        "{} free of {}",
        folder::human_size(s.free),
        folder::human_size(s.total)
    )
}
