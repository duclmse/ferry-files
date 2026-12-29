//! The sidebar's saved searches: searches of the computer with fsd, kept to run again.

use super::*;
use crate::store::SavedSearch;

impl Ferry {
    /// Searches: each opens a Search tab that runs it again.
    pub(in crate::app) fn searches_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let mut list = div().flex().flex_col();
        for (i, s) in self.searches.iter().enumerate() {
            let name: SharedString = s.name.clone().into();
            let tip: SharedString = format!("Search for {}", s.query).into();
            let (q, gone, menu_of) = (s.query.clone(), s.clone(), i);
            let row = div()
                .id(("saved-search", i))
                .button_named(name.clone())
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .pl(side_icon_pl(1))
                .pr_2()
                .h(px(26.))
                .rounded(crate::theme::size::r8())
                .hover(|s| s.bg(t.hover))
                .child(icon(Icon::Search, t.muted))
                .child(div().flex_1().truncate().child(name.clone()))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_search(q.clone(), window, cx);
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.side_menu = None;
                        this.place_menu = None;
                        this.pair_menu = None;
                        this.ws_menu = None;
                        this.search_menu = Some((ev.position, menu_of));
                        cx.notify();
                    }),
                );
            let row = super::row_buttons(
                row,
                format!("saved-search-{i}"),
                icon_button(
                    ("saved-search-remove", i),
                    Icon::Close,
                    "Remove this search",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.searches.retain(|x| *x != gone);
                        this.remember(cx);
                        cx.notify();
                    }),
                ),
                t,
            );
            list = list.child(self.reorderable(
                row,
                crate::app::SideList::Searches,
                i,
                name,
                false,
                cx,
            ));
        }
        let len = self.searches.len();
        div().child(self.drop_list(list, crate::app::SideList::Searches, len, cx))
    }

    /// Runs `query` again in a new Search tab.
    pub(in crate::app) fn open_search(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.open_tab(Some(("pc".into(), crate::places::home())), window, cx);
        tab.update(cx, |p, cx| p.search_when_listed(query, cx));
    }

    /// Keeps `query` in the sidebar's Searches, named by it; one kept already stays as it is.
    pub(in crate::app) fn save_search(&mut self, query: String, cx: &mut Context<Self>) {
        let words = match keep(&mut self.searches, &query) {
            // It's seen to come.
            true if self.sidebar_in_view(cx) => None,
            true => Some(format!(
                "Kept the search for {query} in the sidebar's Searches."
            )),
            false => Some(format!(
                "The search for {query} is in the sidebar's Searches already."
            )),
        };
        self.unfold_side("searches", cx);
        self.remember(cx);
        if let Some(words) = words {
            self.active_pane()
                .update(cx, |p, cx| p.tell(words, false, cx));
        }
        cx.notify();
    }

    /// A saved search's menu: run it, run it beside, remove it.
    pub(in crate::app) fn search_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, i) = self.search_menu?;
        let s = self.searches.get(i)?.clone();
        let t = theme(cx);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.search_menu = None;
            cx.notify();
        };
        let q = s.query.clone();
        let m = crate::widgets::menu_box(t)
            .child(crate::widgets::menu_item(
                "saved-search-open",
                Icon::Search,
                "Search again",
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    this.open_search(q.clone(), window, cx);
                }),
            ))
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "saved-search-remove",
                Icon::Close,
                "Remove this search",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.searches.retain(|x| *x != s);
                    this.remember(cx);
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("saved-search-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(move |this, _, _, cx| close(this, cx))),
                ),
            )
            .with_priority(1),
        )
    }
}

/// Adds `query` to `searches`, named by it, unless one with it is there: whether it was added.
fn keep(searches: &mut Vec<SavedSearch>, query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() || searches.iter().any(|s| s.query == query) {
        return false;
    }
    searches.push(SavedSearch {
        name: query.to_string(),
        query: query.to_string(),
    });
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_search_is_kept_once() {
        let mut s = vec![];
        assert!(super::keep(&mut s, " ext:pdf "));
        assert!(!super::keep(&mut s, "ext:pdf"));
        assert!(!super::keep(&mut s, "  "));
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "ext:pdf");
    }
}
