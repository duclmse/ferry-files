//! The sidebar: favourites, the computer's places, disks, devices, servers, workspaces, sync pairs.

use super::*;

mod devices;
mod places;
mod saved;
mod servers;
mod tree;

// Sidebar rows go in by level: a section's heading is level 0, its rows level 1, the folders
// opened under those 2, and so on. Each row has room for a twisty first (empty when nothing
// opens under it), then its icon and name, so rows of a level line up whether they open or not.
// Rows sit `SIDE_MX` in from the sidebar's edges, where their highlight ends.
pub(in crate::app) const SIDE_MX: f32 = 4.;
const SIDE_STEP: f32 = 16.;
const SIDE_TWISTY: f32 = 16.;
const SIDE_GAP: f32 = 6.;

/// Where a row of `level` starts, from the sidebar's edge: its twisty's room.
fn side_at(level: usize) -> f32 {
    8. + level as f32 * SIDE_STEP
}

/// The left padding of a row of `level` (inside its `SIDE_MX` margin), to its twisty's room.
pub(in crate::app) fn side_pl(level: usize) -> gpui::Pixels {
    px(side_at(level) - SIDE_MX)
}

/// The left padding of a row of `level` with no twisty's room, so its icon lines up.
pub(in crate::app) fn side_icon_pl(level: usize) -> gpui::Pixels {
    px(side_at(level) + SIDE_TWISTY + SIDE_GAP - SIDE_MX)
}

/// Where a note under a section's rows starts, from the sidebar's edge: under the section's
/// name.
pub(in crate::app) fn side_note_pl() -> gpui::Pixels {
    px(side_at(0) + SIDE_TWISTY + SIDE_GAP)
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
        pane.read(cx).focus(window);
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
            .flex()
            .flex_col()
            .w_full()
            .flex_none()
            .h_full()
            .bg(t.side)
            .pt_1()
            .pb_2()
            .overflow_y_scroll();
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
                        "Add a server: SFTP, SMB share, WebDAV, FTP, S3, Everything or fsd",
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
            ("pc", self.mac_section(cx)),
            ("devices", self.devices_section(cx)),
            ("servers", self.servers_section(cx)),
        ]);
        let prefs = prefs(cx);
        let mut first = true;
        for key in section_order(&prefs.side_order) {
            // Hidden from the headings' menu; Favourites and Sync pairs show once there are some.
            let empty = match key {
                // Something being dragged may be a folder to add: the heading is there for it.
                "favs" => self.favs.is_empty() && !crate::pane::folder_dragging(cx),
                "pairs" => self.pairs.is_empty(),
                _ => false,
            };
            if prefs.side_hidden.contains(key) || empty {
                continue;
            }
            let folded = prefs.side_folded.contains(key);
            side = side.child(self.section_head(key, folded, first, buttons.remove(key), cx));
            first = false;
            if let Some(body) = bodies.remove(key).filter(|_| !folded) {
                side = side.child(body);
            }
        }
        // The menus go beside the list, not in it: in a list scrolled down GPUI moves what's
        // drawn over everything up by as much, so they opened at the window's top.
        div()
            .size_full()
            .child(crate::scrollbar::div(side))
            .children(self.side_menu(cx).map(IntoElement::into_any_element))
            .children(self.place_menu(cx).map(IntoElement::into_any_element))
            .children(self.workspace_menu(cx).map(IntoElement::into_any_element))
            .children(self.pair_menu(cx).map(IntoElement::into_any_element))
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
    ) -> impl IntoElement {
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    let mut p = prefs(cx);
                    if !p.side_folded.remove(key) {
                        p.side_folded.insert(key.to_string());
                        if key == "workspaces" {
                            this.cancel_workspace_name(window, cx);
                        }
                    }
                    cx.set_global(p);
                    this.remember(cx);
                    cx.notify();
                })),
            )
            .relative()
            .group(SharedString::from(format!("section-{key}")))
            .children(buttons.map(|b| on_hover(format!("section-{key}"), b, t)))
            // Folders from a list dropped on Favourites' heading are added to it.
            .when(key == "favs", |d| {
                d.drag_over::<crate::pane::Dragged>(|s, _, _, cx| s.bg(theme(cx).selected))
                    .on_drop(
                        cx.listener(|this, d: &crate::pane::Dragged, _, cx| this.add_favs(d, cx)),
                    )
            })
            .on_drag(
                DraggedSection(key, title),
                |d: &DraggedSection, _, _, cx| cx.new(|_| d.clone()),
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
        m = m
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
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
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("side-menu")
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

/// `row` (row `i` of `list`, named `name`) made to be put in another place by dragging it
/// onto another of the list's rows, where it takes that one's place: a straight line shows on
/// the side it lands (below the row going down the list, above it going up). The line is on a
/// plain box around the row, not the row, whose round corners would bend it, and as wide as
/// its highlight (the row's side margins are the box's); it's pulled over the neighbour by as
/// much, so nothing moves.
pub(in crate::app) fn reorderable(
    row: gpui::Stateful<gpui::Div>,
    list: crate::app::SideList,
    i: usize,
    name: SharedString,
    cx: &mut Context<Ferry>,
) -> gpui::Stateful<gpui::Div> {
    use crate::app::DraggedRow;
    div()
        .id(SharedString::from(format!("{list:?}-drop-{i}")))
        .mx(px(SIDE_MX))
        .child(row.mx(px(0.)))
        .on_drag(DraggedRow(list, i, name), |d: &DraggedRow, _, _, cx| {
            cx.new(|_| d.clone())
        })
        .drag_over::<DraggedRow>(move |s, d, _, cx| {
            let c = theme(cx).accent;
            match (d.0 == list, d.1.cmp(&i)) {
                (true, std::cmp::Ordering::Less) => s.border_b_2().mb(px(-2.)).border_color(c),
                (true, std::cmp::Ordering::Greater) => s.border_t_2().mt(px(-2.)).border_color(c),
                _ => s,
            }
        })
        .on_drop(cx.listener(move |this, d: &DraggedRow, _, cx| {
            if d.0 != list {
                return;
            }
            let done = match list {
                crate::app::SideList::Favs => crate::app::moved(&mut this.favs, d.1, i),
                crate::app::SideList::Workspaces => crate::app::moved(&mut this.workspaces, d.1, i),
                crate::app::SideList::Pairs => crate::app::moved(&mut this.pairs, d.1, i),
            };
            if done {
                this.remember(cx);
                cx.notify();
            }
        }))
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
