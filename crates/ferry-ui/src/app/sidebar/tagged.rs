//! The sidebar's tags: each finds the computer's files that have it, with Spotlight.

use super::*;
use ferry_core::files::tags;

impl Ferry {
    /// Tags: Finder's own and those made in Ferry, side by side as there are many.
    pub(in crate::app) fn tags_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let all = crate::pane::offered(&prefs(cx).tags, std::iter::empty());
        let row = div().flex().flex_row().flex_wrap().gap_1();
        row.pl(side_pl(0))
            .pr_2()
            .pb_1()
            .children(all.into_iter().enumerate().map(|(i, tag)| {
                let name: SharedString = tag.name.clone().into();
                let tip: SharedString = format!("Find what's tagged {name}").into();
                div()
                    .id(("side-tag", i))
                    .button_named(tip.clone())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(22.))
                    .px_1p5()
                    .rounded(crate::theme::size::r8())
                    .hover(|s| s.bg(t.hover))
                    .child(crate::pane::tag_dot(&tag, t))
                    .child(div().text_xs().max_w(px(140.)).truncate().child(name))
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.find_tagged(tag.name.clone(), window, cx)
                    }))
            }))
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
