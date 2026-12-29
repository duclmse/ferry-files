//! The sidebar: favourites, the computer's places, disks, devices, servers, workspaces, sync pairs.

use super::*;
use crate::scrollbar::WheelOnAxis;
use crate::sticky;
use crate::widgets::Named as _;

mod devices;
#[cfg(feature = "fsd")]
mod disk_index;
mod places;
mod saved;
mod searches;
mod servers;
mod tagged;
mod tree;

// Sidebar rows go in by level: a section's heading is level 0, its rows level 1, the folders
// opened under those 2, and so on. A level goes in by a twisty's width, which has the arrow
// drawn in it start where the heading's name, or the icon of the row it's under, does: the arrow
// is smaller than its box. A row with no twisty has its icon there (`side_icon_pl`).
// Rows sit `SIDE_MX` in from the sidebar's edges, where their highlight ends.
pub(in crate::app) const SIDE_MX: f32 = 4.;
const SIDE_TWISTY: f32 = 16.;
const SIDE_GAP: f32 = 6.;

/// A row under one of the sidebar's, and how deep it is.
pub(in crate::app) type SideKid = (usize, gpui::Stateful<gpui::Div>);

/// Where a row of `level` starts, from the sidebar's edge.
pub(in crate::app) fn side_at(level: usize) -> f32 {
    8. + level as f32 * SIDE_TWISTY
}

/// The left padding of a row of `level` (inside its `SIDE_MX` margin).
pub(in crate::app) fn side_pl(level: usize) -> gpui::Pixels {
    px(side_at(level) - SIDE_MX)
}

/// The left padding of a row of `level` that has no twisty: its icon goes where the arrows of
/// the rows beside it are drawn.
pub(in crate::app) fn side_icon_pl(level: usize) -> gpui::Pixels {
    side_pl(level) + px(SIDE_GAP)
}

/// Where a note under a section's rows starts, from the sidebar's edge: under the section's
/// name.
pub(in crate::app) fn side_note_pl() -> gpui::Pixels {
    side_icon_pl(1) + px(SIDE_MX)
}

impl Ferry {
    pub(super) fn go(
        &mut self,
        src: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.files_pane(cx);
        pane.update(cx, |p, cx| p.open_place(&src, path, cx));
        pane.update(cx, |x, cx| x.focus(window, cx));
    }

    /// Where `last` keeps a side's folder on a phone or server: the side, and the device's kind
    /// and serial number, which stay the same across connections.
    pub(super) fn last_key(&self, pane: &Entity<Pane>, src: &str) -> Option<String> {
        let side = self.side_of(pane)?;
        let place = self.place_key(src);
        (!place.is_empty()).then(|| format!("{side}|{place}"))
    }

