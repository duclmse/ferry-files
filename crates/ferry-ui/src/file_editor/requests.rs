//! A request file's requests run from its editor: ⌘↵ (Ctrl+Enter) sends the ones the selection
//! touches; with none, it marks the one the cursor is in, to be sent or another chosen, and their answers show under the text, or beside it. Reading and
//! sending are ferry-core's (`api`), on a background thread.

use super::FileEditor;
use crate::editor::{Chosen, Editor, Pieces, Runs};
use crate::icons::Icon;
use crate::theme::{MONO, theme};
use crate::widgets::icon_button;
use ferry_core::api::{self, Format, Response};
use gpui::{Context, Entity, SharedString, div, prelude::*, px};

gpui::actions!(requests, [RunRequests]);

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

/// The answers beside the text (`Prefs::answers_beside`): their width, as their left edge was
/// dragged.
const BESIDE: crate::split::Part = crate::split::Part {
    key: "api-answers-beside",
    from: crate::split::From::Right,
    min: 240.,
    rest: 240.,
};

/// One request sent, and its answer when it came.
pub struct Answer {
    pub(super) name: String,
    method: String,
    url: String,
    pub(super) got: Option<Result<Response, String>>,
    /// What its Lua scripts printed and found, when it has any.
    pub(super) script: Option<String>,
    /// Its post-script's assertions that failed, or the script failing (counted as one).
    pub(super) failed: usize,
}

/// What of the shown answer is shown.
#[derive(Clone, Copy, PartialEq)]
enum Show {
    Body,
    Headers,
    Script,
}

/// What a request's scripts did, as shown, and how many of its checks failed.
fn script_words(sent: &api::Sent) -> (Option<String>, usize) {
    let mut out = vec![];
    let mut failed = 0;
    for ran in [&sent.pre, &sent.post].into_iter().flatten() {
        match ran {
            Ok(ran) => {
                out.extend(ran.logs.iter().cloned());
                out.extend(ran.set.iter().map(|(k, v)| format!("set {k} = {v}")));
                out.extend(ran.unset.iter().map(|k| format!("took {k} away")));
            }
            Err(e) => {
                failed += 1;
                out.push(e.clone());
            }
        }
    }
    if let Some(Ok(post)) = &sent.post {
        if post.failures.is_empty() {
            out.push("All checks passed.".into());
        } else {
            failed += post.failures.len();
            out.extend(post.failures.iter().map(|f| format!("✗ {f}")));
        }
    }
    for (var, v) in &sent.captured {
        out.push(match v {
            Some(v) => format!("captured {var} = {v}"),
            None => format!("{var} wasn't captured: the answer hasn't it."),
        });
    }
    let ran = sent.pre.is_some() || sent.post.is_some() || !sent.captured.is_empty();
    (ran.then(|| out.join("\n")), failed)
}

/// What a run sent, and which answer is shown.
pub struct Answers {
    pub(super) list: Vec<Answer>,
    shown: usize,
    /// The shown answer's body, headers or script.
    show: Show,
    body: Option<Entity<Editor>>,
    /// Counts the runs, so one run over doesn't fill in the next one's answers.
    run: u64,
    /// Why the requests' JavaScript scripts aren't run, when they have some and they aren't.
    js: Option<String>,
    /// The environments beside the file, and the one used (None: hello_api's files together).
    envs: Vec<String>,
    env: Option<String>,
}

/// What was read of a file to be run.
enum Read {
    /// Its requests and variables, which of them to send, the environments beside it and the one used.
    Send(
        Vec<api::Request>,
        Box<api::Vars>,
        Vec<usize>,
        Vec<String>,
        Option<String>,
    ),
    /// Several, at these places in `text`: which one is asked.
    Choose {
        text: String,
        at: Vec<std::ops::Range<usize>>,
        flow: bool,
    },
}

/// Which requests a run sends.
enum Which {
    /// The ones these bytes touch.
    In(std::ops::Range<usize>),
    All,
    /// The file's one, or of several the one chosen; for a flow, all are marked first, as its
    /// steps need the ones before them.
    Ask {
        flow: bool,
    },
}

