//! The Library panel: every EPUB under the pane's folder, with its title and authors, Check and
//! Make smaller.

use super::*;

pub enum LibraryEvent {
    Close,
    /// Open this book in the active pane.
    Open(Entry),
    /// A copy was made in this folder: panes showing it list it again.
    Changed(String),
}

pub struct LibraryView {
    src: String,
    dev: Arc<Device>,
    dir: String,
    books: Option<Vec<Entry>>,
    complete: bool,
    infos: HashMap<String, Result<Info, String>>,
    /// Each book's check, once asked for.
    checks: HashMap<String, Result<Vec<Issue>, String>>,
    note: Option<(String, bool)>,
}

impl EventEmitter<LibraryEvent> for LibraryView {}

impl LibraryView {
    pub fn new(
        src: String,
        dev: Arc<Device>,
        dir: String,
        hidden: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let (d, at) = (dev.clone(), dir.clone());
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { lib::library(&d, &at, hidden) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.complete = found.complete;
                this.books = Some(found.entries.clone());
                cx.notify();
                this.read_infos(found.entries, cx);
            });
        })
        .detach();
        LibraryView {
            src,
            dev,
            dir,
            books: None,
            complete: true,
            infos: HashMap::new(),
            checks: HashMap::new(),
            note: None,
        }
    }

    /// Each book's title and authors, one after another in the background.
    fn read_infos(&mut self, books: Vec<Entry>, cx: &mut Context<Self>) {
        let (src, dev) = (self.src.clone(), self.dev.clone());
        cx.spawn(async move |this, cx| {
            for e in books {
                let (s, d) = (src.clone(), dev.clone());
                let p = e.path.clone();
                let info = cx
                    .background_executor()
                    .spawn(async move { lib::info(&s, &d, &p, e.size, e.mtime) })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    this.infos.insert(e.path.clone(), info);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn check(&mut self, path: String, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        let p = path.clone();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { lib::check(&dev, &p) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.checks.insert(path, r);
                cx.notify();
            });
        })
        .detach();
    }

    fn shrink(&mut self, path: String, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        self.note = Some(("Making a smaller copy…".into(), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { lib::shrink(&dev, &path, 1600, 80) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match r {
                    Ok((s, Some(to))) => {
                        cx.emit(LibraryEvent::Changed(ferry_core::device::dirname(&to)));
                        (
                            format!(
                                "Made {}: {} instead of {}.",
                                ferry_core::device::basename(&to),
                                crate::folder::human_size(s.after),
                                crate::folder::human_size(s.before)
                            ),
                            false,
                        )
                    }
                    Ok((_, None)) => ("It wouldn't be any smaller.".into(), false),
                    Err(e) => (e, true),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for LibraryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let books = self.books.clone().unwrap_or_default();
        let n = books.len();
        let words = match &self.books {
            None => format!("Looking for books under {}…", self.dir),
            Some(b) if b.is_empty() => format!("No EPUB books under {}.", self.dir),
            Some(b) => format!(
                "{} books under {}{}",
                b.len(),
                self.dir,
                if self.complete {
                    ""
                } else {
                    " (the first ones)"
                }
            ),
        };
        let infos = self.infos.clone();
        let checks = self.checks.clone();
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
                    .bg(t.side)
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::FileText, t.muted))
                    .child(div().text_base().child("Library"))
                    .child(div().text_xs().text_color(t.muted).child(words))
                    .child(div().flex_1())
                    .child(icon_button(
                        "library-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(LibraryEvent::Close)),
                    )),
            )
            .when_some(self.note.clone(), |d, (w, bad)| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_color(if bad { t.danger } else { t.ok })
                        .child(w),
                )
            })
            .child(
                uniform_list(
                    "books",
                    n,
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        range
                            .map(|i| {
                                let e = books[i].clone();
                                let (title, by) = match infos.get(&e.path) {
                                    Some(Ok(info)) if !info.title.is_empty() => {
                                        (info.title.clone(), info.creators.join(", "))
                                    }
                                    Some(Ok(info)) => {
                                        (e.name.clone(), info.problem.clone().unwrap_or_default())
                                    }
                                    Some(Err(err)) => (e.name.clone(), err.clone()),
                                    None => (e.name.clone(), String::new()),
                                };
                                let check = match checks.get(&e.path) {
                                    None => None,
                                    Some(Err(err)) => Some((err.clone(), true)),
                                    Some(Ok(v)) if v.is_empty() => {
                                        Some(("Nothing wrong found.".to_string(), false))
                                    }
                                    Some(Ok(v)) => Some((
                                        v.iter()
                                            .take(3)
                                            .map(|x| x.text.clone())
                                            .collect::<Vec<_>>()
                                            .join(" · ")
                                            + &if v.len() > 3 {
                                                format!(" · and {} more", v.len() - 3)
                                            } else {
                                                String::new()
                                            },
                                        v.iter().any(|x| x.serious),
                                    )),
                                };
                                let (e1, p1, p2) = (e.clone(), e.path.clone(), e.path.clone());
                                div()
                                    .w_full()
                                    .h(px(54.))
                                    .px_3()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .border_b_1()
                                    .border_color(t.line)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div().truncate().child(SharedString::from(title)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.muted)
                                                    .truncate()
                                                    .child(SharedString::from(by)),
                                            )
                                            .when_some(check, |d, (w, bad)| {
                                                d.child(
                                                    div()
                                                        .text_xs()
                                                        .truncate()
                                                        .text_color(if bad {
                                                            t.danger
                                                        } else {
                                                            t.ok
                                                        })
                                                        .child(SharedString::from(w)),
                                                )
                                            }),
                                    )
                                    .child(word_button(
                                        ("book-check", i),
                                        None,
                                        "Check",
                                        false,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            this.check(p1.clone(), cx)
                                        }),
                                    ))
                                    .child(word_button(
                                        ("book-shrink", i),
                                        None,
                                        "Make smaller",
                                        false,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            this.shrink(p2.clone(), cx)
                                        }),
                                    ))
                                    .child(word_button(
                                        ("book-open", i),
                                        Some(Icon::FileText),
                                        "Open",
                                        true,
                                        t,
                                        cx.listener(move |_, _, _, cx| {
                                            cx.emit(LibraryEvent::Open(e1.clone()))
                                        }),
                                    ))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1(),
            )
    }
}