    /// Shows a phone or server in the active pane: the folder this side was last in there, or
    /// `home` (also when that folder has gone).
    pub(super) fn go_device(&mut self, src: &str, home: String, cx: &mut Context<Self>) {
        let pane = self.files_pane(cx);
        let last = self
            .last_key(&pane, src)
            .and_then(|k| self.last.get(&k))
            // Kept by its name, before devices were kept by serial number.
            .or_else(|| {
                let side = self.side_of(&pane)?;
                let place = self.st.source(Some(src)).ok()?.place();
                self.last.get(&format!("{side}|{place}"))
            })
            .cloned();
        pane.update(cx, |p, cx| match last {
            Some(path) if path != home => {
                // The columns start at the place asked for, the folder it was left in among them.
                let root = if inside(&home, &path) { &home } else { &path };
                p.start_columns(src, root.clone());
                p.go_or(src, path, home, cx)
            }
            _ => p.open_place(src, home, cx),
        });
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut side = div()
            .id("sidebar")
            .role(gpui::Role::Group)
            .aria_label("Sidebar")
            .flex()
            .flex_col()
            .w_full()
            .flex_none()
            .h_full()
            .bg(t.side)
            .pt_1()
            .pb_2()
            .overflow_y_scroll()
            .wheel_on_axis();
        // The palette, on the Mac's, the devices' and the servers' headings.
        let search = |id: &'static str, cx: &mut Context<Self>| -> gpui::AnyElement {
            icon_button(
                id,
                Icon::Search,
                format!(
                    "Command palette ({})",
                    crate::pane::keys("⇧⌘P", "Ctrl+Shift+P")
                ),
                true,
                t,
                cx.listener(|this, _, window, cx| this.open_palette(window, cx)),
            )
            .into_any_element()
        };
        // Looks for phones, disks and servers again: on the Mac's heading and the devices'.
        let look = |id: &'static str, cx: &mut Context<Self>| -> gpui::AnyElement {
            icon_button(
                id,
                Icon::Refresh,
                "Look for devices and disks again",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    let st = this.st.clone();
                    cx.spawn(async move |this, cx| {
                        let found = cx
                            .background_executor()
                            .spawn(async move { (connect::look(&st), connect::connections(&st)) })
                            .await;
                        let _ = this.update(cx, |this, cx| this.found(found.0, found.1, cx));
                    })
                    .detach();
                }),
            )
            .into_any_element()
        };
        let mut buttons: HashMap<&str, gpui::AnyElement> = HashMap::from([
            (
                "tags",
                icon_button(
                    "tag-add",
                    Icon::Plus,
                    "Add a tag to this list",
                    true,
                    t,
                    cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                        this.tag_menu = Some((ev.position(), None));
                        cx.notify();
                    }),
                )
                .into_any_element(),
            ),
            (
                "workspaces",
                icon_button(
                    "ws-save",
                    Icon::Plus,
                    "Save these tabs as a workspace",
                    true,
                    t,
                    cx.listener(|this, _, window, cx| this.ask_workspace_name(window, cx)),
                )
                .into_any_element(),
            ),
            (
                "pc",
                div()
                    .flex()
                    .flex_row()
                    .child(search("palette-mac", cx))
                    .child(look("look-mac", cx))
                    .into_any_element(),
            ),
            (
                "devices",
                div()
                    .flex()
                    .flex_row()
                    .child(search("palette-devices", cx))
                    .child(look("look-devices", cx))
                    .child(icon_button(
                        "wifi",
                        Icon::Wifi,
                        "Connect a phone over Wi-Fi",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.open_wifi(cx)),
                    ))
                    .child(icon_button(
                        "nearby",
                        Icon::Desktop,
                        "Nearby computers: send files to Ferry there, or take them",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.open_nearby(None, cx)),
                    ))
                    .into_any_element(),
            ),
            (
                "servers",
                div()
                    .flex()
                    .flex_row()
                    .child(search("palette-servers", cx))
                    .child(icon_button(
                        "add-server",
                        Icon::Plus,
                        "Add a server: SFTP, SMB share, WebDAV, FTP, S3, Everything or Ferry",
                        true,
                        t,
                        cx.listener(|this, _, window, cx| this.open_form(None, None, window, cx)),
                    ))
                    .into_any_element(),
            ),
        ]);
        let mut bodies = HashMap::from([
            ("favs", self.favs_section(cx)),
            ("workspaces", self.workspaces_section(cx)),
            ("pairs", self.pairs_section(cx)),
            ("searches", self.searches_section(cx)),
            ("tags", self.tags_section(cx)),
            ("pc", self.mac_section(cx)),
            ("devices", self.devices_section(cx)),
            ("servers", self.servers_section(cx)),
        ]);
        let prefs = prefs(cx);
        let mut first = true;
        self.side_held.begin();
        for key in section_order(&prefs.side_order) {
            // Hidden from the headings' menu; Favourites and Sync pairs show once there are some.
            let empty = match key {
                // Something being dragged may be a folder to add: the heading is there for it.
                "favs" => self.favs.is_empty() && !crate::pane::folder_dragging(cx),
                "pairs" => self.pairs.is_empty(),
                "searches" => self.searches.is_empty(),
                _ => false,
            };
            if prefs.side_hidden.contains(key) || empty {
                continue;
            }
            let folded = prefs.side_folded.contains(key);
            let mut head = self.section_head(key, folded, first, buttons.remove(key), cx);
            if key == "favs" {
                head = Self::drops_at(head, crate::app::SideList::Favs, |_, _| 0, cx);
            }
            let body = bodies.remove(key).filter(|_| !folded);
            let body = body.into_iter().map(IntoElement::into_any_element);
            // The line over a heading isn't kept at the top with it.
            let over = px(if first { 0. } else { 1. });
            side = side.child(sticky::under(head, body.collect(), over, &self.side_held));
            first = false;
        }
        // The menus go beside the list, not in it: in a list scrolled down GPUI moves what's
        // drawn over everything up by as much, so they opened at the window's top.
        let side = self.follows_drags(side, cx);
        div()
            .size_full()
            .child(crate::scrollbar::div_with(side, &self.side_held.scroll))
            .children(self.side_menu(cx).map(IntoElement::into_any_element))
            .children(self.place_menu(cx).map(IntoElement::into_any_element))
            .children(self.workspace_menu(cx).map(IntoElement::into_any_element))
            .children(self.pair_menu(cx).map(IntoElement::into_any_element))
            .children(self.search_menu(cx).map(IntoElement::into_any_element))
            .children(self.tag_menu(cx).map(IntoElement::into_any_element))
    }

    /// Whether the sidebar is shown, so what's added to it is seen without a word.
    pub(in crate::app) fn sidebar_in_view(&self, cx: &gpui::App) -> bool {
        self.sidebar_on && self.tool_on(cx) == "files"
    }

    /// Shows the sidebar's section `key`, hidden or folded before.
    pub(in crate::app) fn unfold_side(&mut self, key: &str, cx: &mut Context<Self>) {
        let mut p = prefs(cx);
        if p.side_hidden.remove(key) | p.side_folded.remove(key) {
            cx.set_global(p);
        }
    }

    /// Folds a section away, or shows it.
    fn fold_side(&mut self, key: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let mut p = prefs(cx);
        if !p.side_folded.remove(key) {
            p.side_folded.insert(key.to_string());
            if key == "workspaces" {
                self.cancel_workspace_name(window, cx);
            }
        }
        cx.set_global(p);
        self.remember(cx);
        cx.notify();
    }

    /// A section's heading: its name, which folds the section away, and its buttons, under a
    /// line unless it's the `first`. Dragged onto another heading it goes there; right-clicked,
    /// it gives the sections' menu.
    fn section_head(
        &self,
        key: &'static str,
        folded: bool,
        first: bool,
        buttons: Option<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = theme(cx);
        let title: SharedString = SECTIONS
            .iter()
            .find(|s| s.0 == key)
            .map_or("", |s| s.1)
            .into();
        div()
            .id((
                "section",
                SECTIONS.iter().position(|s| s.0 == key).unwrap_or(0),
            ))
            .flex()
            .flex_row()
            .items_center()
            .mx(px(SIDE_MX))
            .debug_selector(move || format!("side-head-{key}"))
            .when(!first, |d| d.mt_1().border_t_1().border_color(t.line))
            .child(
                fold_title(
                    (
                        "fold",
                        SECTIONS.iter().position(|s| s.0 == key).unwrap_or(0),
                    ),
                    title.clone(),
                    folded,
                    t,
                )
                .on_click(cx.listener(move |this, _, window, cx| this.fold_side(key, window, cx)))
                // A screen reader's press is otherwise a click on the middle, where the buttons
                // may lie.
                .on_a11y_action(gpui::accesskit::Action::Click, {
                    let me = cx.entity().downgrade();
                    move |_, window, cx| {
                        let _ = me.update(cx, |this, cx| this.fold_side(key, window, cx));
                    }
                }),
            )
            .relative()
            .group(SharedString::from(format!("section-{key}")))
            .children(buttons.map(|b| {
                // A click on a button isn't one on the heading under it.
                on_hover(format!("section-{key}"), b, t)
                    .debug_selector(move || format!("head-buttons-{key}"))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            }))
            // Folders from a list dropped on Favourites' heading are added to it, at the top, as a
            // favourite dragged there goes; while it's folded the heading shows it takes them.
            .when(key == "favs", |d| {
                d.drag_over::<crate::pane::Dragged>(move |s, _, _, cx| {
                    if folded { s.bg(theme(cx).selected) } else { s }
                })
                .on_drop(cx.listener(|this, d: &crate::pane::Dragged, _, cx| this.add_favs(d, cx)))
                .on_drop(cx.listener(
                    |this, d: &crate::app::DraggedRow, _, cx| {
                        if d.0 == crate::app::SideList::Favs {
                            let at = this.dropped_at(d.0).unwrap_or(0);
                            this.put_row(d.0, d.1, at, cx);
                        }
                    },
                ))
            })
            .on_drag(
                DraggedSection(key, title),
                |d: &DraggedSection, at, _, cx| crate::widgets::near_pointer(d.clone(), at, cx),
            )
            .drag_over::<DraggedSection>(move |s, _, _, cx| {
                s.border_t_2().border_color(theme(cx).accent)
            })
            .on_drop(cx.listener(move |this, d: &DraggedSection, _, cx| {
                let mut p = prefs(cx);
                p.side_order = moved_section(&section_order(&p.side_order), d.0, key)
                    .into_iter()
                    .map(String::from)
                    .collect();
                cx.set_global(p);
                this.remember(cx);
                cx.notify();
            }))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    this.side_menu = Some(ev.position);
                    cx.notify();
                }),
            )
    }

    /// The headings' menu: ✓ beside each section shown, and Show all sections.
    fn side_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.side_menu?;
        let t = theme(cx);
        let hidden = crate::settings::prefs_ref(cx).side_hidden.clone();
        let mut m = crate::widgets::menu_box(t);
        for (i, (key, title)) in SECTIONS.iter().enumerate() {
            let key = *key;
            m = m.child(crate::widgets::menu_item(
                ("side-sec", i),
                if hidden.contains(key) {
                    Icon::Blank
                } else {
                    Icon::Check
                },
                *title,
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    let mut p = prefs(cx);
                    if !p.side_hidden.remove(key) {
                        p.side_hidden.insert(key.to_string());
                        if key == "workspaces" {
                            this.cancel_workspace_name(window, cx);
                        }
                    }
                    cx.set_global(p);
                    this.side_menu = None;
                    this.remember(cx);
                    cx.notify();
                }),
            ));
        }
        m = m.child(crate::widgets::menu_item(
            "side-all",
            Icon::Blank,
            "Show all sections",
            "",
            !hidden.is_empty(),
            t,
            cx.listener(|this, _, _, cx| {
                let mut p = prefs(cx);
                p.side_hidden.clear();
                cx.set_global(p);
                this.side_menu = None;
                this.remember(cx);
                cx.notify();
            }),
        ));
        let follow = crate::settings::prefs_ref(cx).follow_folder;
        m = m
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "side-follow",
                if follow { Icon::Check } else { Icon::Blank },
                "Show the current folder",
                "",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    let mut p = prefs(cx);
                    p.follow_folder = !p.follow_folder;
                    cx.set_global(p);
                    this.side_menu = None;
                    this.remember(cx);
                    this.side_follow(cx);
                    cx.notify();
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("side-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.side_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }
}

