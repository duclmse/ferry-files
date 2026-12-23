//! Players following their file through a rename (one, or Rename several) or a move: before it,
//! each player on the file (or in the folder renamed or moved) stops where it is and lets go of
//! the file, as Windows renames no file held open; after it, they read the file where it is now
//! (on another device too) and play on from there if they were playing. The players open in this run are kept here (weakly) to be found.

use super::*;
use gpui::{Entity, Global, WeakEntity};

#[derive(Default)]
struct Players(Vec<WeakEntity<PlayerView>>);

impl Global for Players {}

/// Notes a player made, to be found by a rename.
pub(super) fn note(me: WeakEntity<PlayerView>, cx: &mut App) {
    let all = &mut cx.default_global::<Players>().0;
    all.retain(|p| p.upgrade().is_some());
    all.push(me);
}

fn players(cx: &mut App) -> Vec<Entity<PlayerView>> {
    if !cx.has_global::<Players>() {
        return vec![];
    }
    let all = &mut cx.global_mut::<Players>().0;
    all.retain(|p| p.upgrade().is_some());
    all.iter().filter_map(|p| p.upgrade()).collect()
}

/// `path` with `old` (the file itself or a folder above it) renamed `new`; None when it isn't
/// `old` or under it.
fn moved(path: &str, old: &str, new: &str) -> Option<String> {
    if path == old {
        return Some(new.to_string());
    }
    let rest = path.strip_prefix(old)?.strip_prefix('/')?;
    Some(format!("{}/{rest}", new.trim_end_matches('/')))
}

/// Before `path` on `dev` is renamed: the players on it, or on a file under it, stop where they
/// are and let go of it. Whether there were any (the rename then retries a moment while they
/// let go).
pub fn let_go_of(dev: &Arc<Device>, path: &str, cx: &mut App) -> bool {
    let mut any = false;
    for p in players(cx) {
        p.update(cx, |p, cx| {
            if Arc::ptr_eq(&p.media.dev, dev) && moved(&p.media.path, path, path).is_some() {
                p.park(cx);
                any = true;
            }
        });
    }
    if any {
        decode::let_go();
    }
    any
}

/// After the rename of `old` on `dev` to `new` (`new` the same as `old` when it failed): the
/// players that let go of it read it at its new name, and play on if they were playing.
pub fn follow(dev: &Arc<Device>, old: &str, new: &str, cx: &mut App) {
    follow_each(dev, old, new, None, cx);
}

/// After the renames `done` on `dev` (as `rename_all` returns them): as `follow`, each player
/// going on at the name its file has at the end.
pub fn follow_all(dev: &Arc<Device>, done: &[(String, String)], cx: &mut App) {
    for p in players(cx) {
        p.update(cx, |p, cx| {
            if !Arc::ptr_eq(&p.media.dev, dev) {
                return;
            }
            if let Some(to) = ferry_core::rename::followed(&p.media.path, done) {
                p.follow_to(to, None, cx);
            }
        });
    }
}

/// After `old` on `dev` was moved to `new` on `to` (a device's source key, "pc" for the
/// computer, and the device): as `follow`, the players reading it there.
pub fn follow_moved(
    dev: &Arc<Device>,
    old: &str,
    to: (&str, &Arc<Device>),
    new: &str,
    cx: &mut App,
) {
    let place = (!Arc::ptr_eq(dev, to.1)).then(|| (to.0.to_string(), to.1.clone()));
    follow_each(dev, old, new, place, cx);
}

fn follow_each(
    dev: &Arc<Device>,
    old: &str,
    new: &str,
    place: Option<(String, Arc<Device>)>,
    cx: &mut App,
) {
    for p in players(cx) {
        p.update(cx, |p, cx| {
            if !Arc::ptr_eq(&p.media.dev, dev) {
                return;
            }
            if let Some(to) = moved(&p.media.path, old, new) {
                p.follow_to(to, place.clone(), cx);
            }
        });
    }
}

/// Off the UI thread, before changing files that players let go of (`held`): gives their
/// decoders, which close on threads of their own, a moment to do it.
pub fn settle(held: bool) {
    if held {
        decode::let_go();
        std::thread::sleep(Duration::from_millis(300));
        decode::let_go();
    }
}

impl PlayerView {
    /// The file it plays.
    pub fn path(&self) -> &str {
        &self.media.path
    }

    /// Stops where it is, without the file open, remembering whether it played.
    fn park(&mut self, cx: &mut Context<Self>) {
        if self.parked.is_some() {
            return;
        }
        let playing = self.since.is_some();
        self.pause();
        self.run = None;
        self.parked = Some(playing);
        cx.notify();
    }

    /// Reads the file at `to` from now on, going on as it was before it let go.
    /// `place`: moved to another device (its source key, and the device).
    fn follow_to(
        &mut self,
        to: String,
        place: Option<(String, Arc<Device>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(playing) = self.parked.take() else {
            return;
        };
        let elsewhere = place.is_some();
        if let Some((src, dev)) = place {
            self.media.on_computer = src == "pc" && !ferry_core::inside::is_inside(&to);
            self.media.src = src;
            self.media.dev = dev;
        }
        if to != self.media.path || elsewhere {
            let name = to.rsplit('/').next().unwrap_or(&to).to_string();
            let m = &mut self.media;
            m.path = to;
            if m.part.is_none() {
                m.name = name.clone();
                self.name = name;
                self.retitle = true;
            }
            let m = &self.media;
            let input = match m.part {
                Some((at, len)) => decode::input_part(m.dev.clone(), &m.path, at, len),
                None => decode::input(m.dev.clone(), &m.path, m.size, m.on_computer),
            };
            match input {
                Ok(i) => self.input = Some(i),
                Err(e) => self.error = Some(e),
            }
        }
        if playing {
            self.start(self.from, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn a_rename_moves_the_file_and_those_under_a_folder() {
        assert_eq!(
            moved("/a/b.mp4", "/a/b.mp4", "/a/c.mp4").as_deref(),
            Some("/a/c.mp4")
        );
        assert_eq!(
            moved("/a/d/b.mp4", "/a/d", "/a/e").as_deref(),
            Some("/a/e/b.mp4")
        );
        assert_eq!(moved("/a/de/b.mp4", "/a/d", "/a/e"), None);
        assert_eq!(moved("/a/b.mp4", "/a/c.mp4", "/a/d.mp4"), None);
        assert_eq!(
            moved("/C:/v/b.mp4", "/C:/v", "/C:/w").as_deref(),
            Some("/C:/w/b.mp4")
        );
    }
}
