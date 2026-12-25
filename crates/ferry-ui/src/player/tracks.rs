//! The player's subtitle files: finding, reading and showing them, and the subtitles menu.

use super::*;

impl PlayerView {
    /// Shows the subtitle file `i` of `tracks` too, read in the background; with as many shown
    /// as there can be, in place of the first of them.
    pub(super) fn show_track(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.subs_on.iter().any(|(j, _)| *j == i) {
            return;
        }
        let Some(t) = self.tracks.get(i) else {
            return;
        };
        // Those inside the video are read once ffmpeg's address for it is there (`add_inner`).
        let now = t.inner.is_none() || self.input.is_some();
        if self.subs_on.len() >= subs::SHOWN_MAX {
            self.subs_on.remove(0);
        }
        self.subs_on.push((i, vec![]));
        self.sub_error = None;
        cx.notify();
        if now {
            self.read_track(i, cx);
        }
    }

    /// Reads the cues of the subtitles `i` of `tracks`, shown, in the background.
    fn read_track(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(Track {
            name,
            path,
            dev,
            inner,
            ..
        }) = self.tracks.get(i).cloned()
        else {
            return;
        };
        let input = self.input.clone();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    let vtt = match (inner, input) {
                        (Some(at), Some(input)) => decode::sub_text(&input, at),
                        (Some(_), None) => Err("The video isn't open yet.".into()),
                        (None, _) => subs::read(&dev, &path),
                    };
                    vtt.map(|v| subs::cues(&v))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Found by name: the list may have changed while it was read.
                let Some(i) = this.tracks.iter().position(|t| t.name == name) else {
                    return;
                };
                let Some(at) = this.subs_on.iter().position(|(j, _)| *j == i) else {
                    return;
                };
                match read {
                    Ok(c) => this.subs_on[at].1 = c,
                    Err(e) => {
                        this.subs_on.remove(at);
                        this.sub_error = Some(format!("Couldn't show the subtitles: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn hide_track(&mut self, i: usize, cx: &mut Context<Self>) {
        self.subs_on.retain(|(j, _)| *j != i);
        cx.notify();
    }

    /// Shows the subtitle files `on` in place of those shown.
    pub(super) fn set_shown(&mut self, on: Vec<usize>, cx: &mut Context<Self>) {
        self.subs_on.clear();
        self.sub_error = None;
        for i in on {
            self.show_track(i, cx);
        }
        cx.notify();
    }

    /// Adds the subtitles inside the video, found when it was opened, and reads those already
    /// picked to show.
    pub(super) fn add_inner(&mut self, found: &[decode::InnerSub], cx: &mut Context<Self>) {
        for s in found {
            if !self.tracks.iter().any(|t| t.name == s.name) {
                self.tracks.push(Track {
                    name: s.name.clone(),
                    path: self.media.path.clone(),
                    dev: self.media.dev.clone(),
                    inner: Some(s.index),
                    lang: s.lang.clone(),
                });
            }
        }
        let waiting: Vec<usize> = self
            .subs_on
            .iter()
            .filter(|(i, c)| c.is_empty() && self.tracks[*i].inner.is_some())
            .map(|(i, _)| *i)
            .collect();
        for i in waiting {
            self.read_track(i, cx);
        }
        self.tracks_found(cx);
    }

    /// One look for subtitles is done; when both are, those to show first are shown, unless
    /// some were picked already.
    pub(super) fn tracks_found(&mut self, cx: &mut Context<Self>) {
        self.finding = self.finding.saturating_sub(1);
        if self.finding == 0 && !self.subs_picked {
            let first = self.first_tracks(cx);
            self.set_shown(first, cx);
        }
    }

    /// Adds a subtitle file, in place of one with the same name; its index.
    pub(super) fn add_track(&mut self, t: Track) -> usize {
        match self.tracks.iter().position(|o| o.name == t.name) {
            Some(i) => {
                self.tracks[i] = t;
                // Read again, as the file may differ.
                self.subs_on.retain(|(j, _)| *j != i);
                i
            }
            None => {
                self.tracks.push(t);
                self.tracks.len() - 1
            }
        }
    }

    /// Subtitle files dropped on the player, from `src` ("pc" for the computer): added and
    /// shown.
    pub(super) fn take_drop(&mut self, src: &str, paths: &[String], cx: &mut Context<Self>) {
        let dev = if src == self.media.src {
            self.media.dev.clone()
        } else if src == "pc" {
            self.media.mac.clone()
        } else {
            self.sub_error =
                Some("Drop subtitle files from the computer or from beside the video.".into());
            cx.notify();
            return;
        };
        let subs: Vec<&String> = paths
            .iter()
            .filter(|p| subs::is_subtitle(ferry_core::device::basename(p)))
            .collect();
        if subs.is_empty() {
            self.sub_error = Some("Only .srt, .sub and .vtt files can be dropped here.".into());
            cx.notify();
            return;
        }
        for path in subs {
            let name = ferry_core::device::basename(path).to_string();
            self.subs_picked = true;
            let i = self.add_track(Track::file(name.clone(), path.clone(), dev.clone()));
            self.show_track(i, cx);
            self.flash(format!("Subtitles: {name}"), cx);
        }
    }

    /// C: the subtitles off, or back on (those shown last, else `first_tracks`).
    pub(super) fn toggle_subs(&mut self, cx: &mut Context<Self>) {
        if self.tracks.is_empty() {
            self.flash(
                "No subtitles. Drop a .srt or .sub file on the video.".into(),
                cx,
            );
            return;
        }
        self.subs_picked = true;
        if !self.subs_on.is_empty() {
            self.last_shown = self.subs_on.iter().map(|(i, _)| *i).collect();
            self.set_shown(vec![], cx);
            self.flash("Subtitles off".into(), cx);
            return;
        }
        let n = self.tracks.len();
        let last: Vec<usize> = self.last_shown.iter().copied().filter(|i| *i < n).collect();
        let on = if last.is_empty() {
            self.first_tracks(cx)
        } else {
            last
        };
        let names: Vec<&str> = on
            .iter()
            .filter_map(|&i| self.tracks.get(i).map(|t| t.name.as_str()))
            .collect();
        if !names.is_empty() {
            let words = format!("Subtitles: {}", names.join(", "));
            self.flash(words, cx);
        }
        self.set_shown(on, cx);
    }

    /// The subtitle files shown first: one in each of the languages in Settings > Media, in
    /// that order; none of them there, the first file.
    pub(super) fn first_tracks(&self, cx: &App) -> Vec<usize> {
        let langs: Vec<Option<String>> = self.tracks.iter().map(|t| t.lang.clone()).collect();
        let prefs = subs::pref_langs(&crate::settings::prefs(cx).sub_langs);
        subs::shown_first(&langs, &prefs)
    }

    /// The subtitles menu: Off, then each file, ticked when shown; drawn over what's drawn
    /// with a lower `priority`.
    pub(super) fn subs_menu_view(
        &self,
        priority: usize,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let at = self.subs_menu?;
        let t = theme(cx);
        let shown: Vec<usize> = self.subs_on.iter().map(|(i, _)| *i).collect();
        let mut m = crate::widgets::menu_box(t).child(crate::widgets::menu_item(
            "subs-off",
            if shown.is_empty() {
                Icon::Check
            } else {
                Icon::Blank
            },
            "Off",
            "",
            true,
            t,
            cx.listener(|this, _, _, cx| {
                this.subs_menu = None;
                this.subs_picked = true;
                this.set_shown(vec![], cx);
                this.flash("Subtitles off".into(), cx);
            }),
        ));
        for (i, Track { name, .. }) in self.tracks.iter().enumerate() {
            let on = shown.contains(&i);
            m = m.child(crate::widgets::menu_item(
                ("subs-track", i),
                if on { Icon::Check } else { Icon::Blank },
                name.clone(),
                if shown.get(1) == Some(&i) { "top" } else { "" },
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.subs_picked = true;
                    if on {
                        this.hide_track(i, cx)
                    } else {
                        this.show_track(i, cx);
                        let words = format!("Subtitles: {}", this.tracks[i].name);
                        this.flash(words, cx);
                    }
                }),
            ));
        }
        // The note is as wide as the menu its items make (no width of its own, at least all of
        // the menu's), so it neither widens the menu nor wraps narrower than it.
        let m = m.child(crate::widgets::separator(t)).child(
            div()
                .w_0()
                .min_w_full()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(t.muted)
                .child("Up to two at once: the second shows at the top. Those in the video take a moment to read."),
        );
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("subs-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.subs_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(priority),
        )
    }
}