/// A section heading's name, after its twisty: clicked, it folds the section away or shows it.
pub(in crate::app) fn fold_title(
    id: impl Into<gpui::ElementId>,
    title: SharedString,
    folded: bool,
    t: crate::theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    let tip = if folded {
        "Show this section"
    } else {
        "Fold this section away"
    };
    div()
        .id(id)
        .fold_named(title.clone(), !folded)
        .flex_1()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(SIDE_GAP))
        .pl(px(side_at(0) - SIDE_MX))
        .py_1p5()
        .text_sm()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(t.text)
        .child(
            div()
                .size(px(SIDE_TWISTY))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(crate::widgets::sized_icon(
                    if folded { Icon::Right } else { Icon::Down },
                    12.,
                    t.subtle,
                )),
        )
        .child(div().truncate().child(title))
        .tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
}

/// Shown only while the pointer is over `group`, a `relative` row on the sidebar, over that
/// row's right end (`widgets::hover_over`), so the row's text keeps all its room.
pub(in crate::app) fn on_hover(
    group: impl Into<SharedString>,
    button: impl IntoElement,
    t: crate::theme::Theme,
) -> gpui::Div {
    crate::widgets::hover_over(group, t.side, None, button)
}

/// A favourite as it's kept: a folder of the computer's by its path, one on a phone or server as
/// "key|path", by the device's `key` (its kind and serial number or address), as sync pairs
/// keep it, so it's found again however the device is connected next.
pub(in crate::app) fn fav_of(key: &str, path: &str) -> String {
    if key == "pc" {
        path.to_string()
    } else {
        format!("{key}|{path}")
    }
}

