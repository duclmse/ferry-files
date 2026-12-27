//! Files connected computers download from web addresses themselves: starting one, and a row in
//! the notifications for each that's going, those started before Ferry was too.

use super::notes::row;
use super::transfers::{Rate, pace_words};
use super::*;
use crate::folder::human_size;
use crate::pane::Said;
use ferry_core::files::web::{self, Ask, Download, End, Follow, State, Told};
use std::cell::RefCell;
use std::time::Instant;

/// The downloads of one connected computer.
pub(super) struct Theirs {
    follow: Arc<Follow>,
    rates: RefCell<HashMap<String, Rate>>,
}

/// What to say of a download that ended on computer `on`, and whether it's an error.
fn end_words(on: &str, end: &End) -> (String, bool) {
    let name = |d: &Download| format!("“{}”", basename(&d.path));
    match end {
        End::Over(d) => match &d.state {
            State::Failed(why) => (
                format!("{} wasn't downloaded from {}: {why}", name(d), d.host),
                true,
            ),
            State::Cancelled => (format!("Stopped downloading {}.", name(d)), false),
            _ => (
                format!("{on} downloaded {} from {}.", name(d), d.host),
                false,
            ),
        },
        End::Gone(d) => (
            format!(
                "{} wasn't downloaded: fsd on {on} was started again meanwhile. Download it again.",
                name(d)
            ),
            true,
        ),
        End::Unreached(d) => (
            format!(
                "{on} can't be reached, so it isn't known how the download of {} goes.",
                name(d)
            ),
            true,
        ),
    }
}

/// How far a download is, for its row, and as a part of 1.
fn how_far(d: &Download) -> (String, f32) {
    match (&d.state, d.total) {
        (State::Waiting, _) => ("Waiting for the downloads before it…".into(), 0.),
        (_, 0) => (human_size(d.done), 0.),
        (_, total) => {
            let part = (d.done as f64 / total as f64).clamp(0., 1.);
            (
                format!(
                    "{} of {}, {:.0}%",
                    human_size(d.done),
                    human_size(total),
                    part * 100.
                ),
                part as f32,
            )
        }
    }
}

impl Ferry {
    fn web_label(&self, src: &str) -> String {
        let c = self.conns.iter().find(|c| c.id == src);
        c.map(|c| c.label.clone()).unwrap_or_default()
    }

    fn web_say(&mut self, src: &str, (words, error): (String, bool), cx: &mut Context<Self>) {
        let place = self.web_label(src);
        let said = Said::new(words, error);
        self.notes.update(cx, |n, cx| n.say(said, place, None, cx));
    }

    /// Asks for the address of a file for computer `src` to download into `folder`.
    pub(super) fn web_ask(&mut self, src: String, folder: String, cx: &mut Context<Self>) {
        let on = self.web_label(&src);
        let this = cx.weak_entity();
        let done = move |ask: Ask, _: &mut Window, cx: &mut gpui::App| {
            let src = src.clone();
            let _ = this.update(cx, |this, cx| this.web_start(src, ask, cx));
        };
        crate::ask::web::ask_for(on, folder, done, cx);
    }

