//! A request file's requests run from its editor: ⌘↵ (Ctrl+Enter) sends the ones the selection
//! touches, or the one the cursor is in, and their answers show under the text. Reading and
//! sending are ferry-core's (`api`), on a background thread.

use super::FileEditor;
use crate::editor::Editor;
use crate::icons::Icon;
use crate::theme::{theme, MONO};
use crate::widgets::icon_button;
use ferry_core::api::{self, Format, Response};
use gpui::{div, prelude::*, px, Context, Entity, SharedString};

gpui::actions!(requests, [RunRequests]);

/// The request files in the requests folder, found last, for the Developer view; found again
/// in the background each time it's shown.
#[derive(Default)]
pub struct Files(pub Vec<api::RequestFile>);

impl gpui::Global for Files {}

/// The request files found last.
pub fn files(cx: &gpui::App) -> &[api::RequestFile] {
    cx.try_global::<Files>().map_or(&[], |f| &f.0)
}

/// Finds the request files again, away from the UI thread; drawn again if they changed.
pub fn find_again(cx: &mut gpui::App) {
    cx.spawn(async move |cx| {
        let list = cx
            .background_executor()
            .spawn(async move { api::files(&ferry_core::platform::requests_dir()) })
            .await;
        cx.update(|cx| {
            if files(cx) != list.as_slice() {
                cx.set_global(Files(list));
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// Where Run requests works: in a file's editor.
pub const KEYS_CONTEXT: &str = "Requests";
/// Its other key: ⌘↩ beside ⌃↩ on a Mac; elsewhere both are Ctrl+Enter.
#[cfg(target_os = "macos")]
pub const RUN_KEYS: &[(&str, &str)] = &[("cmd-enter", KEYS_CONTEXT)];
#[cfg(not(target_os = "macos"))]
pub const RUN_KEYS: &[(&str, &str)] = &[];

pub fn bind_keys(cx: &mut gpui::App) {
    let keys: Vec<_> = std::iter::once("ctrl-enter")
        .chain(RUN_KEYS.iter().map(|(k, _)| *k))
        .map(|k| crate::keys::key(k, RunRequests, Some(KEYS_CONTEXT), cx))
        .collect();
    cx.bind_keys(keys);
}

/// The answers under the text: their height, as their top edge was dragged.
const ANSWERS: crate::split::Part = crate::split::Part {
    key: "api-answers",
    from: crate::split::From::Bottom,
    min: 80.,
    rest: 100.,
};

/// One request sent, and its answer when it came.
pub struct Answer {
    pub(super) name: String,
    method: String,
    url: String,
    pub(super) got: Option<Result<Response, String>>,
}

/// What a run sent, and which answer is shown.
pub struct Answers {
    pub(super) list: Vec<Answer>,
    shown: usize,
    /// The shown answer's body, or its headers.
    headers: bool,
    body: Option<Entity<Editor>>,
    /// Counts the runs, so one run over doesn't fill in the next one's answers.
    run: u64,
    /// Scripts the requests have, which weren't run.
    scripts: bool,
}

impl FileEditor {
    /// Run requests: reads the file's requests and sends those the selection touches, one after
    /// another, each answer shown as it comes.
    pub(super) fn run_requests(&mut self, cx: &mut Context<Self>) {
        let (text, sel) = {
            let e = self.text.read(cx);
            (e.all_text(), e.selected_range())
        };
        let name = ferry_core::device::basename(&self.path).to_string();
        // A curl command selected runs from any file.
        let (format, text, sel) = match api::format(&name, &text) {
            Some(f) => (f, text, sel),
            None if api::is_curl(&text[sel.clone()]) => {
                let t = text[sel].to_string();
                (Format::Curl, t, 0..0)
            }
            None => {
                self.tell(
                    "There are no requests here to run. Run requests works in .http, .rest, \
                     .bru, .har and .curl files, Postman, OpenCollection and OpenAPI files, and on \
                     a curl command selected.",
                    true,
                    cx,
                );
                return;
            }
        };
        let whole = format == Format::Curl && sel.is_empty() && api::is_curl(&text);
        // `< body.json` and the like are read beside a file of the computer's.
        let dir = (self.dev.place() == "pc" && !ferry_core::inside::is_inside(&self.path))
            .then(|| ferry_core::platform::native(&self.path))
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let run = self.answers.as_ref().map_or(0, |a| a.run) + 1;
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    let got = api::read(format, &text, dir.as_deref())?;
                    let mut picked = api::picked(&got.list, sel);
                    if picked.is_empty() && whole {
                        picked = (0..got.list.len()).collect();
                    }
                    Ok::<_, String>((got, picked))
                })
                .await;
            let (got, picked) = match read {
                Ok(r) => r,
                Err(e) => {
                    let _ = this.update(cx, |this, cx| this.tell(e, true, cx));
                    return;
                }
            };
            if picked.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    this.tell(
                        "Put the cursor in a request, or select the ones to run, and run again.",
                        true,
                        cx,
                    )
                });
                return;
            }
            let sent: Vec<api::Request> = picked
                .iter()
                .map(|&n| api::filled(&got.list[n], &got.vars))
                .collect();
            let scripts = sent.iter().any(|r| r.scripts);
            let ok = this.update(cx, |this, cx| {
                this.answers = Some(Answers {
                    list: sent
                        .iter()
                        .map(|r| Answer {
                            name: r.name.clone(),
                            method: r.method.clone(),
                            url: r.url.clone(),
                            got: None,
                        })
                        .collect(),
                    shown: 0,
                    headers: false,
                    body: None,
                    run,
                    scripts,
                });
                let n = sent.len();
                this.tell(
                    if n == 1 {
                        "Sending the request…".to_string()
                    } else {
                        format!("Sending {n} requests…")
                    },
                    false,
                    cx,
                );
                cx.notify();
            });
            if ok.is_err() {
                return;
            }
            for (n, r) in sent.into_iter().enumerate() {
                let got = cx
                    .background_executor()
                    .spawn(async move { api::send(&r) })
                    .await;
                let still = this.update(cx, |this, cx| {
                    let Some(a) = this.answers.as_mut().filter(|a| a.run == run) else {
                        return false;
                    };
                    a.list[n].got = Some(got);
                    if n == a.shown {
                        a.body = None;
                    }
                    cx.notify();
                    true
                });
                if !matches!(still, Ok(true)) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                let Some(a) = this.answers.as_ref() else {
                    return;
                };
                let failed = a
                    .list
                    .iter()
                    .filter(|a| matches!(a.got, Some(Err(_))))
                    .count();
                let words = match (a.list.len(), failed) {
                    (1, 0) => "Answered.".to_string(),
                    (1, _) => "The request wasn't answered.".to_string(),
                    (n, 0) => format!("All {n} answered."),
                    (n, f) => format!("{} of {n} answered.", n - f),
                };
                let words = if a.scripts {
                    format!("{words} Their scripts weren't run: Ferry sends requests as written.")
                } else {
                    words
                };
                this.tell(words, failed > 0, cx);
            });
        })
        .detach();
    }

    /// Shows answer `n` of the run.
    fn show_answer(&mut self, n: usize, headers: bool, cx: &mut Context<Self>) {
        if let Some(a) = self.answers.as_mut() {
            if a.shown != n || a.headers != headers {
                a.shown = n;
                a.headers = headers;
                a.body = None;
            }
        }
        cx.notify();
    }

    /// The answers' strip under the text, or None before a run.
    pub(super) fn answers_view(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let a = self.answers.as_mut()?;
        let shown = a.shown.min(a.list.len().saturating_sub(1));
        let headers = a.headers;
        // The body (or headers) in a box of its own, made again when another is shown.
        if a.body.is_none() {
            let (text, lang) = match &a.list[shown].got {
                None => (String::new(), None),
                Some(Err(e)) => (e.clone(), None),
                Some(Ok(r)) if headers => (
                    r.headers
                        .iter()
                        .map(|(k, v)| format!("{k}: {v}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    None,
                ),
                Some(Ok(r)) => (r.shown_body(), lang_of(r)),
            };
            a.body = Some(cx.new(|cx| Editor::read_box(text, lang, cx)));
        }
        let body = a.body.clone()?;
        let me = cx.entity().downgrade();

        let mut tabs = div()
            .id("api-answer-tabs")
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll();
        for (n, ans) in a.list.iter().enumerate() {
            let (mark, colour) = match &ans.got {
                None => ("…".to_string(), t.muted),
                Some(Err(_)) => ("failed".to_string(), t.danger),
                Some(Ok(r)) => (
                    r.status.to_string(),
                    match r.status {
                        200..=299 => t.ok,
                        300..=399 => t.muted,
                        400..=499 => t.warn,
                        _ => t.danger,
                    },
                ),
            };
            let me = me.clone();
            tabs = tabs.child(
                div()
                    .id(("api-answer", n))
                    .flex()
                    .flex_row()
                    .flex_none()
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .when(n == shown, |d| d.bg(t.selected))
                    .hover(|d| d.bg(t.hover))
                    .child(div().text_color(colour).child(mark))
                    .child(div().text_color(t.text).child(ans.name.clone()))
                    .on_click(move |_, _, cx| {
                        let _ = me.update(cx, |this, cx| this.show_answer(n, headers, cx));
                    }),
            );
        }

        let ans = &a.list[shown];
        let line: SharedString = match &ans.got {
            None => format!("{} {}  ·  waiting for the answer…", ans.method, ans.url),
            Some(Err(_)) => format!("{} {}", ans.method, ans.url),
            Some(Ok(r)) => format!(
                "{} {}  ·  {} {}  ·  {} ms  ·  {}{}",
                ans.method,
                ans.url,
                r.status,
                r.reason,
                r.took.as_millis(),
                size(r.size),
                if r.cut {
                    " (only the first 16 MB kept)"
                } else {
                    ""
                },
            ),
        }
        .into();
        let pick = |id: &'static str, words: &'static str, on: bool| {
            let me = me.clone();
            div()
                .id(id)
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .text_color(if on { t.text } else { t.muted })
                .when(on, |d| d.bg(t.selected))
                .hover(|d| d.bg(t.hover))
                .child(words)
                .on_click(move |_, _, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.show_answer(shown, id == "api-headers", cx)
                    });
                })
        };
        let close = me.clone();
        Some(
            div()
                .debug_selector(|| ANSWERS.key.into())
                .relative()
                .map(|d| match crate::split::dragged(ANSWERS.key, cx) {
                    Some(h) => d.h(px(h)),
                    None => d.h(gpui::relative(0.4)),
                })
                .max_h(gpui::relative(0.85))
                .flex_none()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(t.line)
                .bg(t.bg)
                .text_sm()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .child(tabs)
                        .child(pick("api-body", "Body", !headers))
                        .child(pick("api-headers", "Headers", headers))
                        .child(icon_button(
                            "api-answers-close",
                            Icon::Close,
                            "Close the answers",
                            true,
                            t,
                            move |_, _, cx| {
                                let _ = close.update(cx, |this, cx| {
                                    this.answers = None;
                                    cx.notify();
                                });
                            },
                        )),
                )
                .child(
                    div()
                        .px_3()
                        .pb_1()
                        .font_family(MONO)
                        .text_color(t.muted)
                        .truncate()
                        .child(line),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .border_t_1()
                        .border_color(t.line)
                        .child(body),
                )
                .child(crate::split::edge(&ANSWERS))
                .into_any_element(),
        )
    }

    /// The text with the answers under it, resized by dragging their top edge.
    pub(super) fn with_answers(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let answers = self.answers_view(cx);
        div()
            .key_context(KEYS_CONTEXT)
            .on_action(cx.listener(|this, _: &RunRequests, _, cx| this.run_requests(cx)))
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.text.clone()),
            )
            .children(answers)
            .on_drag_move(crate::split::follow(ANSWERS))
            .on_drop(crate::split::done)
            .into_any_element()
    }
}

/// What a body is coloured as, from its Content-Type.
fn lang_of(r: &Response) -> Option<&'static str> {
    let kind = r
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_ascii_lowercase())?;
    Some(if kind.contains("json") {
        "json"
    } else if kind.contains("html") {
        "html"
    } else if kind.contains("xml") {
        "xml"
    } else if kind.contains("javascript") {
        "js"
    } else if kind.contains("css") {
        "css"
    } else {
        return None;
    })
}

fn size(n: usize) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1 << 20 => format!("{:.1} KB", n as f64 / 1024.),
        n => format!("{:.1} MB", n as f64 / (1 << 20) as f64),
    }
}