/// The favourites on the computer, for the open and save dialogs, which show only its folders.
pub(in crate::app) fn pc_favs(favs: &[String]) -> Vec<String> {
    favs.iter()
        .filter(|f| fav_parts(f).0 == "pc")
        .cloned()
        .collect()
}

/// A favourite's device key and path. The computer's paths start with "/" (on Windows too).
pub(in crate::app) fn fav_parts(fav: &str) -> (&str, &str) {
    match fav.split_once('|') {
        Some((key, path)) if !fav.starts_with('/') => (key, path),
        _ => ("pc", fav),
    }
}

/// Where something dragged in a list goes: a bar between its rows, as wide as their highlight.
/// It's laid over the row below it (or under the last row), so nothing moves as it shows.
fn drop_bar(t: crate::theme::Theme) -> gpui::Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(-1.))
        .h(px(2.))
        .rounded(px(1.))
        .bg(t.accent)
}

/// Whether a connection is a phone's (or a camera's): Devices shows those.
pub(in crate::app) fn is_phone(i: &Info) -> bool {
    matches!(i.transport, "adb" | "mtp" | "iphone")
}

/// Whether what's dragged (row or folder) is put in `list` by dropping it there.
fn takes(list: crate::app::SideList, row: Option<&crate::app::DraggedRow>, cx: &gpui::App) -> bool {
    match row {
        Some(r) => r.0 == list,
        None => list == crate::app::SideList::Favs && crate::pane::folder_dragging(cx),
    }
}

