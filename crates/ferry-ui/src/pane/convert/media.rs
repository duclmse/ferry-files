//! Convert… of videos and sounds.

use super::{Meter, Pane};
use crate::ask::options::{self, Row};
use crate::player::{AUDIO, VIDEO, is_one, plays};
use ferry_core::device::Entry;
use ferry_core::files::convert::media::{self, Picture, Quality, To, Want};
use gpui::{App, Context, Window};

/// What each kind can become. MP3 is last, as not every ffmpeg makes it.
const OF_VIDEO: [To; 5] = [To::Mp4, To::M4a, To::Flac, To::Wav, To::Mp3];
const OF_SOUND: [To; 5] = [To::M4a, To::Alac, To::Flac, To::Wav, To::Mp3];
const QUALITY: [Quality; 3] = [Quality::Smaller, Quality::Good, Quality::Best];
const SIDES: [Option<u32>; 3] = [None, Some(1080), Some(720)];

/// What was chosen last in this run, for videos and for sounds.
#[derive(Default)]
struct Last([Vec<usize>; 2]);

impl gpui::Global for Last {}

/// What this computer's ffmpeg makes.
#[derive(Clone, Copy)]
struct Makes {
    any: bool,
    mp3: bool,
    h264: bool,
}

fn rows(video: bool, makes: Makes, last: &[usize]) -> Vec<Row> {
    let at = |i: usize, first: usize| last.get(i).copied().unwrap_or(first);
    let to = if video { OF_VIDEO } else { OF_SOUND };
    let names = to.map(To::name);
    let names = &names[..names.len() - usize::from(!makes.mp3)];
    let quality = ["Smaller file", "Good", "Best"];
    let kinds = Row::new("Type", names, at(0, 0));
    if !video {
        let lossy = |lit: &[usize]| matches!(OF_SOUND[lit[0]], To::M4a | To::Mp3);
        return vec![kinds, Row::new("Quality", &quality, at(1, 1)).when(lossy)];
    }
    let picture = ["Don't convert", "H.264"];
    let picture = &picture[..1 + usize::from(makes.h264)];
    vec![
        kinds,
        Row::new("Picture", picture, at(1, 0)).when(|lit| lit[0] == 0),
        Row::new("Height", &["As it is", "1080", "720"], at(2, 0))
            .when(|lit| lit[0] == 0 && lit[1] == 1),
        Row::new("Quality", &quality, at(3, 1)).when(|lit| match OF_VIDEO[lit[0]] {
            To::Mp4 => lit[1] == 1,
            to => matches!(to, To::M4a | To::Mp3),
        }),
    ]
}

fn want(video: bool, lit: &[usize]) -> Want {
    if !video {
        return Want {
            to: OF_SOUND[lit[0]],
            picture: Picture::AsItIs,
            quality: QUALITY[lit[1]],
        };
    }
    let to = OF_VIDEO[lit[0]];
    let h264 = lit[1] == 1;
    Want {
        to,
        picture: match h264 {
            true => Picture::H264 {
                side: SIDES[lit[2]],
            },
            false => Picture::AsItIs,
        },
        // Its row isn't shown for a picture that isn't converted.
        quality: match to == To::Mp4 && !h264 {
            true => Quality::Good,
            false => QUALITY[lit[3]],
        },
    }
}

