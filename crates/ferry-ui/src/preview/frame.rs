//! What each frame settles before drawing: the picture's size and turned copy, full screen,
//! and the room the picture has.

use super::*;

impl Preview {
    /// Settles what drawing this frame needs: old images dropped, focus, the picture's size
    /// (and its turned copy, sharper copy or tiles asked for), full screen and the room.
    pub(super) fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for old in std::mem::take(&mut self.doomed) {
            cx.drop_image(old, Some(window));
        }
        for i in std::mem::take(&mut self.doomed_decodes) {
            if let Some(r) = i.clone().get_render_image(window, cx) {
                cx.drop_image(r, Some(window));
            }
            i.remove_asset(cx);
        }
        if std::mem::take(&mut self.refocus_text) {
            window.focus(&self.focus, cx);
        }
        if self.focus_shown {
            self.focus_content(window, cx);
        }
        if std::mem::take(&mut self.leave_os_full) && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        // A picture's size, its own (from its header, else as decoded) and turned, and the
        // turned copy when it's turned.
        self.swap_picture(window, cx);
        let mut natural = None;
        let mut soft = false;
        let mut tile_turns = None;
        if let Shown::Picture(_, image, dims) = &self.shown {
            let (image, dims) = (image.clone(), *dims);
            let decoded = image.render(window, cx);
            self.pic_render = decoded.clone();
            let size = decoded.as_ref().map(|r| {
                let s = r.size(0);
                (s.width.0 as f32, s.height.0 as f32)
            });
            let own = natural_size(dims, size);
            if self.turns == 0 {
                self.turning = None;
                if let Some((_, old)) = self.turned.take() {
                    cx.drop_image(old, Some(window));
                }
            } else if self.turned.as_ref().map(|x| x.0) != Some(self.turns)
                && self.turning != Some(self.turns)
            {
                // Turned off the UI thread; until it's done the picture shows as it was.
                if let Some(r) = decoded {
                    self.turning = Some(self.turns);
                    let (turns, asked) = (self.turns, self.asked);
                    cx.spawn(async move |this, cx| {
                        let out = cx
                            .background_executor()
                            .spawn(async move { turn(&r, turns) })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.asked != asked || this.turns != turns {
                                return;
                            }
                            if let Some(img) = out {
                                if let Some((_, old)) = this.turned.take() {
                                    // Freed at the next render: the frame on screen has it.
                                    this.doomed.push(old);
                                }
                                this.turned = Some((turns, Arc::new(img)));
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            let drawn_turns = match &self.turned {
                Some((t, _)) => *t,
                None => 0,
            };
            natural = own.map(|s| turned_size(s, drawn_turns));
            // Zoomed past the shrunk copy: the file's own pixels are wanted.
            if let (Some(n), Some(d)) = (natural, size) {
                let z = self.current_zoom(cx);
                soft = self.sharp == Sharp::No && too_soft(n, d, z);
                // Its own size is past what one texture holds: drawn in tiles over it.
                let d = turned_size(d, drawn_turns);
                if self.sharp == Sharp::Yes
                    && n.0.max(n.1) > thumbs::SIDE_MAX as f32
                    && too_soft(n, d, z)
                {
                    tile_turns = Some(drawn_turns);
                }
            }
        }
        self.nat = natural;
        if soft {
            self.want_original(cx);
        }
        if let Some(turns) = tile_turns {
            self.want_tiles(turns, cx);
        }
        // A paused GIF's frame is turned as the picture is.
        if let Some((i, turns, _)) = &self.tools.frame {
            if *turns != self.turns {
                let i = *i;
                self.show_frame(i, cx);
            }
        }
        self.want_details(cx);
        self.want_strip(cx);
        // Full screen only while a picture is shown, or the next one is being read.
        let next_is_picture = matches!(self.shown, Shown::Loading(_))
            && self.last.as_ref().is_some_and(|l| is_picture(&l.2.name));
        if self.full && !matches!(self.shown, Shown::Picture(..)) && !next_is_picture {
            self.set_full(false, window, cx);
        }
        // The stage measured is the picture card's, as last drawn: with no card drawn, the next
        // one may be another size (the pane resized meanwhile), so it's measured again before
        // the picture is placed. The comparison measures the same stage for its own.
        if !matches!(self.shown, Shown::Picture(..) | Shown::Compare(_)) {
            self.stage.set((0., 0.));
        }
        let full = self.full;
        {
            let (sw, sh) = self.stage.get();
            let pad = if full { 0. } else { 2. * PAD };
            self.room = ((sw - pad).max(0.), (sh - pad).max(0.));
            // Not before the stage is measured: fitted to no room, the picture is at its own
            // size, and the pan it starts from (its top, or its left) would be lost.
            if let (Some(n), true) = (self.nat, sw > 0. && sh > 0.) {
                let z = self.current_zoom(cx);
                self.pan = clamp_pan(self.pan, (n.0 * z, n.1 * z), self.room);
            }
        }
    }
}

impl Preview {
    /// What's shown takes the keyboard once it's there (`settle` asks each frame until it is):
    /// the player, the PDF, the book, the table or bytes, else the picture or text, which the
    /// preview's own focus is on.
    pub fn focus_when_shown(&mut self, cx: &mut Context<Self>) {
        self.focus_shown = true;
        cx.notify();
    }

    fn focus_content(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui::Focusable;
        let handle = match &self.shown {
            // Still being read or made: asked again next frame.
            Shown::Loading(_)
            | Shown::ToBytes(_)
            | Shown::ToEpub(_)
            | Shown::ToOffice(..)
            | Shown::Opened(..)
            | Shown::FontBytes(..)
            | Shown::ToPlayer(_) => return,
            Shown::Player(_, v) => Some(v.read(cx).focus.clone()),
            Shown::Pdf(_, v) => Some(v.focus_handle(cx)),
            Shown::Epub(_, v) => Some(v.focus_handle(cx)),
            Shown::Patch(_, v) => Some(v.focus_handle(cx)),
            Shown::Office(_, v) => Some(v.focus_handle(cx)),
            Shown::Bytes(_, v) => Some(v.focus_handle(cx)),
            Shown::Picture(..) | Shown::Text { .. } | Shown::Compare(_) => Some(self.focus.clone()),
            // Nothing there takes the keyboard: the files keep it.
            _ => None,
        };
        self.focus_shown = false;
        if let Some(h) = handle {
            window.focus(&h, cx);
        }
    }
}
