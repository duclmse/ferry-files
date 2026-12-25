//! The browse dialog's ways to a folder: the places beside the list, and the folders' names
//! along the top.

use super::{Browse, KNOWN};
use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;
use crate::theme::Theme;
use crate::widgets::Named as _;
use crate::widgets::{Tip, icon};
use ferry_core::device;
use ferry_core::platform;
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

/// The recent folders shown, at most.
const RECENT: usize = 6;

/// The folders along the path `dir` (an app path), each with its name, from the computer down.
pub(super) fn crumbs_of(dir: &str) -> Vec<(String, String)> {
    let mut out = vec![(platform::COMPUTER.to_string(), "/".to_string())];
    let mut at = String::new();
    for part in dir.split('/').filter(|p| !p.is_empty()) {
        at.push('/');
        at.push_str(part);
        out.push((part.to_string(), at.clone()));
    }
    out
}

/// A group of places: its title, its icon, and each place's name and path.
type Group = (&'static str, Icon, Vec<(String, String)>);

/// The places' groups: the favourites, then the recent folders not among the places already.
fn groups(places: &[(String, String)], favs: &[String], recent: &[String]) -> Vec<Group> {
    let named = |p: &String| (device::basename(p).to_string(), p.clone());
    let favs: Vec<_> = favs.iter().map(named).collect();
    let recent: Vec<_> = recent
        .iter()
        .filter(|r| !places.iter().any(|(_, p)| p == *r) && !favs.iter().any(|(_, p)| p == *r))
        .filter(|r| platform::native(r).is_dir())
        .take(RECENT)
        .map(named)
        .collect();
    let mut out = vec![];
    if !favs.is_empty() {
        out.push(("Favourites", Icon::Star, favs));
    }
    if !recent.is_empty() {
        out.push(("Recent", Icon::History, recent));
    }
    out
}

impl Browse {
    pub(super) fn places_list(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let (favs, recent) = KNOWN.lock().map(|k| k.clone()).unwrap_or_default();
        let place = |n: usize, label: String, path: String, i: Icon, cx: &mut Context<Self>| {
            let on = path == self.dir;
            let tip: SharedString = platform::shown(&path).into();
            div()
                .id(("browse-place", n))
                .named(gpui::Role::Button, label.clone())
                .reached()
                .aria_selected(on)
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(crate::theme::size::CTL_SM))
                .rounded(crate::theme::size::r6())
                .when(on, |d| d.bg(t.selected))
                .hover(|s| s.bg(t.hover_strong))
                .child(icon(i, t.muted))
                .child(div().truncate().child(label))
                .tooltip(move |_, cx| Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |this, _, _, cx| this.open(path.clone(), cx)))
        };
        let mut n = 0;
        let mut list = div()
            .id("browse-places")
            .w(px(160.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_0p5()
            .overflow_y_scroll()
            .wheel_on_axis();
        for (label, path) in &self.places {
            let i = if path == "/" {
                Icon::Drive
            } else {
                Icon::Folder
            };
            list = list.child(place(n, label.clone(), path.clone(), i, cx));
            n += 1;
        }
        for (title, i, items) in groups(&self.places, &favs, &recent) {
            list = list.child(
                div()
                    .px_2()
                    .pt_2()
                    .pb_0p5()
                    .text_xs()
                    .text_color(t.subtle)
                    .child(title),
            );
            for (label, path) in items {
                list = list.child(place(n, label, path, i, cx));
                n += 1;
            }
        }
        list.scrollbars()
    }

    /// The folder's path as names to click, the space after them to type a path.
    pub(super) fn crumbs(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let all = crumbs_of(&self.dir);
        // A long path: the computer, then the last few.
        let keep = 5;
        let cut = all.len() > keep + 1;
        let shown: Vec<(usize, (String, String))> = if cut {
            std::iter::once((0, all[0].clone()))
                .chain(all.iter().cloned().enumerate().skip(all.len() - keep))
                .collect()
        } else {
            all.iter().cloned().enumerate().collect()
        };
        let last = all.len() - 1;
        let mut bar = div()
            .id("browse-crumbs")
            .flex()
            .flex_row()
            .items_center()
            .gap_0p5()
            .px_1()
            .h(px(crate::theme::size::CTL_MD))
            .rounded(crate::theme::size::r8())
            .border_1()
            .border_color(t.line)
            .overflow_hidden()
            .cursor_text()
            .tooltip(|_, cx| Tip::view("Click to type a path (⌘L)".into(), cx))
            .on_click(cx.listener(|this, _, window, cx| this.type_path(None, window, cx)));
        for (k, (n, (label, path))) in shown.into_iter().enumerate() {
            if k > 0 {
                bar = bar.child(crate::widgets::sized_icon(Icon::Right, 10., t.subtle));
            }
            if cut && k == 1 {
                bar = bar
                    .child(div().text_color(t.subtle).child("…"))
                    .child(crate::widgets::sized_icon(Icon::Right, 10., t.subtle));
            }
            bar = bar.child(
                div()
                    .id(("browse-crumb", n))
                    .named(gpui::Role::Button, label.clone())
                    .reached()
                    .flex_none()
                    .max_w(px(180.))
                    .truncate()
                    .px_1p5()
                    .rounded(crate::theme::size::r6())
                    .cursor_pointer()
                    .text_color(if n == last { t.text } else { t.muted })
                    .hover(|s| s.bg(t.hover).text_color(t.text))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open(path.clone(), cx)
                    })),
            );
        }
        bar.child(div().flex_1().h_full())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_is_each_folder_down_to_it() {
        let got = crumbs_of("/Users/me/Documents");
        let paths: Vec<_> = got.iter().map(|(_, p)| p.as_str()).collect();
        assert_eq!(paths, ["/", "/Users", "/Users/me", "/Users/me/Documents"]);
        assert_eq!(got[3].0, "Documents");
        assert_eq!(crumbs_of("/").len(), 1);
    }

    #[test]
    fn recent_folders_leave_out_the_places_and_favourites() {
        let home = dirs::home_dir()
            .map(|h| platform::app_path(&h))
            .unwrap_or_default();
        let places = vec![("Home".to_string(), home.clone())];
        let g = groups(&places, &[], std::slice::from_ref(&home));
        assert!(g.is_empty());
        let g = groups(
            &[],
            std::slice::from_ref(&home),
            std::slice::from_ref(&home),
        );
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].0, "Favourites");
    }
}