fn about(video: bool, makes: Makes) -> String {
    let mut s =
        "The new files go beside the ones they're made from, which stay as they are.".to_string();
    if video {
        s.push_str(" The other types than MP4 hold the sound alone.");
        s.push_str(match makes.h264 {
            true => {
                " Not converting the picture is quick and loses nothing, but not every player \
                      plays every kind."
            }
            false => {
                " This computer has no H.264 encoder Ferry can use, so the picture isn't \
                       converted."
            }
        });
    }
    s
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

impl Pane {
    /// The videos and sounds picked, when nothing else is.
    pub(in crate::pane) fn chosen_media(&self) -> Vec<Entry> {
        let picked = self.chosen();
        match picked.iter().all(|e| !e.dir && plays(&e.name)) {
            true => picked,
            false => vec![],
        }
    }

    /// Asks what the videos or sounds picked become. Sounds among videos: the sound of each.
    pub(super) fn convert_media(&mut self, cx: &mut Context<Self>) {
        let files = self.chosen_media();
        let video = files.iter().all(|e| is_one(&e.name, VIDEO));
        let sound = files.iter().all(|e| is_one(&e.name, AUDIO));
        let words: fn(usize) -> String = match (video, sound) {
            (true, _) => |n| count(n, "video"),
            (_, true) => |n| count(n, "sound"),
            _ => |n| count(n, "file"),
        };
        let what = match files.as_slice() {
            [] => return,
            [e] => e.name.clone(),
            all => words(all.len()),
        };
        cx.spawn(async move |this, cx| {
            // Loads ffmpeg, and tries its encoders the first time.
            let look = async move {
                Makes {
                    any: media::available(),
                    mp3: media::has_mp3(),
                    h264: video && media::has_h264(),
                }
            };
            let makes = cx.background_executor().spawn(look).await;
            let _ = this.update(cx, |this, cx| {
                if !makes.any {
                    let why = "Converting videos and sounds needs ffmpeg's libraries, which this \
                               copy of Ferry doesn't have.";
                    this.notice = Some(super::super::Notice::Error(why.into()));
                    return cx.notify();
                }
                let at = usize::from(!video);
                let last = cx.try_global::<Last>().map(|l| l.0[at].clone());
                let me = cx.entity().downgrade();
                let done = move |lit: Vec<usize>, _: &mut Window, cx: &mut App| {
                    let want = want(video, &lit);
                    cx.default_global::<Last>().0[at] = lit;
                    let files = files.clone();
                    let _ = me.update(cx, |this, cx| this.media_now(files, words, want, cx));
                };
                options::ask(
                    (format!("Convert {what}"), about(video, makes), "Convert"),
                    rows(video, makes, &last.unwrap_or_default()),
                    done,
                    cx,
                );
            });
        })
        .detach();
    }

    fn media_now(
        &mut self,
        files: Vec<Entry>,
        words: fn(usize) -> String,
        want: Want,
        cx: &mut Context<Self>,
    ) {
        let (dev, meter) = (self.dev.clone(), Meter::timed());
        let (m, total) = (meter.clone(), files.len());
        let run = move || media::all(&dev, &files, want, &|f| m.far(f), &m.stop);
        self.converting(run, (total, words), want.to.name(), meter, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Makes = Makes {
        any: true,
        mp3: true,
        h264: true,
    };

    fn shown(rows: &[Row], lit: &[usize]) -> Vec<&'static str> {
        let all = rows.iter().filter(|r| (r.shown)(lit));
        all.map(|r| r.label).collect()
    }

    #[test]
    fn only_what_matters_is_asked() {
        let r = rows(true, ALL, &[]);
        let lit: Vec<_> = r.iter().map(|r| r.on).collect();
        assert_eq!(want(true, &lit).picture, Picture::AsItIs);
        assert_eq!(shown(&r, &lit), ["Type", "Picture"]);
        assert_eq!(
            shown(&r, &[0, 1, 0, 1]),
            ["Type", "Picture", "Height", "Quality"]
        );
        assert_eq!(shown(&r, &[1, 1, 0, 1]), ["Type", "Quality"]);
        assert_eq!(shown(&r, &[2, 1, 0, 1]), ["Type"]);
        let w = want(true, &[0, 1, 2, 2]);
        assert_eq!(w.picture, Picture::H264 { side: Some(720) });
        assert_eq!((w.to, w.quality), (To::Mp4, Quality::Best));
        let r = rows(false, ALL, &[]);
        assert_eq!(shown(&r, &[0, 1]), ["Type", "Quality"]);
        assert_eq!(shown(&r, &[1, 1]), ["Type"]);
    }

    #[test]
    fn what_this_computer_cant_make_isnt_offered() {
        let none = Makes {
            mp3: false,
            h264: false,
            ..ALL
        };
        // Chosen where they were there.
        let r = rows(true, none, &[4, 1, 0, 1]);
        assert_eq!((r[0].choices.len(), r[1].choices.len()), (4, 1));
        assert!(r[0].on < 4 && r[1].on == 0);
    }
}
