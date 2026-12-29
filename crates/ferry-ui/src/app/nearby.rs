//! Nearby computers: the panel, files sent to one, and what one offers, asked about in the
//! notifications. A question over the window would take the keyboard: an Enter meant for
//! something else would then say yes to another computer.

use super::notes::row;
use super::*;
use crate::folder::human_size;
use crate::nearby::{NearbyEvent, NearbyView, Picked};
use crate::pane::Said;
use ferry_core::nearby::{self, Event, Nearby, Paired, Report, Sent, Take};
use std::sync::mpsc::Sender;

/// An offer of a paired computer's, waiting for an answer. Dropped, it's a no.
pub(super) struct Offered {
    from: String,
    words: String,
    answer: Sender<Take>,
}

#[derive(Default)]
pub(super) struct Near {
    /// Running once it was needed: receiving was left on, or the panel was opened.
    on: Option<Arc<Nearby>>,
    view: Option<gpui::WeakEntity<NearbyView>>,
    offer: Option<Offered>,
    /// The job of the offer taken last.
    taken: Option<u32>,
}

/// Where this computer's key and the paired ones are kept, beside the settings.
pub(super) fn dir() -> std::path::PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("ferry-ui-nearby-{}", std::process::id()));
    }
    let file = crate::store::file();
    file.parent().map(|p| p.to_path_buf()).unwrap_or_default()
}

fn count(n: u32) -> String {
    format!("{n} {}", if n == 1 { "file" } else { "files" })
}

/// Names and reasons, the first few.
fn reasons(v: &[(String, String)]) -> String {
    let mut all: Vec<String> = v
        .iter()
        .take(3)
        .map(|(n, why)| format!("“{n}”: {}", why.trim_end_matches('.')))
        .collect();
    if v.len() > 3 {
        all.push(format!("and {} more", v.len() - 3));
    }
    all.join("; ") + "."
}

fn offer_words(from: &str, names: &[String], more: usize, files: u32, bytes: u64) -> String {
    let mut list: Vec<String> = names.iter().map(|n| format!("“{n}”")).collect();
    if more > 0 {
        list.push(format!("{more} more"));
    }
    let list = match &list[..] {
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        l => l.concat(),
    };
    format!(
        "{from} offers {list} ({}, {}).",
        count(files),
        human_size(bytes)
    )
}

/// What to say of files that came, and whether it's an error.
fn received_words(from: &str, r: &Report) -> (String, bool) {
    let to = ferry_core::platform::shown_on("pc", &r.to);
    let mut w = match &r.lost {
        None => format!("Saved {} from {from} in {to}.", count(r.saved)),
        Some(why) if r.saved == 0 => format!("Nothing was saved from {from}: {why}"),
        Some(why) => format!(
            "Only {} from {from} came before it ended, saved in {to}: {why}",
            count(r.saved)
        ),
    };
    if !r.failed.is_empty() {
        w += &format!(" Not saved: {}", reasons(&r.failed));
    }
    (w, r.lost.is_some() || !r.failed.is_empty())
}

fn sent_words(to: &str, r: &Result<Sent, String>) -> (String, bool) {
    let s = match r {
        Ok(s) => s,
        Err(e) => return (format!("Not sent to {to}: {e}"), true),
    };
    let mut w = format!("Sent {} to {to}.", count(s.saved));
    let left: Vec<_> = s.failed.iter().chain(&s.skipped).cloned().collect();
    if !left.is_empty() {
        w += &format!(" Not sent: {}", reasons(&left));
    }
    (w, !left.is_empty())
}

