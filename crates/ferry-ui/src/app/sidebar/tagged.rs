//! The sidebar's tags: each finds the computer's files that have it, with Spotlight.

use super::*;
use ferry_core::files::tags::{self, Tag};
use std::collections::BTreeSet;

const TAKE_OFF: &str = "Take off this list (files keep the tag)";

/// The tags there are (Finder's own and `kept`): those on the sidebar's list, and those `off` it.
fn listed(kept: &[Tag], off: &BTreeSet<String>) -> (Vec<Tag>, Vec<Tag>) {
    crate::pane::offered(kept, std::iter::empty())
        .into_iter()
        .partition(|t| !off.contains(&t.name))
}

/// Puts `tag` among `kept`, in place of one of its name.
fn keep(kept: &mut Vec<Tag>, tag: Tag) {
    match kept.iter_mut().find(|k| k.name == tag.name) {
        Some(k) => *k = tag,
        None => kept.push(tag),
    }
}

impl Ferry {
    /// Tags: Finder's own and those made in Ferry, one under the other, without those taken off
    /// the list.
    pub(in crate::app) fn tags_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let p = crate::settings::prefs_ref(cx);
        let (shown, _) = listed(&p.tags, &p.side_tags_off);
        let list = div().flex().flex_col().pb_1();
        if shown.is_empty() {
            return list.child(
                div()
                    .pl(side_note_pl())
                    .pr_3()
                    .py_1()
                    .text_xs()
                    .text_color(t.subtle)
                    .child("No tags here: point at Tags above and click +."),
            );
        }
        list.children(shown.into_iter().enumerate().map(|(i, tag)| {
            let name: SharedString = tag.name.clone().into();
            let tip: SharedString = format!("Find what's tagged {name}").into();
            let (gone, menu_of) = (tag.name.clone(), tag.clone());
            let row = div()
                .id(("side-tag", i))
                .button_named(tip.clone())
                .flex()
                .flex_row()
                .items_center()
                .gap(px(SIDE_GAP))
                .mx(px(SIDE_MX))
                .pl(side_icon_pl(1))
                .pr_2()
                .h(px(26.))
                .rounded(crate::theme::size::r8())
                .hover(|s| s.bg(t.hover))
                // As wide as the other rows' icons, so the names line up with theirs.
                .child(
                    div()
                        .size(px(16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::pane::tag_dot(&tag, t)),
                )
                .child(div().flex_1().min_w_0().truncate().child(name))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.find_tagged(tag.name.clone(), window, cx)
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.tag_menu = Some((ev.position, Some(menu_of.clone())));
                        cx.notify();
                    }),
                );
            super::row_buttons(
                row,
                format!("side-tag-{i}"),
                icon_button(
                    ("side-tag-remove", i),
                    Icon::Close,
                    TAKE_OFF,
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| this.list_tag(&gone, false, cx)),
                ),
                t,
            )
        }))
    }

    /// Puts the tag `name` on the sidebar's list, or takes it off: the files keep it either way.
    fn list_tag(&mut self, name: &str, on: bool, cx: &mut Context<Self>) {
        let mut p = prefs(cx);
        if on {
            p.side_tags_off.remove(name);
        } else {
            p.side_tags_off.insert(name.to_string());
        }
        cx.set_global(p);
        self.remember(cx);
        cx.notify();
    }

    /// Keeps `tag`, in place of one of its name, and lists it.
    fn keep_tag(&mut self, tag: Tag, cx: &mut Context<Self>) {
        let mut p = prefs(cx);
        keep(&mut p.tags, tag.clone());
        cx.set_global(p);
        self.list_tag(&tag.name, true, cx);
    }

    /// The menu of a tag (its colour when it was made in Ferry, and taking it off the list), or
    /// the heading's: the tags not listed, and a new one.
    pub(in crate::app) fn tag_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, of) = self.tag_menu.clone()?;
        let t = theme(cx);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.tag_menu = None;
            cx.notify();
        };
        let mut m = crate::widgets::menu_box(t);
        if let Some(tag) = of {
            let own = !tags::usual().iter().any(|u| u.name == tag.name);
            if own && tags::COLOURED {
                let none = (0, "No colour");
                for (i, (colour, word)) in tags::COLOURS.into_iter().chain([none]).enumerate() {
                    let new = Tag {
                        name: tag.name.clone(),
                        colour,
                    };
                    let dot = crate::pane::tag_dot(&new, t);
                    let on = tag.colour == colour;
                    m = m.child(
                        crate::widgets::menu_item(
                            ("side-tag-colour", i),
                            if on { Icon::Check } else { Icon::Blank },
                            word,
                            "",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| {
                                close(this, cx);
                                this.keep_tag(new.clone(), cx);
                            }),
                        )
                        .child(dot),
                    );
                }
                m = m.child(crate::widgets::separator(t));
            }
            m = m.child(crate::widgets::menu_item(
                "side-tag-off",
                Icon::Close,
                TAKE_OFF,
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.list_tag(&tag.name, false, cx);
                }),
            ));
        } else {
            let p = crate::settings::prefs_ref(cx);
            let (_, off) = listed(&p.tags, &p.side_tags_off);
            let any = !off.is_empty();
            for (i, tag) in off.into_iter().enumerate() {
                let dot = crate::pane::tag_dot(&tag, t);
                m = m.child(
                    crate::widgets::menu_item(
                        ("side-tag-on", i),
                        Icon::Blank,
                        tag.name.clone(),
                        "",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            close(this, cx);
                            this.list_tag(&tag.name, true, cx);
                        }),
                    )
                    .child(dot),
                );
            }
            m = m
                .when(any, |m| m.child(crate::widgets::separator(t)))
                .child(crate::widgets::menu_item(
                    "side-tag-new",
                    Icon::Plus,
                    "New tag…",
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        this.new_side_tag(cx);
                    }),
                ));
        }
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("side-tag-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .max_h(px(420.))
                        .overflow_y_scroll()
                        .on_mouse_down_out(cx.listener(move |this, _, _, cx| close(this, cx))),
                ),
            )
            .with_priority(1),
        )
    }

    /// Asks for a new tag's name, and lists it, to be given to files from their menu.
    fn new_side_tag(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let body = if tags::COLOURED {
            "It goes in this list and in the files' Tags menu. Right-click it here to give it a colour."
        } else {
            "It goes in this list and in the files' Tags menu."
        };
        crate::ask::name::ask_for(
            ("New tag", body, "Add tag"),
            String::new(),
            crate::pane::tag_name,
            move |name, _, cx| {
                let _ = me.update(cx, |this, cx| {
                    let p = crate::settings::prefs_ref(cx);
                    let (on, off) = listed(&p.tags, &p.side_tags_off);
                    let tag = tags::named(&name);
                    // One there already keeps its colour.
                    if on.iter().chain(&off).any(|x| x.name == tag.name) {
                        this.list_tag(&tag.name, true, cx);
                    } else {
                        this.keep_tag(tag, cx);
                    }
                });
            },
            cx,
        );
    }

    /// Lists the computer's files with the tag `name` in a tab of their own.
    #[cfg(target_os = "macos")]
    fn find_tagged(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let tag = name.clone();
            let found = cx
                .background_executor()
                .spawn(async move { tags::with(&tag) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match found {
                Ok(entries) if !entries.is_empty() => {
                    let home = Some(("pc".into(), crate::places::home()));
                    let title = format!("Tagged {name}");
                    this.open_tab(home, window, cx).update(cx, |p, cx| {
                        let list = ferry_core::scripts::Shown { title, entries };
                        p.show_listed(
                            list,
                            format!("on this {}", ferry_core::platform::COMPUTER),
                            cx,
                        )
                    });
                }
                Ok(_) => {
                    let words = format!("Spotlight knows of nothing tagged {name}.");
                    this.active_pane()
                        .update(cx, |p, cx| p.tell(words, false, cx));
                }
                Err(e) => this.active_pane().update(cx, |p, cx| p.tell(e, true, cx)),
            });
        })
        .detach();
    }

    /// Only macOS finds files by their tags.
    #[cfg(not(target_os = "macos"))]
    fn find_tagged(&mut self, _: String, _: &mut Window, _: &mut Context<Self>) {
        let _ = tags::THERE;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_taken_off_the_list_can_be_put_back() {
        let work = |colour| Tag {
            name: "Work".into(),
            colour,
        };
        let mut kept = vec![];
        keep(&mut kept, work(0));
        keep(&mut kept, work(4));
        assert_eq!(kept, [work(4)]);

        let off = BTreeSet::from(["Red".to_string(), "Work".to_string()]);
        let names = |v: Vec<Tag>| v.into_iter().map(|t| t.name).collect::<Vec<_>>();
        let (on, away) = listed(&kept, &off);
        assert_eq!(names(away), ["Red", "Work"]);
        assert_eq!(names(on).len(), tags::usual().len() - 1);
        assert_eq!(listed(&kept, &BTreeSet::new()).1, []);
    }
}