impl FileEditor {
    /// Run requests: sends the requests the selection touches, or the file's one; of several,
    /// the one at the cursor is marked first, to be sent or another chosen.
    pub(super) fn run_requests(&mut self, cx: &mut Context<Self>) {
        if self.text.update(cx, |e, cx| e.run_chosen(cx)) {
            return;
        }
        self.send_requests(None, cx);
    }

    /// A button in the gutter beside each request, which sends that one alone, when the file may
    /// have some.
    pub(super) fn offer_requests(&mut self, cx: &mut Context<Self>) {
        let name = ferry_core::device::basename(&self.path).to_string();
        let me = cx.entity().downgrade();
        let runs = api::may_have_requests(&name).then(|| Runs {
            noun: "request",
            tip: "Send this request",
            find: std::sync::Arc::new(move |text: &str| api::starts(&name, text)),
            run: std::rc::Rc::new(move |chosen: Chosen, cx| {
                let _ = me.update(cx, |this, cx| this.send_requests(Some(chosen), cx));
            }),
        });
        self.text.update(cx, |e, cx| e.set_runs(runs, cx));
    }

    /// Reads the file's requests and sends those `chosen` (None: as `run_requests` picks them),
    /// one after another, each answer shown as it comes.
    fn send_requests(&mut self, chosen: Option<Chosen>, cx: &mut Context<Self>) {
        let (text, sel) = {
            let e = self.text.read(cx);
            (e.all_text(), e.selected_range())
        };
        let name = ferry_core::device::basename(&self.path).to_string();
        // A curl command selected runs from any file.
        let (format, text, which) = match api::format(&name, &text) {
            Some(f) => {
                let which = match chosen {
                    Some(Some(at)) => Which::In(at),
                    Some(None) => Which::All,
                    None if sel.is_empty() => Which::Ask {
                        flow: f == Format::Flow,
                    },
                    None => Which::In(sel),
                };
                (f, text, which)
            }
            None if api::is_curl(&text[sel.clone()]) => {
                let t = text[sel].to_string();
                (Format::Curl, t, Which::All)
            }
            None => {
                self.tell(
                    "There are no requests here to run. Run requests works in .http, .rest, \
                     .bru, .har, .curl and .flow files, Postman, OpenCollection and OpenAPI files, and on \
                     a curl command selected.",
                    true,
                    cx,
                );
                return;
            }
        };
        // `< body.json` and the like are read beside a file of the computer's.
        let dir = (self.dev.place() == "pc" && !ferry_core::inside::is_inside(&self.path))
            .then(|| ferry_core::platform::native(&self.path))
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let run = self.answers.as_ref().map_or(0, |a| a.run) + 1;
        let env = self.answers.as_ref().and_then(|a| a.env.clone());
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    let got = api::read(format, &text, dir.as_deref())?;
                    let all = || (0..got.list.len()).collect::<Vec<_>>();
                    let picked = match which {
                        Which::In(at) => api::picked(&got.list, at),
                        Which::All => all(),
                        Which::Ask { flow } => {
                            let at = api::places(&got.list, &text);
                            // One whose place isn't found can't be marked, so with none found
                            // only a flow, which runs whole, is sent.
                            if got.list.len() > 1 && !at.is_empty() {
                                return Ok(Read::Choose { text, at, flow });
                            }
                            if got.list.len() == 1 || flow {
                                all()
                            } else {
                                vec![]
                            }
                        }
                    };
                    // An environment's values beat the file's own, as in hello_api.
                    let envs = dir.as_deref().map(api::environments).unwrap_or_default();
                    let env = env.filter(|e| envs.contains(e));
                    let beside = dir
                        .as_deref()
                        .map(|d| api::environment(d, env.as_deref()))
                        .unwrap_or_default();
                    let vars = api::Vars::new(got.vars, beside, env.as_deref());
                    Ok::<_, String>(Read::Send(got.list, Box::new(vars), picked, envs, env))
                })
                .await;
            let (list, vars, picked, envs, env) = match read {
                Ok(Read::Send(list, vars, picked, envs, env)) => (list, vars, picked, envs, env),
                Ok(Read::Choose { text, at, flow }) => {
                    let _ = this.update(cx, |this, cx| this.choose_request(text, at, flow, cx));
                    return;
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| this.tell(e, true, cx));
                    return;
                }
            };
            if picked.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    this.tell(
                        "No request to send here. Select the ones to run, and run again.",
                        true,
                        cx,
                    )
                });
                return;
            }
            let sent: Vec<api::Request> = picked.iter().map(|&n| list[n].clone()).collect();
            let js = match sent.iter().any(|r| r.js()) {
                true => {
                    let why = cx.background_executor().spawn(async { api::js_refusal() });
                    why.await
                }
                false => None,
            };
            // What scripts set reaches the requests after them, for this run.
            let all = vars.all();
            let vars = std::sync::Arc::new(std::sync::Mutex::new(vars));
            let ok = this.update(cx, |this, cx| {
                this.answers = Some(Answers {
                    list: sent
                        .iter()
                        .map(|r| {
                            let r = api::filled(r, &all);
                            Answer {
                                name: r.name,
                                method: r.method,
                                url: r.url,
                                got: None,
                                script: None,
                                failed: 0,
                            }
                        })
                        .collect(),
                    shown: 0,
                    show: Show::Body,
                    body: None,
                    run,
                    js,
                    envs,
                    env,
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
                let vars = vars.clone();
                let sent = cx
                    .background_executor()
                    .spawn(async move {
                        let mut vars = vars.lock().unwrap_or_else(|e| e.into_inner());
                        api::run(&r, &mut vars)
                    })
                    .await;
                let still = this.update(cx, |this, cx| {
                    let Some(a) = this.answers.as_mut().filter(|a| a.run == run) else {
                        return false;
                    };
                    let (script, failed) = script_words(&sent);
                    let ans = &mut a.list[n];
                    ans.method = sent.request.method;
                    ans.url = sent.request.url;
                    ans.script = script;
                    ans.failed = failed;
                    ans.got = Some(sent.got);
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
                let words = match &a.env {
                    Some(e) => format!("{words} Environment: {e}."),
                    None => words,
                };
                let checks: usize = a.list.iter().map(|a| a.failed).sum();
                let words = match checks {
                    0 => words,
                    1 => format!("{words} 1 check failed: see Script."),
                    n => format!("{words} {n} checks failed: see Script."),
                };
                let words = match &a.js {
                    Some(why) => format!("{words} Their JavaScript scripts weren't run: {why}"),
                    None => words,
                };
                this.tell(words, failed + checks > 0, cx);
            });
        })
        .detach();
    }

    /// Marks the request at the cursor (of a flow, all its steps) in the text, to be sent or
    /// another chosen.
    fn choose_request(
        &mut self,
        text: String,
        at: Vec<std::ops::Range<usize>>,
        flow: bool,
        cx: &mut Context<Self>,
    ) {
        let me = cx.entity().downgrade();
        self.text.update(cx, |e, cx| {
            // Typed in, or something selected, while the file was read: their places are gone.
            if e.all_text() != text || !e.selected_range().is_empty() {
                return;
            }
            let pieces = Pieces {
                at,
                noun: if flow { "step" } else { "request" },
                all: Some(flow),
                run: std::rc::Rc::new(move |chosen, cx| {
                    let _ = me.update(cx, |this, cx| this.send_requests(Some(chosen), cx));
                }),
            };
            e.choose(pieces, cx);
        });
    }

    /// Uses the next environment beside the file from the next run on (after the last: none).
    fn next_env(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.answers.as_mut() else {
            return;
        };
        let at = a
            .env
            .as_ref()
            .and_then(|e| a.envs.iter().position(|n| n == e));
        a.env = match at {
            None => a.envs.first().cloned(),
            Some(n) => a.envs.get(n + 1).cloned(),
        };
        let words = match &a.env {
            Some(e) => format!("The next run uses the {e} environment."),
            None => "The next run uses every .env file beside this one.".into(),
        };
        self.tell(words, false, cx);
        cx.notify();
    }

    /// Shows answer `n` of the run.
    fn show_answer(&mut self, n: usize, show: Show, cx: &mut Context<Self>) {
        if let Some(a) = self.answers.as_mut()
            && (a.shown != n || a.show != show)
        {
            a.shown = n;
            a.show = show;
            a.body = None;
        }
        cx.notify();
    }

    /// The answers' strip under the text or beside it, or None before a run.
    pub(super) fn answers_view(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let beside = crate::settings::prefs_ref(cx).answers_beside;
        let part = if beside { &BESIDE } else { &ANSWERS };
        let a = self.answers.as_mut()?;
        let shown = a.shown.min(a.list.len().saturating_sub(1));
        // An answer without scripts has no Script to show.
        let show = match a.show {
            Show::Script if a.list[shown].script.is_none() => Show::Body,
            s => s,
        };
        // The body (or headers) in a box of its own, made again when another is shown.
        if a.body.is_none() {
            let ans = &a.list[shown];
            let (text, lang) = match &ans.got {
                _ if show == Show::Script => (ans.script.clone().unwrap_or_default(), None),
                None => (String::new(), None),
                Some(Err(e)) => (e.clone(), None),
                Some(Ok(r)) if show == Show::Headers => (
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
                Some(Ok(r)) if ans.failed > 0 => (format!("{} ✗", r.status), t.danger),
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
                        let _ = me.update(cx, |this, cx| this.show_answer(n, show, cx));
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
        let has_script = ans.script.is_some();
        let env_pick = (!a.envs.is_empty()).then(|| {
            let me = me.clone();
            div()
                .id("api-env")
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .text_color(t.muted)
                .hover(|d| d.bg(t.hover))
                .child(format!("Env: {}", a.env.as_deref().unwrap_or("all")))
                .tooltip(|_, cx| {
                    crate::widgets::Tip::view(
                        "The environment the next run uses: click for the next one".into(),
                        cx,
                    )
                })
                .on_click(move |_, _, cx| {
                    let _ = me.update(cx, |this, cx| this.next_env(cx));
                })
        });
        let pick = |id: &'static str, words: &'static str, to: Show| {
            let on = show == to;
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
                    let _ = me.update(cx, |this, cx| this.show_answer(shown, to, cx));
                })
        };
        let close = me.clone();
        let text = gpui::Focusable::focus_handle(self.text.read(cx), cx);
        Some(
            div()
                .debug_selector(|| part.key.into())
                .relative()
                .map(|d| match (beside, crate::split::dragged(part.key, cx)) {
                    (true, Some(w)) => d.w(px(w)),
                    (true, None) => d.w(gpui::relative(0.5)),
                    (false, Some(h)) => d.h(px(h)),
                    (false, None) => d.h(gpui::relative(0.4)),
                })
                // The pane may be smaller than when it was dragged.
                .map(|d| match beside {
                    true => d.h_full().max_w(gpui::relative(0.85)).border_l_1(),
                    false => d.max_h(gpui::relative(0.85)).border_t_1(),
                })
                .flex_none()
                .flex()
                .flex_col()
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
                        .children(env_pick)
                        .child(pick("api-body", "Body", Show::Body))
                        .child(pick("api-headers", "Headers", Show::Headers))
                        .when(has_script, |d| {
                            d.child(pick("api-script", "Script", Show::Script))
                        })
                        .child(div().debug_selector(|| "api-answers-place".into()).child(
                            icon_button(
                                "api-answers-place",
                                if beside { Icon::SplitDown } else { Icon::Split },
                                if beside {
                                    "Show the answers under the text"
                                } else {
                                    "Show the answers beside the text"
                                },
                                true,
                                t,
                                move |_, window, cx| {
                                    let mut p = crate::settings::prefs(cx);
                                    p.answers_beside = !p.answers_beside;
                                    cx.set_global(p);
                                    window.dispatch_action(Box::new(crate::split::Remember), cx);
                                    window.refresh();
                                    window.focus(&text, cx);
                                },
                            ),
                        ))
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
                .child(crate::split::edge(part))
                .into_any_element(),
        )
    }

    /// The text with the answers under it or beside it, resized by dragging the edge between.
    pub(super) fn with_answers(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let answers = self.answers_view(cx);
        let beside = crate::settings::prefs_ref(cx).answers_beside;
        div()
            .key_context(KEYS_CONTEXT)
            .on_action(cx.listener(|this, _: &RunRequests, _, cx| this.run_requests(cx)))
            .size_full()
            .flex()
            .when(!beside, |d| d.flex_col())
            .child(
                div()
                    .debug_selector(|| "api-text".into())
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(self.text.clone()),
            )
            .children(answers)
            .on_drag_move(crate::split::follow(ANSWERS))
            .on_drag_move(crate::split::follow(BESIDE))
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