impl Ferry {
    /// Nearby computers, running from the first time it's asked for. Starting it opens its small
    /// file, or makes it; the network waits for `nearby_start`.
    fn nearby_on(&mut self, cx: &mut Context<Self>) -> Result<Arc<Nearby>, String> {
        use futures::StreamExt;
        if let Some(n) = &self.near.on {
            return Ok(n.clone());
        }
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Event>();
        let near = Nearby::open(dir(), self.st.pc.clone(), move |ev| {
            let _ = tx.unbounded_send(ev);
        })?;
        let near = Arc::new(near);
        self.near.on = Some(near.clone());
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this
                    .update(cx, |this, cx| this.nearby_said(ev, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Ok(near)
    }

    /// Opens or closes its port as was asked for, away from the UI thread.
    fn nearby_start(&mut self, near: Arc<Nearby>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { near.start() })
                .await;
            let _ = this.update(cx, |this, cx| {
                let view = this.near.view.as_ref().and_then(|v| v.upgrade());
                match (r, view) {
                    (Ok(()), Some(v)) => v.update(cx, |v, cx| v.refresh(cx)),
                    (Ok(()), None) => {}
                    (Err(e), Some(v)) => v.update(cx, |v, cx| v.failed(e, cx)),
                    (Err(e), None) => this.nearby_tell(e, true, cx),
                }
            });
        })
        .detach();
    }

    /// At launch: receives again if that was left on.
    pub(super) fn nearby_again(&mut self, cx: &mut Context<Self>) {
        if !nearby::was_receiving(&dir()) {
            return;
        }
        match self.nearby_on(cx) {
            Ok(near) => self.nearby_start(near, cx),
            Err(e) => self.nearby_tell(e, true, cx),
        }
    }

    /// The Nearby computers panel, to send what was picked with `picked`.
    pub(super) fn open_nearby(&mut self, picked: Option<Picked>, cx: &mut Context<Self>) {
        let near = self.nearby_on(cx);
        let v = cx.new(|cx| NearbyView::new(near.clone(), picked.clone(), cx));
        let sub = cx.subscribe(&v, move |this, _, ev: &NearbyEvent, cx| {
            if let (NearbyEvent::Send(to), Some(p)) = (ev, &picked) {
                this.nearby_send(to.clone(), p.clone(), cx);
            }
            this.panel = None;
            cx.notify();
            // The files have the keyboard again; once this event is through, as it's told in the
            // middle of the window's own.
            let (handle, files) = (this.window, this.active_pane().read(cx).focus_handle(cx));
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| window.focus(&files, cx));
            });
        });
        self.near.view = Some(v.downgrade());
        if let Ok(near) = near {
            near.set_pairing(true);
            self.nearby_start(near.clone(), cx);
            // However the panel goes (closed, or another in its place), pairing ends with it.
            cx.observe_release(&v, move |this, _, cx| {
                let open = this.near.view.as_ref().and_then(|v| v.upgrade()).is_some();
                if !open {
                    near.set_pairing(false);
                    this.nearby_start(near.clone(), cx);
                }
            })
            .detach();
        }
        self.show_panel(v.into(), sub, cx);
    }

    fn nearby_tell(&mut self, words: String, error: bool, cx: &mut Context<Self>) {
        self.nearby_say(words, error, None, cx);
    }

    /// `nearby_tell`, its words naming folder `to`.
    fn nearby_say(
        &mut self,
        words: String,
        error: bool,
        to: Option<Named>,
        cx: &mut Context<Self>,
    ) {
        let said = Said {
            to,
            ..Said::new(words, error)
        };
        self.notes
            .update(cx, |n, cx| n.say(said, "Nearby computers".into(), None, cx));
    }

    pub(super) fn nearby_said(&mut self, ev: Event, cx: &mut Context<Self>) {
        let view = self.near.view.as_ref().and_then(|v| v.upgrade());
        match ev {
            Event::Changed => {
                if let Some(v) = view {
                    v.update(cx, |v, cx| v.refresh(cx));
                }
            }
            // Without the panel, the answer is dropped, which is a no.
            Event::Pairing { name, code, answer } => {
                if let Some(v) = view {
                    v.update(cx, |v, cx| v.ask_code(name, code, answer, cx));
                }
            }
            Event::Paired(r) => {
                if let Some(v) = view {
                    v.update(cx, |v, cx| v.paired_with(r, cx));
                }
            }
            Event::Offer {
                from,
                names,
                more,
                files,
                bytes,
                answer,
            } => {
                self.near.taken = None;
                self.near.offer = Some(Offered {
                    words: offer_words(&from, &names, more, files, bytes),
                    from,
                    answer,
                });
            }
            Event::OfferOver => {
                self.near.offer = None;
                // Taken just as it ended: nothing comes for it.
                if let Some(id) = self.near.taken.take() {
                    self.jobs.retain(|j| j.id != id);
                }
            }
            Event::Received { job, from, report } => {
                self.jobs.retain(|j| j.id != job);
                let (words, error) = received_words(&from, &report);
                if !report.tops.is_empty() {
                    let u = Undo::Copy {
                        to: "pc".into(),
                        made: report.tops.clone(),
                    };
                    self.did(format!("Files saved from {from}"), u);
                    for p in &self.every() {
                        p.update(cx, |p, cx| {
                            if p.src == "pc" {
                                p.relist_if_shown(&[&report.to], cx);
                            }
                        });
                    }
                }
                self.nearby_say(words, error, Some(Named::new("pc", &report.to)), cx);
            }
        }
        cx.notify();
    }

    /// A job for files sent or received, and what it's told with.
    fn nearby_job(
        &mut self,
        doing: String,
        waits: &'static str,
        cx: &mut Context<Self>,
    ) -> (u32, Arc<AtomicBool>, impl FnMut(Progress) + Send + 'static) {
        let id = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        self.jobs.push(Job {
            id,
            doing,
            to: None,
            waits,
            progress: progress.clone(),
            stop: stop.clone(),
            rate: Default::default(),
            again: None,
        });
        if self.jobs.len() == 1 {
            Self::tick(cx);
        }
        cx.notify();
        (id, stop, move |p| {
            if let Ok(mut slot) = progress.lock() {
                *slot = Some(p);
            }
        })
    }

    fn nearby_send(&mut self, to: Paired, picked: Picked, cx: &mut Context<Self>) {
        let (near, dev) = match (self.nearby_on(cx), self.st.source(Some(&picked.src))) {
            (Ok(n), Ok(d)) => (n, d),
            (Err(e), _) | (_, Err(e)) => return self.nearby_tell(e, true, cx),
        };
        let name = to.name.clone();
        let (id, stop, emit) =
            self.nearby_job(format!("Sending to {name}"), "Waiting for a yes there…", cx);
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { near.send(&to.print, &dev, &picked.paths, emit, stop) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.jobs.retain(|j| j.id != id);
                let (words, error) = sent_words(&name, &r);
                this.nearby_tell(words, error, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes the offer waiting, into folder `to` on this computer.
    pub(super) fn take_offer(&mut self, to: String, cx: &mut Context<Self>) {
        let Some(o) = self.near.offer.take() else {
            return;
        };
        let doing = format!("Receiving from {}", o.from);
        let (job, stop, emit) = self.nearby_job(doing, "Waiting for the first file…", cx);
        self.near.taken = Some(job);
        let take = Take {
            job,
            to,
            emit: Box::new(emit),
            stop,
        };
        if o.answer.send(take).is_err() {
            self.jobs.retain(|j| j.id != job);
            self.nearby_tell(format!("{}'s offer has ended.", o.from), true, cx);
        }
    }

    /// The offer waiting for an answer, for the notifications.
    pub(super) fn offer_row(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let o = self.near.offer.as_ref()?;
        let downloads = dirs::download_dir().map(|d| ferry_core::platform::app_path(&d));
        let pane = self.active_pane();
        let here = {
            let p = pane.read(cx);
            (p.src == "pc" && !ferry_core::inside::is_inside(&p.path)).then(|| p.path.clone())
        }
        .filter(|h| Some(h) != downloads.as_ref());
        let button =
            |id: &'static str, words: String, to: String, strong, cx: &mut Context<Self>| {
                word_button(
                    id,
                    None,
                    words,
                    strong,
                    t,
                    cx.listener(move |this, _, _, cx| this.take_offer(to.clone(), cx)),
                )
                .into_any_element()
            };
        let mut buttons = vec![];
        if let Some(d) = downloads {
            buttons.push(button(
                "offer-downloads",
                "Save in Downloads".into(),
                d,
                true,
                cx,
            ));
        }
        if let Some(h) = here {
            let name = crate::pane::folder_name(ferry_core::platform::COMPUTER, &h);
            buttons.push(button(
                "offer-here",
                format!("Save in {name}"),
                h,
                false,
                cx,
            ));
        }
        Some(
            row(t)
                .id("nearby-offer")
                .role(gpui::Role::Status)
                .aria_label(o.words.clone())
                .flex()
                .flex_col()
                .gap_1p5()
                .child(o.words.clone())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_1p5()
                        .children(buttons)
                        .child(word_button(
                            "offer-no",
                            None,
                            "Decline",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.near.offer = None;
                                cx.notify();
                            }),
                        )),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    #[test]
    fn an_offer_names_its_first_few() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            offer_words("Two", &n(&["a.txt"]), 0, 1, 5),
            "Two offers “a.txt” (1 file, 5 B)."
        );
        assert_eq!(
            offer_words("Two", &n(&["a", "b"]), 3, 9, 2048),
            "Two offers “a”, “b” and 3 more (9 files, 2.0 KB)."
        );
    }

    #[test]
    fn what_came_and_what_did_not_is_said() {
        let mut r = Report {
            to: "/tmp/in".into(),
            saved: 2,
            ..Default::default()
        };
        assert!(!received_words("Two", &r).1);
        r.failed.push(pair("x", "The disk is full."));
        let (w, error) = received_words("Two", &r);
        assert!(
            error && w.ends_with("Not saved: “x”: The disk is full."),
            "{w}"
        );
        r.lost = Some("The connection was cut.".into());
        assert!(
            received_words("Two", &r)
                .0
                .starts_with("Only 2 files from Two")
        );

        let s = Sent {
            saved: 1,
            failed: vec![],
            skipped: vec![pair("l", "It's a link.")],
        };
        let (w, error) = sent_words("Two", &Ok(s));
        assert_eq!(w, "Sent 1 file to Two. Not sent: “l”: It's a link.");
        assert!(error);
    }
}