    fn web_start(&mut self, src: String, ask: Ask, cx: &mut Context<Self>) {
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => return self.web_say(&src, (e, true), cx),
        };
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { dev.download_from_web(&ask) })
                .await;
            let _ = this.update(cx, |this, cx| match r {
                Ok(d) => {
                    // Disconnected as it answered: the download goes on there.
                    if this.st.source(Some(&src)).is_err() {
                        return;
                    }
                    let ended = this.web_theirs(&src).follow.started(d);
                    if let Some(end) = ended {
                        this.web_ended(&src, end, cx);
                    }
                    this.web_follow(&src, cx);
                    cx.notify();
                }
                Err(e) => this.web_say(&src, (format!("Not downloaded: {e}"), true), cx),
            });
        })
        .detach();
    }

    fn web_theirs(&mut self, src: &str) -> &Theirs {
        self.web.entry(src.to_string()).or_insert_with(|| Theirs {
            follow: Default::default(),
            rates: Default::default(),
        })
    }

    /// Follows the downloads of computer `src`, if it does them, until there are none.
    pub(super) fn web_follow(&mut self, src: &str, cx: &mut Context<Self>) {
        use futures::StreamExt;
        let Ok(dev) = self.st.source(Some(src)) else {
            return;
        };
        if !dev.web_downloads() {
            return;
        }
        let follow = self.web_theirs(src).follow.clone();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Told>();
        // A thread of its own: it waits on the computer for as long as a download takes.
        std::thread::spawn({
            let follow = follow.clone();
            move || follow.run(&dev, &mut |t| tx.unbounded_send(t).is_ok())
        });
        let src = src.to_string();
        cx.spawn(async move |this, cx| {
            while let Some(told) = rx.next().await {
                let r = this.update(cx, |this, cx| {
                    let same = this.web.get(&src);
                    // Disconnected: what it still tells is of no use.
                    if !same.is_some_and(|w| Arc::ptr_eq(&w.follow, &follow)) {
                        return;
                    }
                    if let Told::Ended(end) = told {
                        this.web_ended(&src, end, cx);
                    }
                    cx.notify();
                });
                if r.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn web_ended(&mut self, src: &str, end: End, cx: &mut Context<Self>) {
        let (End::Over(d) | End::Gone(d) | End::Unreached(d)) = &end;
        if let Some(w) = self.web.get(src) {
            w.rates.borrow_mut().remove(&d.id);
        }
        if d.state == State::Finished {
            let dir = dirname(&d.path).to_string();
            for p in &self.every() {
                p.update(cx, |p, cx| {
                    if p.src == src {
                        p.relist_if_shown(&[&dir], cx);
                    }
                });
            }
        }
        let words = end_words(&self.web_label(src), &end);
        self.web_say(src, words, cx);
    }

    /// Computer `src` was disconnected: its downloads go on, and are shown again with it.
    pub(super) fn web_forget(&mut self, src: &str) {
        if let Some(w) = self.web.remove(src) {
            w.follow.stop();
        }
    }

    fn web_cancel(&mut self, src: String, id: String, cx: &mut Context<Self>) {
        let Ok(dev) = self.st.source(Some(&src)) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { web::cancel(&dev, &id) })
                .await;
            if let Err(e) = r {
                let _ = this.update(cx, |this, cx| {
                    this.web_say(&src, (format!("Not stopped: {e}"), true), cx)
                });
            }
        })
        .detach();
    }

    /// A row for each download going on, on every computer connected, for the notifications.
    pub(super) fn web_rows(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme(cx);
        let mut srcs: Vec<&String> = self.web.keys().collect();
        srcs.sort();
        let mut rows = vec![];
        for src in srcs {
            let theirs = &self.web[src];
            let (live, away) = theirs.follow.live();
            let on = self.web_label(src);
            for d in live {
                let doing = format!("{on} is downloading “{}”", basename(&d.path));
                let (words, part) = how_far(&d);
                let pace = (d.state == State::Running && away.is_none())
                    .then(|| {
                        let mut rates = theirs.rates.borrow_mut();
                        let rate = rates.entry(d.id.clone()).or_default();
                        rate.add(Instant::now(), d.done)
                    })
                    .flatten()
                    .map(|s| pace_words(s, d.total.saturating_sub(d.done)));
                let right = match (&away, pace) {
                    (Some(_), _) => format!("{on} doesn't answer. Asking again…"),
                    (None, Some(p)) => p,
                    (None, None) => format!("from {}", d.host),
                };
                let (src, id) = (src.clone(), d.id.clone());
                let key = format!("web-{src}-{id}");
                rows.push(
                    row(t)
                        .id(SharedString::from(key.clone()))
                        .role(gpui::Role::ProgressIndicator)
                        .aria_label(doing.clone())
                        .aria_value(words.clone())
                        .aria_numeric_value(f64::from(part * 100.))
                        .aria_min_numeric_value(0.)
                        .aria_max_numeric_value(100.)
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .child(doing),
                                )
                                .child(icon_button(
                                    SharedString::from(format!("{key}-stop")),
                                    Icon::Stop,
                                    "Stop: what came of it is deleted",
                                    true,
                                    t,
                                    cx.listener(move |this, _, _, cx| {
                                        this.web_cancel(src.clone(), id.clone(), cx)
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .h(px(4.))
                                .w_full()
                                .rounded(px(2.))
                                .bg(t.hover_strong)
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(part))
                                        .rounded(px(2.))
                                        .bg(t.accent),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .text_xs()
                                .text_color(t.muted)
                                .child(div().flex_1().min_w_0().truncate().child(words))
                                .child(div().flex_none().child(right)),
                        )
                        .into_any_element(),
                );
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(done: u64, total: u64, state: State) -> Download {
        Download {
            id: "1".into(),
            path: "/in/a.iso".into(),
            host: "example.com".into(),
            done,
            total,
            state,
        }
    }

    #[test]
    fn how_far_a_download_is() {
        assert_eq!(
            how_far(&d(512, 2048, State::Running)),
            ("512 B of 2.0 KB, 25%".into(), 0.25)
        );
        assert_eq!(how_far(&d(512, 0, State::Running)), ("512 B".into(), 0.));
        // More than the server said there was.
        assert_eq!(how_far(&d(3, 2, State::Running)).1, 1.);
        assert!(how_far(&d(0, 0, State::Waiting)).0.starts_with("Waiting"));
    }

    #[test]
    fn how_a_download_ended_is_said() {
        let over = |s| end_words("Den", &End::Over(d(2, 2, s)));
        assert_eq!(
            over(State::Finished),
            ("Den downloaded “a.iso” from example.com.".into(), false)
        );
        assert_eq!(
            over(State::Failed("The disk is full.".into())),
            (
                "“a.iso” wasn't downloaded from example.com: The disk is full.".into(),
                true
            )
        );
        assert!(!over(State::Cancelled).1);
        assert!(end_words("Den", &End::Gone(d(1, 2, State::Running))).1);
        assert!(end_words("Den", &End::Unreached(d(1, 2, State::Running))).1);
    }
}
