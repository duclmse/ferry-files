//! The sidebar's rows, and folders opening out under them as a tree.

use super::*;

/// A row's name with `badge` right after it, filling the row: a long name is cut short, the
/// badge never is.
pub(super) fn badged(name: gpui::Div, badge: impl IntoElement) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap_1p5()
        .child(name.min_w_0().truncate())
        .child(badge)
}

impl Ferry {
    /// A row of the sidebar that opens its folder in the active pane (a phone or server's at
    /// `depth` 0: where that side was last in it). In a `tree`, an arrow before it shows the
    /// folders in it.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn side_item(
        &self,
        id: SharedString,
        i: Icon,
        name: String,
        src: String,
        path: String,
        depth: usize,
        tree: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        self.side_item_with(id, i, name, src, path, depth, tree, None, None, &[], cx)
    }

    /// The same, with `fold` in the twisty's place: a phone's arrow folding its folders away,
    /// and `badge` right after the name. `over`: the paths of the folders joined with it on its
    /// row, the outermost first.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn side_item_with(
        &self,
        id: SharedString,
        i: Icon,
        name: String,
        src: String,
        path: String,
        depth: usize,
        tree: bool,
        fold: Option<gpui::AnyElement>,
        mut badge: Option<gpui::AnyElement>,
        over: &[String],
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = theme(cx);
        let here = {
            let p = self.active_pane().read(cx);
            p.src == src && (p.path == path || over.contains(&p.path))
        } && !(depth == 0 && self.place_row_of(&src, &path));
        let renaming = self
            .side_rename
            .as_ref()
            .filter(|(row, _, _)| *row == id)
            .map(|(_, f, _)| f.clone());
        let twisty = tree.then(|| {
            let state = self.side_open.get(&(src.clone(), path.clone()));
            // Nothing to show under it once listed and empty.
            let empty = matches!(state, Some(Some(k)) if k.dirs.is_empty());
            if empty && over.is_empty() {
                return div().size(px(SIDE_TWISTY)).flex_none().into_any_element();
            }
            // Once it's open, the arrow closes the folders joined with it too.
            let p = over.first().filter(|_| state.is_some()).unwrap_or(&path);
            let (s, p) = (src.clone(), p.clone());
            Self::twisty(
                SharedString::from(format!("{id}-fold")),
                state.is_some(),
                t,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.side_toggle(s.clone(), p.clone(), cx);
                }),
            )
            .into_any_element()
        });
        let lead = fold.or(twisty);
        div()
            .id(id.clone())
            .button_named(name.clone())
            .aria_selected(here)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(SIDE_GAP))
            .mx(px(SIDE_MX))
            // A section's rows are its level 1; `depth` counts the folders opened under them.
            .pl(if lead.is_some() {
                side_pl(depth + 1)
            } else {
                side_icon_pl(depth + 1)
            })
            .pr_2()
            .h(px(crate::theme::size::row()))
            .rounded(crate::theme::size::r8())
            .when(here, |d| d.bg(t.selected))
            .when(!here, |d| {
                d.hover(|s| s.bg(t.hover)).active(|s| s.bg(t.hover_strong))
            })
            .children(lead)
            .child(icon(i, if here { t.accent } else { t.muted }))
            .child(match renaming {
                // Pressing in the field places the caret; it doesn't open the folder.
                Some(f) => crate::text_field::in_row(f)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .into_any_element(),
                None => match badge.take() {
                    Some(b) => badged(div().child(name), b).into_any_element(),
                    None if over.is_empty() => {
                        div().flex_1().truncate().child(name).into_any_element()
                    }
                    // Each folder joined on the row has a menu of its own.
                    None => {
                        let me = cx.entity().downgrade();
                        let (row, src, over) = (id.clone(), src.clone(), over.to_vec());
                        let names = over.iter().map(|p| basename(p).to_string()).collect();
                        let name = div().flex_1().min_w_0().truncate().child(name);
                        crate::widgets::joined_name(name, names, None, t, move |k, ev, _, cx| {
                            let path = over[k].clone();
                            let _ = me.update(cx, |this, cx| {
                                this.side_menu = None;
                                this.open_place_menu(
                                    ev.position,
                                    row.clone(),
                                    src.clone(),
                                    path,
                                    cx,
                                );
                            });
                        })
                        .flex_1()
                        .into_any_element()
                    }
                },
            })
            // Being renamed, the field fills the row up to it.
            .children(badge)
            .on_mouse_down(gpui::MouseButton::Right, {
                let (row, src, path) = (id.clone(), src.clone(), path.clone());
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.side_menu = None;
                    this.open_place_menu(ev.position, row.clone(), src.clone(), path.clone(), cx);
                })
            })
            // Items dragged from a list drop into it; folders onto Favourites are added there.
            .drag_over::<crate::pane::Dragged>(move |s, _, _, cx| s.bg(theme(cx).selected))
            .on_drop({
                let (row, src, path) = (id.clone(), src.clone(), path.clone());
                cx.listener(move |this, d: &crate::pane::Dragged, window, cx| {
                    if super::places::fav_row_adds(&row, d) {
                        this.add_favs(d, cx)
                    } else {
                        this.side_drop(d, src.clone(), path.clone(), window, cx)
                    }
                })
            })
            // A middle click opens the folder in a new tab.
            .on_mouse_up(gpui::MouseButton::Middle, {
                let (src, path) = (src.clone(), path.clone());
                cx.listener(move |this, _, window, cx| {
                    this.open_tab(Some((src.clone(), path.clone())), window, cx);
                })
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                // A phone or server: where this side was last in it.
                if depth == 0 && src != "pc" {
                    this.go_device(&src, path.clone(), cx);
                    this.active_pane().update(cx, |x, cx| x.focus(window, cx));
                } else {
                    this.go(src.clone(), path.clone(), window, cx)
                }
            }))
    }

    /// Whether `path` is one of phone or server `src`'s places, which has a row of its own
    /// under the device's: that row is the one highlighted, not the device's, whose folder
    /// (fsd's first place, a phone's storage) can be the same.
    fn place_row_of(&self, src: &str, path: &str) -> bool {
        src != "pc"
            && self
                .conns
                .iter()
                .find(|c| c.id == src)
                .is_some_and(|c| c.quick_dirs.iter().any(|(_, d)| d == path))
    }

    /// The arrow before a row that shows or hides what's under it.
    pub(in crate::app) fn twisty(
        id: SharedString,
        open: bool,
        t: crate::theme::Theme,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let tip = if open { "Hide folders" } else { "Show folders" };
        div()
            .id(id)
            .fold_named(tip, open)
            .size(px(SIDE_TWISTY))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(crate::theme::size::r4())
            .child(crate::widgets::sized_icon(
                if open { Icon::Down } else { Icon::Right },
                12.,
                t.subtle,
            ))
            .hover(|s| s.bg(t.hover_strong))
            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
            .on_click(on_click)
    }

    /// The arrow before a phone or server that folds its places away under its name, remembered as
    /// `key` (or as `old`, a key it was kept by before).
    pub(in crate::app) fn places_twisty(
        id: SharedString,
        key: String,
        old: Option<String>,
        folded: bool,
        t: crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        Self::twisty(
            id,
            !folded,
            t,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let mut p = prefs(cx);
                let was = old.as_ref().is_some_and(|o| p.side_folded.remove(o));
                if !p.side_folded.remove(&key) && !was {
                    p.side_folded.insert(key.clone());
                }
                cx.set_global(p);
                this.remember(cx);
                cx.notify();
            }),
        )
    }

    /// Items dropped on a sidebar folder: moved on the same device, else copied, with the
    /// list's keys for copying or moving instead.
    pub(in crate::app) fn side_drop(
        &mut self,
        d: &crate::pane::Dragged,
        src: String,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Not into one of the dragged folders, nor into the folder they're already in.
        if d.src == src
            && d.paths
                .iter()
                .any(|p| dir == *p || dir.starts_with(&format!("{p}/")) || dirname(p) == dir)
        {
            return;
        }
        let m = window.modifiers();
        let (copy, mv) = if cfg!(target_os = "macos") {
            (m.alt, m.platform)
        } else {
            (m.control, m.shift)
        };
        let moving = !copy && (mv || d.src == src);
        let to = self.active_pane();
        self.transfer_with(
            d.src.clone(),
            d.paths.clone(),
            to,
            Some((src, dir)),
            moving,
            false,
            cx,
        );
    }

    /// The rows under an open sidebar folder, and under those open in it, and so on down.
    pub(in crate::app) fn side_kids(
        &self,
        id: &str,
        src: &str,
        path: &str,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<SideKid> {
        let mut out = vec![];
        let Some(Some(kids)) = self.side_open.get(&(src.to_string(), path.to_string())) else {
            return out;
        };
        for (name, p) in &kids.dirs {
            let (mut label, mut shown, mut p) = (name.clone(), name.clone(), p.clone());
            let mut over = vec![];
            while over.len() < 32
                && let Some(Some(k)) = self.side_open.get(&(src.to_string(), p.clone()))
                && let Some((name, only)) = k.only()
            {
                label = format!("{label}/{name}");
                shown = shown + crate::folder::BETWEEN + name;
                over.push(std::mem::replace(&mut p, only.clone()));
            }
            let row = format!("{id}/{label}");
            let item = self.side_item_with(
                row.clone().into(),
                Icon::Folder,
                shown,
                src.into(),
                p.clone(),
                depth + 1,
                true,
                None,
                None,
                &over,
                cx,
            );
            out.push((depth + 1, item));
            out.extend(self.side_kids(&row, src, &p, depth + 1, cx));
        }
        out
    }

    /// Opens a sidebar folder, listing the folders in it, or closes it.
    pub(in crate::app) fn side_toggle(
        &mut self,
        src: String,
        path: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .side_open
            .remove(&(src.clone(), path.clone()))
            .is_none()
        {
            self.side_read(src, path, true, cx);
        }
        cx.notify();
    }

    /// Lists the folders in a sidebar folder in the background, by name; one that can't be
    /// listed shows nothing under it.
    pub(in crate::app) fn side_list(&mut self, src: String, path: String, cx: &mut Context<Self>) {
        self.side_read(src, path, false, cx);
    }

    /// The same; with `down`, one whose only item is a folder is opened down to where there's
    /// more than one, all on its row.
    fn side_read(&mut self, src: String, path: String, down: bool, cx: &mut Context<Self>) {
        let Ok(dev) = self.st.source(Some(&src)) else {
            return;
        };
        self.side_open.insert((src.clone(), path.clone()), None);
        let hidden = prefs(cx).hidden;
        cx.spawn(async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_executor()
                    .spawn(async move {
                        let read = |p: &str| crate::folder::read_with(&dev, p, hidden);
                        if down {
                            crate::folder::read_down(&path, read)
                        } else {
                            Ok(vec![(path.clone(), read(&path)?)])
                        }
                    })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                let key = (src.clone(), path.clone());
                // Closed meanwhile.
                if !matches!(this.side_open.get(&key), Some(None)) {
                    return;
                }
                for (p, es) in read.unwrap_or_else(|_: String| vec![(path, vec![])]) {
                    let folders = super::SideFolders::of(es);
                    this.side_open.insert((src.clone(), p), Some(folders));
                }
                this.side_follow(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Showing the current folder: opens the sidebar's folders the active pane is inside (never
    /// closing any for that), down to it as each is listed.
    pub(in crate::app) fn side_follow(&mut self, cx: &mut Context<Self>) {
        if !prefs(cx).follow_folder {
            return;
        }
        let (src, cwd) = {
            let p = self.active_pane().read(cx);
            (p.src.clone(), p.path.clone())
        };
        let mut shown: Vec<String> = self
            .side_open
            .iter()
            .filter(|((s, _), _)| *s == src)
            .flat_map(|(_, k)| k.iter().flat_map(|k| &k.dirs).map(|(_, p)| p.clone()))
            .collect();
        if src == "pc" {
            shown.extend(self.favs.iter().cloned());
            shown.extend(self.places.iter().map(|p| p.path.clone()));
            shown.extend(self.devices.clouds.iter().map(|d| d.1.clone()));
            shown.extend(self.devices.drives.iter().map(|d| d.1.clone()));
        } else {
            for i in self.conns.iter().filter(|c| c.id == src) {
                shown.extend(i.quick_dirs.iter().map(|d| d.1.clone()));
            }
        }
        for p in shown {
            if inside(&p, &cwd) && !self.side_open.contains_key(&(src.clone(), p.clone())) {
                self.side_list(src.clone(), p, cx);
            }
        }
    }
}
