//! The Changes panel: what Ferry Service saw change in a folder of the computer and under it
//! since it started, newest first (`ferry_core::fsd::changes`). One still there is shown in the
//! pane when clicked.

use crate::folder::ago;
use crate::icons::Icon;
use crate::scrollbar::WheelOnAxis;
use crate::theme::theme;
use crate::widgets::Named as _;
use crate::widgets::{icon, icon_button};
use gpui::{Context, EventEmitter, Window, div, prelude::*, px};

/// Changes asked for at a time.
const MOST: u32 = 2_000;

pub enum ChangesEvent {
    Close,
    /// Show this item of the computer in the files pane.
    Show(String),
}

/// A change, as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub secs: i64,
    /// "Added", "Saved", "Deleted" or "Renamed".
    pub kind: &'static str,
    pub path: String,
    pub to: Option<String>,
}

impl Change {
    /// Where the item is now, when it's still there.
    fn now_at(&self) -> Option<&str> {
        match self.kind {
            "Deleted" => None,
            "Renamed" => self.to.as_deref(),
            _ => Some(&self.path),
        }
    }
}

#[cfg(feature = "fsd")]
fn load(dir: &str) -> Result<Vec<Change>, String> {
    use ferry_core::fsd::ChangeKind as K;
    Ok(ferry_core::fsd::changes(dir, MOST)?
        .into_iter()
        .map(|c| Change {
            secs: c.secs,
            kind: match c.kind {
                K::Created => "Added",
                K::Modified => "Saved",
                K::Deleted => "Deleted",
                K::Renamed => "Renamed",
            },
            path: c.path,
            to: c.to,
        })
        .collect())
}

#[cfg(not(feature = "fsd"))]
fn load(_: &str) -> Result<Vec<Change>, String> {
    Err("This build of Ferry has no Ferry Service, which sees what changes.".into())
}

/// `path` as seen from `dir`: "docs/a.txt" for /x/docs/a.txt in /x.
fn within(dir: &str, path: &str) -> String {
    let dir = dir.trim_end_matches('/');
    path.strip_prefix(dir)
        .and_then(|r| r.strip_prefix('/'))
        .unwrap_or(path)
        .to_string()
}

pub struct ChangesView {
    dir: String,
    /// None while they're asked for.
    changes: Option<Result<Vec<Change>, String>>,
}

impl EventEmitter<ChangesEvent> for ChangesView {}

impl ChangesView {
    pub fn new(dir: String, cx: &mut Context<Self>) -> Self {
        let mut v = ChangesView { dir, changes: None };
        v.reload(cx);
        v
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.changes = None;
        cx.notify();
        let dir = self.dir.clone();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { load(&dir) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.changes = Some(got);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let summary = match &self.changes {
            None => "Asking Ferry Service…".to_string(),
            Some(Err(e)) => e.clone(),
            Some(Ok(v)) if v.is_empty() => {
                "Nothing has changed here since Ferry Service started.".into()
            }
            Some(Ok(v)) => format!(
                "{} {} since Ferry Service started, newest first{}",
                v.len(),
                if v.len() == 1 { "change" } else { "changes" },
                if v.len() as u32 >= MOST {
                    " (the latest only)"
                } else {
                    ""
                }
            ),
        };
        let rows: Vec<_> = match &self.changes {
            Some(Ok(v)) => v
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let at = c.now_at().map(str::to_string);
                    let what = match (&c.kind, &c.to) {
                        (&"Renamed", Some(to)) => format!("Renamed to {}", within(&self.dir, to)),
                        (k, _) => k.to_string(),
                    };
                    let shown_icon = match c.kind {
                        "Added" => Icon::Plus,
                        "Deleted" => Icon::Trash,
                        "Renamed" => Icon::Rename,
                        _ => Icon::Edit,
                    };
                    div()
                        .id(("change-row", i))
                        .named(
                            gpui::Role::Button,
                            format!("{}, {what}", within(&self.dir, &c.path)),
                        )
                        .reached()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .h(px(28.))
                        .rounded(crate::theme::size::r6())
                        .hover(|s| s.bg(t.hover))
                        .child(icon(
                            shown_icon,
                            if c.kind == "Deleted" {
                                t.danger
                            } else {
                                t.muted
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(at.is_none(), |d| d.text_color(t.muted))
                                .child(within(&self.dir, &c.path)),
                        )
                        .child(
                            div()
                                .max_w(px(260.))
                                .flex_none()
                                .truncate()
                                .text_color(t.muted)
                                .child(what),
                        )
                        .child(
                            div()
                                .w(px(110.))
                                .flex_none()
                                .flex()
                                .justify_end()
                                .text_color(t.muted)
                                .child(ago(c.secs)),
                        )
                        .when_some(at, |d, at| {
                            d.cursor_pointer()
                                .tooltip(|_, cx| {
                                    crate::widgets::Tip::view("Show it in the pane".into(), cx)
                                })
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(ChangesEvent::Show(at.clone()))
                                }))
                        })
                })
                .collect(),
            _ => vec![],
        };
        let failed = matches!(self.changes, Some(Err(_)));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .flex_none()
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::History, t.muted))
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "Changes in {}",
                        ferry_core::platform::shown(&self.dir)
                    )))
                    .child(icon_button(
                        "changes-again",
                        Icon::Refresh,
                        "Ask again",
                        self.changes.is_some(),
                        t,
                        cx.listener(|this, _, _, cx| this.reload(cx)),
                    ))
                    .child(icon_button(
                        "changes-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::Close)),
                    )),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex_none()
                    .text_color(if failed { t.danger } else { t.muted })
                    .child(summary),
            )
            .child(
                crate::scrollbar::div(
                    div()
                        .id("changes-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .wheel_on_axis()
                        .px_1()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .into_any_element(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_named_from_its_folder_and_shown_where_it_is_now() {
        assert_eq!(within("/x/", "/x/docs/a.txt"), "docs/a.txt");
        assert_eq!(within("/x", "/y/a.txt"), "/y/a.txt");
        let c = |kind, to: Option<&str>| Change {
            secs: 0,
            kind,
            path: "/x/a".into(),
            to: to.map(Into::into),
        };
        assert_eq!(c("Saved", None).now_at(), Some("/x/a"));
        assert_eq!(c("Deleted", None).now_at(), None);
        assert_eq!(c("Renamed", Some("/x/b")).now_at(), Some("/x/b"));
    }
}