impl Ferry {
    /// Where the bar is in `list`, while something is dragged.
    pub(in crate::app) fn drop_at(
        &self,
        list: crate::app::SideList,
        cx: &gpui::App,
    ) -> Option<usize> {
        self.side_drop
            .filter(|(l, _)| *l == list && cx.has_active_drag())
            .map(|(_, at)| at)
    }

    /// Where the bar was in `list` as something was dropped (GPUI ends the drag before it's
    /// dropped), forgetting it.
    pub(in crate::app) fn dropped_at(&mut self, list: crate::app::SideList) -> Option<usize> {
        self.side_drop
            .take()
            .filter(|(l, _)| *l == list)
            .map(|(_, at)| at)
    }

    /// The keys of the rows of `list` (kept in `Prefs::side_rows`) as they come, before they're
    /// put in order: the computer's home folder and disks by path, phones by `place_key`.
    pub(in crate::app) fn natural_keys(&self, list: crate::app::SideList) -> Vec<String> {
        use crate::app::SideList;
        match list {
            SideList::Computer => {
                let home = crate::places::home();
                self.places
                    .iter()
                    .filter(|p| p.path == home)
                    .map(|p| p.path.clone())
                    .chain(self.devices.clouds.iter().map(|(_, p)| p.clone()))
                    .chain(self.devices.drives.iter().map(|(_, p)| p.clone()))
                    .chain(self.offline.iter().map(|d| d.path.clone()))
                    .collect()
            }
            SideList::Devices => self
                .conns
                .iter()
                .filter(|i| is_phone(i))
                .map(|i| self.place_key(&i.id))
                .collect(),
            _ => vec![],
        }
    }

    /// The places, in `natural_keys`, of the rows of `list` in the order shown.
    pub(in crate::app) fn row_order(
        &self,
        list: crate::app::SideList,
        cx: &gpui::App,
    ) -> Vec<usize> {
        let stored = crate::settings::prefs_ref(cx)
            .side_rows
            .get(list.rows_key())
            .cloned()
            .unwrap_or_default();
        crate::app::in_order(&self.natural_keys(list), &stored)
    }

