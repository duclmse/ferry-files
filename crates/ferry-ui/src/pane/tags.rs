//! Finder's tags on the files shown: dots after their names, a column, sorting and grouping, and
//! Tags ▸ in an item's menu. They're read once the list is there, as each file is asked of its own.

use super::*;
use ferry_core::files::tags::{self, Tag};

/// The list's column, there when something listed has a tag.
pub(super) const TAGS_COL: &str = "tags";

/// How many files are read before what was found shows.
const PART: usize = 500;

/// The tags of the files listed, by path: only the files that have some.
#[derive(Default)]
pub(super) struct Tagged {
    all: HashMap<String, Vec<Tag>>,
    /// Counts the readings, so one overtaken stops.
    asked: usize,
}

impl Tagged {
    pub(super) fn of(&self, path: &str) -> &[Tag] {
        self.all.get(path).map_or(&[], |v| v.as_slice())
    }

    /// The tags in words, for the column.
    pub(super) fn words(&self, path: &str) -> String {
        let names: Vec<&str> = self.of(path).iter().map(|t| t.name.as_str()).collect();
        names.join(", ")
    }

    /// The group of the item at `path`, by its first tag; those without come last.
    pub(super) fn group(&self, path: &str) -> (u32, String) {
        match self.of(path).first() {
            Some(t) => (0, t.name.clone()),
            None => (1, "No tags".into()),
        }
    }
}

/// A tag's colour, as Finder's dots have it; None for a tag without one.
fn colour(n: u8) -> Option<gpui::Rgba> {
    Some(gpui::rgb(match n {
        1 => 0x98989d,
        2 => 0x32c758,
        3 => 0xb35bd9,
        4 => 0x2f86f6,
        5 => 0xf5c518,
        6 => 0xf6514b,
        7 => 0xf59331,
        _ => return None,
    }))
}

/// A tag's dot: filled with its colour, or a ring for one without.
pub(crate) fn tag_dot(tag: &Tag, t: Theme) -> gpui::Div {
    let d = div().flex_none().size(px(9.)).rounded_full();
    match colour(tag.colour) {
        Some(c) => d.bg(c),
        None => d.border_1().border_color(t.subtle),
    }
}

/// The dots after a name: three at most, as in Finder.
pub(super) fn dots(tags: &[Tag], t: Theme) -> Option<gpui::Div> {
    let last = &tags[tags.len().saturating_sub(3)..];
    (!last.is_empty()).then(|| {
        let dots = last.iter().map(|x| tag_dot(x, t));
        let row = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.));
        row.children(dots)
    })
}

/// The name typed for a tag, or what's wrong with it.
pub(crate) fn tag_name(typed: &str) -> Result<String, String> {
    match typed.trim() {
        "" => Err("Type a name for the tag.".to_string()),
        name if name.contains(['\n', ',']) => Err("A tag can't have a comma.".to_string()),
        name => Ok(name.to_string()),
    }
}

/// The tags offered: Finder's own, those made in Ferry, and those on what's listed.
pub(crate) fn offered<'a>(kept: &'a [Tag], seen: impl Iterator<Item = &'a Tag>) -> Vec<Tag> {
    let mut all = tags::usual();
    let mut more: Vec<Tag> = vec![];
    for t in kept.iter().chain(seen) {
        if !all.iter().chain(&more).any(|x| x.name == t.name) {
            more.push(t.clone());
        }
    }
    more.sort_by_key(|t| t.name.to_lowercase());
    all.extend(more);
    all
}

impl Pane {
    /// Whether what's shown can have tags.
    pub(super) fn can_tag(&self) -> bool {
        tags::THERE && self.on_disk()
    }

    pub(super) fn has_tags(&self) -> bool {
        !self.tagged.all.is_empty()
    }

