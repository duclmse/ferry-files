//! Settings > Search's code folders: the list, adding and removing one, and whether a git
//! project opening in the Editor is offered.

use super::*;
use crate::code_index::{self, state_words};
use crate::widgets::check_box;
use fs_protocol::code::{CodeFolder, CodeState};
use gpui::Task;
use std::time::Duration;

/// How often the list is asked for again while a folder's files are being read.
const AGAIN: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Part {
    /// None without an fsd that has code folders: nothing of them is shown.
    folders: Option<Vec<CodeFolder>>,
    /// Waiting to ask again.
    again: Option<Task<()>>,
}

impl SettingsView {
    pub(super) fn load_code(&mut self, cx: &mut Context<Self>) {
        let api = code_index::api(cx);
        cx.spawn(async move |this, cx| {
            let ask = async move { api.folders() };
            let got = cx.background_executor().spawn(ask).await;
            let _ = this.update(cx, |this, cx| {
                match got {
                    Ok(folders) => this.search.code.folders = folders,
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Called as the page is drawn: while a folder's files are being read, the list is asked
    /// for again. Nothing is asked once the page isn't drawn any more.
    pub(super) fn follow_code(&mut self, cx: &mut Context<Self>) {
        let part = &self.search.code;
        let reading = part
            .folders
            .iter()
            .flatten()
            .any(|f| f.state == CodeState::Reading);
        if self.tab != Tab::Search || part.again.is_some() || !reading {
            return;
        }
        self.search.code.again = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AGAIN).await;
            let _ = this.update(cx, |this, cx| {
                this.search.code.again = None;
                this.load_code(cx);
            });
        }));
    }

    fn code_told(&mut self, said: (String, bool), cx: &mut Context<Self>) {
        self.note = Some(said);
        // Kept, as adding or removing a folder notes that it isn't to be offered again.
        self.set(|_| {}, cx);
        self.load_code(cx);
    }

    fn pick_code_folder(&mut self, cx: &mut Context<Self>) {
        let picked = crate::browse::paths(
            cx,
            gpui::PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Index".into()),
            },
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(got))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for p in got {
                    this.add_code_folder(ferry_core::platform::app_path(&p), cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn add_code_folder(&mut self, dir: String, cx: &mut Context<Self>) {
        code_index::index(dir, Self::code_told, cx);
    }

    /// The list, under "Find the words inside text files".
    pub(super) fn code_part(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let folders = self.search.code.folders.as_ref()?;
        let t = theme(cx);
        let rows = folders.len();
        let ask = prefs(cx).code_ask;
        let words = "Ask to index git projects when they open";
        let table = div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(t.line)
            .rounded(crate::theme::size::r6())
            .overflow_hidden()
            .when(rows == 0, |d| {
                d.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_color(t.muted)
                        .child("No code folders: add one with +."),
                )
            })
            .children(folders.iter().enumerate().map(|(i, f)| {
                let how = format!(
                    "{}, {} on disk, {}",
                    crate::find_in::count(f.files as usize, "file"),
                    crate::folder::human_size(f.disk_bytes),
                    state_words(f.state),
                );
                let gone = f.path.clone();
                div()
                    .id(("code-folder", i))
                    .role(gpui::Role::Group)
                    .aria_label(format!("{}: {how}", ferry_core::platform::shown(&f.path)))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_0p5()
                    .hover(|s| s.bg(t.hover))
                    .when(i + 1 < rows, |d| d.border_b_1().border_color(t.line))
                    .child(
                        self.path_link(("code-folder-path", i), &f.path, false, cx)
                            .flex_1(),
                    )
                    .child(div().text_xs().text_color(t.muted).child(how))
                    .child(icon_button(
                        ("code-remove", i),
                        Icon::Close,
                        "Stop indexing the code here…",
                        true,
                        t,
                        cx.listener(move |_, _, _, cx| {
                            code_index::ask_stop(gone.clone(), Self::code_told, cx)
                        }),
                    ))
            }));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pb_1()
                .child(
                    div()
                        .pt_2()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_color(t.muted).child("Code folders"))
                        .child(icon_button(
                            "code-add",
                            Icon::Plus,
                            "Add a folder of code to index…",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.pick_code_folder(cx)),
                        )),
                )
                .child(table)
                .child(
                    div()
                        .id("code-ask")
                        .check_named(words, ask)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .cursor_pointer()
                        .child(check_box(ask, t))
                        .child(words)
                        .on_click(
                            cx.listener(|this, _, _, cx| {
                                this.set(|p| p.code_ask = !p.code_ask, cx)
                            }),
                        ),
                ),
        )
    }
}