    /// The keys of the rows of `list` in the order shown.
    fn side_keys(&self, list: crate::app::SideList, cx: &gpui::App) -> Vec<String> {
        let keys = self.natural_keys(list);
        self.row_order(list, cx)
            .into_iter()
            .map(|i| keys[i].clone())
            .collect()
    }

    /// The pointer moved with something dragged: the place is found again, from nowhere, by
    /// the lists and rows under it (their handlers run after this one, the sidebar's), and the
    /// sidebar drawn again only when it changed.
    fn side_drag_moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.side_drop.take();
        cx.defer_in(window, move |this, _, cx| {
            if this.side_drop != before {
                cx.notify();
            }
        });
    }

    /// The sidebar, following what's dragged over it to show where it would go.
    pub(in crate::app) fn follows_drags(
        &self,
        side: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        side.on_drag_move(cx.listener(
            |this, _: &gpui::DragMoveEvent<crate::app::DraggedRow>, window, cx| {
                this.side_drag_moved(window, cx)
            },
        ))
        .on_drag_move(cx.listener(
            |this, _: &gpui::DragMoveEvent<crate::pane::Dragged>, window, cx| {
                this.side_drag_moved(window, cx)
            },
        ))
    }

    /// `el` puts what's dragged over it in `list` at `place`: given the bounds of `el` and the
    /// pointer, the place.
    fn drops_at(
        el: gpui::Stateful<gpui::Div>,
        list: crate::app::SideList,
        place: impl Fn(gpui::Bounds<gpui::Pixels>, gpui::Point<gpui::Pixels>) -> usize + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let p2 = place.clone();
        el.on_drag_move(cx.listener(
            move |this, e: &gpui::DragMoveEvent<crate::app::DraggedRow>, _, cx| {
                if e.bounds.contains(&e.event.position) && takes(list, Some(e.drag(cx)), cx) {
                    this.side_drop = Some((list, place(e.bounds, e.event.position)));
                }
            },
        ))
        .on_drag_move(cx.listener(
            move |this, e: &gpui::DragMoveEvent<crate::pane::Dragged>, _, cx| {
                if e.bounds.contains(&e.event.position) && takes(list, None, cx) {
                    this.side_drop = Some((list, p2(e.bounds, e.event.position)));
                }
            },
        ))
    }

    /// `body`, the rows of `list` (`len` of them), made a place to drop its rows: anywhere in it
    /// but on a row, after the last; on a row, as `reorderable` says. The bar after the last row
    /// goes at `body`'s end, so call this before adding what comes under the rows.
    pub(in crate::app) fn drop_list(
        &self,
        body: gpui::Div,
        list: crate::app::SideList,
        len: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = theme(cx);
        let end = (self.drop_at(list, cx) == Some(len)).then(|| {
            div()
                .relative()
                .h(px(0.))
                .mx(px(SIDE_MX))
                .child(drop_bar(t))
        });
        let body = body
            .id(SharedString::from(format!("{list:?}-list")))
            .children(end)
            .on_drop(cx.listener(move |this, d: &crate::app::DraggedRow, _, cx| {
                if d.0 == list {
                    let at = this.dropped_at(list).unwrap_or(len);
                    this.put_row(list, d.1, at, cx);
                }
            }));
        Self::drops_at(body, list, move |_, _| len, cx)
    }

    /// `row` (row `i` of `list`, named `name`) made to be put in another place by dragging it
    /// along the list: over a row's upper half it goes before that row, over its lower half
    /// after it (before it still when `rows_under`: folders opened under it, which the place
    /// after it is under). A bar shows where.
    pub(in crate::app) fn reorderable(
        &self,
        row: gpui::Stateful<gpui::Div>,
        list: crate::app::SideList,
        i: usize,
        name: SharedString,
        rows_under: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use crate::app::DraggedRow;
        let t = theme(cx);
        let bar = (self.drop_at(list, cx) == Some(i)).then(|| drop_bar(t));
        let el = div()
            .id(SharedString::from(format!("{list:?}-drop-{i}")))
            .relative()
            .mx(px(SIDE_MX))
            .child(row.mx(px(0.)))
            .children(bar)
            .on_drag(DraggedRow(list, i, name), |d: &DraggedRow, at, _, cx| {
                crate::widgets::near_pointer(d.clone(), at, cx)
            });
        Self::drops_at(
            el,
            list,
            move |b, at| {
                if !rows_under && at.y > b.center().y {
                    i + 1
                } else {
                    i
                }
            },
            cx,
        )
    }

    /// `row`, under row `i` of `list` (a folder opened under it): what's dragged over it goes
    /// after row `i`, where a bar shows under the last of them. Its own bar, when it's the first
    /// row of the next, shows over the row after these.
    pub(in crate::app) fn under_row(
        row: gpui::Stateful<gpui::Div>,
        list: crate::app::SideList,
        i: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        Self::drops_at(row, list, move |_, _| i + 1, cx)
    }

    /// `row`, row `i` of `list` as `reorderable` made it, with `kids` under it (`side_kids`),
    /// each open folder staying at the top while what's in it scrolls.
    pub(in crate::app) fn with_kids(
        &self,
        row: gpui::Stateful<gpui::Div>,
        kids: Vec<SideKid>,
        list: crate::app::SideList,
        i: usize,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let kids = kids
            .into_iter()
            .map(|(depth, k)| (depth, Self::under_row(k, list, i, cx).into_any_element()))
            .collect();
        let held = &self.side_held;
        sticky::under(row, sticky::nest(kids, held), px(0.), held)
    }

    /// Puts row `from` of `list` at place `at`, and keeps the order.
    fn put_row(
        &mut self,
        list: crate::app::SideList,
        from: usize,
        at: usize,
        cx: &mut Context<Self>,
    ) {
        use crate::app::{SideList, moved_to};
        let done = match list {
            SideList::Favs => moved_to(&mut self.favs, from, at),
            SideList::Workspaces => moved_to(&mut self.workspaces, from, at),
            SideList::Pairs => moved_to(&mut self.pairs, from, at),
            SideList::Searches => moved_to(&mut self.searches, from, at),
            SideList::Servers => {
                let done = moved_to(&mut self.servers, from, at);
                if done
                    && let Err(e) = ferry_core::servers::conns::save(
                        &ferry_core::servers::conns::file(),
                        &self.servers,
                    )
                {
                    self.note = Some((e, true));
                }
                done
            }
            SideList::Computer | SideList::Devices => {
                let shown = self.side_keys(list, cx);
                let mut p = prefs(cx);
                let stored = p
                    .side_rows
                    .get(list.rows_key())
                    .cloned()
                    .unwrap_or_default();
                match crate::app::rows_moved(&shown, &stored, from, at) {
                    Some(v) => {
                        p.side_rows.insert(list.rows_key().into(), v);
                        cx.set_global(p);
                        true
                    }
                    None => false,
                }
            }
        };
        if done {
            self.remember(cx);
        }
        cx.notify();
    }
}

/// `row` with `buttons` at its right end, inside its highlight and shown only while the pointer
/// is over it. They lie over the name's end rather than take room from it (GPUI can't switch
/// `display` on hover: the element would be painted without being laid out). A press on them
/// isn't the row's click.
pub(in crate::app) fn row_buttons(
    row: gpui::Stateful<gpui::Div>,
    group: impl Into<SharedString>,
    buttons: impl IntoElement,
    t: crate::theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    let group = group.into();
    row.relative().group(group.clone()).child(
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .opacity(0.)
            .group_hover(group, |s| s.opacity(1.))
            // The row's hover wash over the sidebar, so the name's end is covered.
            .bg(t.side)
            .rounded_r(crate::theme::size::r8())
            .child(
                div()
                    .h_full()
                    .pl_1()
                    .pr_0p5()
                    .flex()
                    .flex_row()
                    .items_center()
                    .bg(t.hover)
                    .rounded_r(crate::theme::size::r8())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(buttons),
            ),
    )
}