    /// Reads the tags of everything listed, off the UI thread, what's in sight first. What was
    /// known stays until then.
    pub(crate) fn read_tags(&mut self, cx: &mut Context<Self>) {
        self.tagged.asked += 1;
        if !self.can_tag() {
            self.tagged.all.clear();
            return;
        }
        let asked = self.tagged.asked;
        let top = {
            let s = self.scroll.0.borrow();
            let y = -f32::from(s.base_handle.offset().y);
            ((y / row_h()).max(0.) as usize).min(self.entries.len())
        };
        let (above, below) = self.entries.split_at(top);
        let listed = match self.found {
            Some(_) => &self.found_all,
            None => &self.all,
        };
        let kids = self.kids.values().flatten().flatten();
        let mut seen = std::collections::HashSet::new();
        let paths: Vec<String> = (below.iter().chain(above).chain(listed).chain(kids))
            .filter(|e| seen.insert(e.path.as_str()))
            .map(|e| e.path.clone())
            .collect();
        cx.spawn(async move |this, cx| {
            let mut all = HashMap::new();
            for part in paths.chunks(PART) {
                let part = part.to_vec();
                let read = |p: String| {
                    let tags = tags::read(&p);
                    (p, tags)
                };
                let got: Vec<_> = cx
                    .background_executor()
                    .spawn(async move { part.into_iter().map(read).collect() })
                    .await;
                let on = this.update(cx, |this, cx| {
                    if this.tagged.asked != asked {
                        return false;
                    }
                    let mut changed = false;
                    for (p, tags) in got {
                        changed |= this.tagged.of(&p) != tags;
                        if tags.is_empty() {
                            this.tagged.all.remove(&p);
                        } else {
                            all.insert(p.clone(), tags.clone());
                            this.tagged.all.insert(p, tags);
                        }
                    }
                    if changed {
                        this.placed_by_tags();
                        cx.notify();
                    }
                    true
                });
                if !matches!(on, Ok(true)) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                // Without those of files no longer listed.
                if this.tagged.asked == asked && this.tagged.all != all {
                    this.tagged.all = all;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Lays the list out again when it goes by tags.
    fn placed_by_tags(&mut self) {
        if self.sort.key == SortKey::Tags || self.group == Group::Tags {
            self.rearrange();
        }
    }

    /// Sorted by tags: `v`, and the tree's open folders, which are by name so far. Folders stay
    /// first, and what has no tags comes last whichever way it goes.
    pub(super) fn sort_by_tags(&mut self, v: &mut [Entry]) {
        if self.sort.key != SortKey::Tags || !self.has_tags() {
            return;
        }
        let (tagged, down) = (&self.tagged, self.sort.down);
        let by = |a: &Entry, b: &Entry| {
            let (x, y) = (tagged.words(&a.path), tagged.words(&b.path));
            let words = x.to_lowercase().cmp(&y.to_lowercase());
            (b.dir.cmp(&a.dir))
                .then(x.is_empty().cmp(&y.is_empty()))
                .then(if down { words.reverse() } else { words })
        };
        v.sort_by(by);
        for es in self.kids.values_mut().flatten() {
            es.sort_by(by);
        }
    }

    /// Tags ▸: each tag, ticked when everything picked has it, and one to be named.
    pub(super) fn tags_menu(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let trigger = self.sub_trigger("m-tags", "tags", Icon::Tag, "Tags", cx);
        if self.sub != Some("tags") {
            return trigger.into_any_element();
        }
        let t = theme(cx);
        let picked = self.chosen();
        let kept = &crate::settings::prefs_ref(cx).tags;
        let offered = offered(kept, self.tagged.all.values().flatten());
        let rows = offered.into_iter().enumerate().map(|(i, tag)| {
            let has = |e: &Entry| self.tagged.of(&e.path).iter().any(|x| x.name == tag.name);
            let on = !picked.is_empty() && picked.iter().all(has);
            let mark = tag_dot(&tag, t);
            menu_item(
                ("m-tag", i),
                if on { Icon::Check } else { Icon::Blank },
                tag.name.clone(),
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.tag(tag.clone(), !on, cx)
                }),
            )
            .child(mark)
        });
        let sub = menu_box(t)
            .id("tags-sub")
            .max_h(px(420.))
            .overflow_y_scroll()
            .children(rows)
            .child(separator(t))
            .child(menu_item(
                "m-tag-new",
                Icon::Plus,
                "New tag…",
                "",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.new_tag(cx)
                }),
            ));
        self.beside(trigger, sub)
    }

    /// Asks for a tag's name, and gives it to what's picked.
    fn new_tag(&mut self, cx: &mut Context<Self>) {
        let pane = cx.entity().downgrade();
        crate::ask::name::ask_for(
            ("New tag", "What's picked gets this tag.", "Add tag"),
            String::new(),
            tag_name,
            move |name, _, cx| {
                let _ = pane.update(cx, |this, cx| this.tag(tags::named(&name), true, cx));
            },
            cx,
        );
        cx.notify();
    }

    /// Gives everything picked the tag, or takes it off.
    pub(super) fn tag(&mut self, tag: Tag, on: bool, cx: &mut Context<Self>) {
        let paths: Vec<String> = self.chosen().into_iter().map(|e| e.path).collect();
        if paths.is_empty() {
            return;
        }
        let known = crate::settings::prefs_ref(cx).tags.contains(&tag);
        if on && !known && !tags::usual().contains(&tag) {
            let mut p = crate::settings::prefs(cx);
            p.tags.push(tag.clone());
            cx.set_global(p);
            cx.emit(PaneEvent::Moved);
        }
        let what = match paths.as_slice() {
            [p] => basename(p).to_string(),
            _ => format!("{} items", paths.len()),
        };
        let name = tag.name.clone();
        let doing = if on {
            format!("Tagging {what} {name}")
        } else {
            format!("Taking the tag {name} off {what}")
        };
        let did = if on {
            format!("Tagged {what} {name}")
        } else {
            format!("Took the tag {name} off {what}")
        };
        let dev = self.dev.clone();
        self.work_then(
            doing,
            move || {
                let mut items = vec![];
                let mut failed = None;
                for p in paths {
                    let before = tags::read(&p);
                    let mut now = before.clone();
                    now.retain(|x| x.name != tag.name);
                    if on {
                        now.push(tag.clone());
                    }
                    if now == before {
                        continue;
                    }
                    if let Err(e) = dev.set_tags(&p, &now) {
                        failed = Some(e.to_string());
                        break;
                    }
                    items.push((p, before, now));
                }
                match failed {
                    Some(e) if items.is_empty() => Err(e),
                    Some(e) => Ok((
                        Some(format!("Stopped after {}: {e}", items.len())),
                        Some((did, Undo::Tags { items })),
                    )),
                    None if items.is_empty() => Ok((None, None)),
                    None => Ok((None, Some((did, Undo::Tags { items })))),
                }
            },
            None,
            cx,
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_offered_once() {
        let kept = [tags::named("Work"), tags::named("Bills")];
        let seen = [tags::named("Work"), tags::named("Red")];
        let names: Vec<_> = offered(&kept, seen.iter())
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names[..7], tags::COLOURS.map(|c| c.1));
        assert_eq!(names[7..], ["Bills", "Work"]);
    }

    #[gpui::test]
    fn tags_are_given_sorted_by_and_taken_off(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("ferry-tags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        let path = platform::app_path(&dir);
        let dev = AppState::default().pc.clone();
        // A temporary folder on a disk that keeps no attributes.
        if dev
            .set_tags(&format!("{path}/c.txt"), &[tags::named("Work")])
            .is_err()
        {
            return;
        }
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        cx.executor().allow_parking();
        let (pane, cx) = cx.add_window_view(|_, cx| {
            let mut p = Pane::new(Default::default(), path.clone(), cx);
            p.view = View::List;
            p.preview_on = false;
            p
        });
        let words = |cx: &mut gpui::VisualTestContext, n: &str| {
            pane.read_with(cx, |p, _| p.tagged.words(&format!("{path}/{n}")))
        };
        let names = |cx: &mut gpui::VisualTestContext| {
            pane.read_with(cx, |p, _| {
                let names = p.entries.iter().map(|e| e.name.clone());
                names.collect::<Vec<_>>().join(" ")
            })
        };
        let until = |cx: &mut gpui::VisualTestContext, n: &str, want: &str| {
            for _ in 0..200 {
                cx.run_until_parked();
                if words(cx, n) == want {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("{n} has {:?}, not {want:?}", words(cx, n));
        };
        until(cx, "c.txt", "Work");
        assert!(pane.update(cx, |p, cx| p.shown_cols(cx).iter().any(|c| c.0 == TAGS_COL)));
        pane.update(cx, |p, cx| {
            p.set_sort(p.sort.by(SortKey::Tags), cx);
            p.select_only(2, cx);
        });
        assert_eq!(names(cx), "c.txt a.txt b.txt");
        pane.update(cx, |p, cx| p.tag(tags::named("Blue"), true, cx));
        until(cx, "b.txt", "Blue");
        assert_eq!(names(cx), "b.txt c.txt a.txt");
        pane.update(cx, |p, cx| {
            assert_eq!(p.chosen()[0].name, "b.txt", "it stays picked where it went");
            p.set_group(Group::Tags, cx);
            let heads = p.rows.iter().filter_map(|r| match r {
                Row::Head(h, n) => Some((h.as_str(), *n)),
                Row::Item(_) => None,
            });
            assert_eq!(
                heads.collect::<Vec<_>>(),
                [("Blue", 1), ("Work", 1), ("No tags", 1)]
            );
            p.tag(tags::named("Blue"), false, cx);
        });
        until(cx, "b.txt", "");
        assert_eq!(tags::read(&format!("{path}/b.txt")), []);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
