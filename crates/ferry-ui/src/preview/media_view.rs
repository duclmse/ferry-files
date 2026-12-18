//! A video or sound file in the preview: the player (`player.rs`) inline, paused at first (or
//! playing, as Settings > Media says), with ‹ › beside its Play to go to the folder's media
//! before and after. Without ffmpeg there's a plain note and a button to open the file in its
//! app. The decoding stops when something else is shown.

use super::*;
use crate::player::{Media, PlayerEvent, PlayerView};

impl Preview {
    /// Tells the preview where the files it shows are (a pane's source key) and the computer's
    /// device, which the player needs to find subtitle files and to open itself in a window.
    pub fn media_from(&mut self, src: String, mac: Arc<Device>) {
        self.media_src = Some((src, mac));
    }

    /// Whether the file shown is a video or sound (so ‹ › go through the folder's media).
    pub fn showing_media(&self) -> bool {
        self.last
            .as_ref()
            .is_some_and(|l| !l.2.dir && crate::player::plays(&l.2.name))
            && matches!(
                self.shown,
                Shown::Player(..) | Shown::ToPlayer(_) | Shown::Loading(_) | Shown::NoFfmpeg(_)
            )
    }

    /// Whether a video or sound plays in the preview now.
    pub fn playing(&self, cx: &gpui::App) -> bool {
        matches!(&self.shown, Shown::Player(_, v) if v.read(cx).playing())
    }

    /// The preview was hidden: its player closes, letting go of the file (it goes on from
    /// there when shown again), and it's shown afresh then.
    pub fn let_go_media(&mut self, cx: &mut Context<Self>) {
        if matches!(self.shown, Shown::Player(..) | Shown::ToPlayer(_)) {
            self.free_picture(cx);
            self.view_sub = None;
            self.showing = None;
            self.shown = Shown::Nothing;
            cx.notify();
        }
    }

    /// Plays the file at `path`, opened: at once when the player is on it already, else once
    /// its player is made.
    pub fn play_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Shown::Player(_, v) = &self.shown {
            if v.read(cx).path() == path {
                v.update(cx, |p, cx| {
                    if !p.playing() {
                        p.toggle(cx);
                    }
                });
                return;
            }
        }
        self.play_next = Some(path.to_string());
    }

    /// The player for `e`, made on the UI thread.
    pub(super) fn open_player(&mut self, e: Entry, cx: &mut Context<Self>) -> Shown {
        let Some((key, dev, _)) = self.last.clone() else {
            return Shown::Nothing;
        };
        let (src, mac) = self
            .media_src
            .clone()
            .unwrap_or_else(|| ("pc".into(), dev.clone()));
        let on_computer = key == "pc" && !ferry_core::inside::is_inside(&e.path);
        let m = Media {
            dev,
            path: e.path,
            size: e.size,
            mtime: e.mtime,
            on_computer,
            name: e.name,
            src,
            mac,
            part: None,
        };
        self.player_for(m, cx)
    }

    /// The player for `m`, made on the UI thread; when it's popped out to a window of its own,
    /// the preview says so.
    pub(super) fn player_for(&mut self, m: Media, cx: &mut Context<Self>) -> Shown {
        let name = m.name.clone();
        let play = self.play_next.take().is_some_and(|p| p == m.path);
        let view = cx.new(|cx| PlayerView::inline(m, play, cx));
        let shown = name.clone();
        // Popped out to a window of its own: the player here closes.
        self.view_sub = Some(cx.subscribe(&view, move |this, _, ev: &PlayerEvent, cx| {
            if let PlayerEvent::Step(by) = ev {
                cx.emit(PreviewEvent::Step(*by));
                return;
            }
            this.showing = None;
            this.free_picture(cx);
            this.shown = Shown::Popped(shown.clone());
            cx.notify();
        }));
        Shown::Player(name, view)
    }

    /// The card shown when ffmpeg isn't there to play `e`.
    pub(super) fn no_ffmpeg(&self, e: &Entry, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let entry = e.clone();
        about(e, None, (None, None), t)
            .child(
                div()
                    .pt_3()
                    .text_color(t.muted)
                    .child("Playing needs ffmpeg, and it isn't installed."),
            )
            .child(div().pt_2().child(crate::widgets::icon_button(
                "media-outside",
                Icon::OpenOut,
                "Open in its app",
                true,
                t,
                cx.listener(move |_, _, _, cx| cx.emit(PreviewEvent::OpenOutside(entry.clone()))),
            )))
            .into_any_element()
    }
}

/// Whether the file starts like an MPEG transport stream (".ts" is also TypeScript): the sync
/// byte 0x47 at the start and one packet (188 bytes) on.
pub(super) fn is_transport_stream(dev: &Device, e: &Entry) -> bool {
    // One read for both bytes: a phone answers each read in its own round trip.
    dev.read_range(&e.path, 0, 189)
        .is_ok_and(|b| b.first() == Some(&0x47) && b.get(188) == Some(&0x47))
}
