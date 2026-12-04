//! A video or sound file in the preview: the player (`player.rs`) inline, paused at first, with
//! ‹ › under it to go to the folder's media before and after. Without ffmpeg there's a plain
//! note and a button to open the file in its app. The decoding stops when something else is shown.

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

    /// The player for `e`, made on the UI thread.
    pub(super) fn open_player(&mut self, e: Entry, cx: &mut Context<Self>) -> Shown {
        let Some((key, dev, _)) = self.last.clone() else {
            return Shown::Nothing;
        };
        let (src, mac) = self
            .media_src
            .clone()
            .unwrap_or_else(|| ("mac".into(), dev.clone()));
        let m = Media {
            dev,
            path: e.path,
            size: e.size,
            mtime: e.mtime,
            on_computer: key == "mac",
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
        let view = cx.new(|cx| PlayerView::inline(m, cx));
        let shown = name.clone();
        // Popped out to a window of its own: the player here closes.
        self.view_sub = Some(cx.subscribe(&view, move |this, _, _: &PlayerEvent, cx| {
            this.showing = None;
            this.free_picture(cx);
            this.shown = Shown::Popped(shown.clone());
            cx.notify();
        }));
        Shown::Player(name, view)
    }

    /// Under the player: the media before and after this one in the folder.
    pub(super) fn media_bar(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::widgets::icon_button;
        div()
            .flex_none()
            .h(px(40.))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap_1()
            .child(icon_button(
                "media-prev",
                Icon::Back,
                "Previous video or sound in the folder",
                true,
                t,
                cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Step(-1))),
            ))
            .child(icon_button(
                "media-next",
                Icon::Forward,
                "Next video or sound in the folder",
                true,
                t,
                cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Step(1))),
            ))
    }

    /// The card shown when ffmpeg isn't there to play `e`.
    pub(super) fn no_ffmpeg(&self, e: &Entry, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let entry = e.clone();
        about(e, None, t)
            .child(
                div()
                    .pt_3()
                    .text_color(t.muted)
                    .child("Playing needs ffmpeg, and it isn't installed."),
            )
            .child(div().pt_2().child(crate::widgets::word_button(
                "media-outside",
                None,
                "Open in its app",
                false,
                t,
                cx.listener(move |_, _, _, cx| cx.emit(PreviewEvent::OpenOutside(entry.clone()))),
            )))
            .into_any_element()
    }
}

/// Whether the file starts like an MPEG transport stream (".ts" is also TypeScript): the sync
/// byte 0x47 at the start and one packet (188 bytes) on.
pub(super) fn is_transport_stream(dev: &Device, e: &Entry) -> bool {
    let at = |o: u64| {
        dev.read_range(&e.path, o, 1)
            .ok()
            .and_then(|b| b.first().copied())
    };
    at(0) == Some(0x47) && at(188) == Some(0x47)
}
