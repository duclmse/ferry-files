//! Convert…: the pictures, videos or sounds picked made into another type, beside them.

mod media;

use super::{ConvertPictures, Meter, Pane};
use crate::ask::options::{self, Row};
use ferry_core::device::{Entry, basename};
use ferry_core::files::convert::{self, Converted, Details, To, Want};
use ferry_core::undo::Undo;
use gpui::{App, Context, Window};

const QUALITY: [u8; 3] = [75, 90, 97];
const SIDES: [Option<u32>; 4] = [None, Some(4096), Some(2048), Some(1024)];
const DETAILS: [Details; 3] = [Details::All, Details::NoPlace, Details::None];

/// What was chosen last, in this run.
struct Last(Vec<usize>);

impl gpui::Global for Last {}

fn rows(last: &[usize]) -> Vec<Row> {
    let at = |i: usize, first: usize| last.get(i).copied().unwrap_or(first);
    vec![
        Row::new("Type", &To::ALL.map(To::name), at(0, 0)),
        Row::new("Quality", &["Smaller file", "Good", "Best"], at(1, 1))
            .when(|lit| To::ALL[lit[0]] == To::Jpeg),
        Row::new(
            "Longest side",
            &["As it is", "4096 px", "2048 px", "1024 px"],
            at(2, 0),
        ),
        Row::new(
            "Details",
            &["Keep", "Leave out the place", "Leave out all"],
            at(3, 0),
        ),
    ]
}

fn want(lit: &[usize]) -> Want {
    Want {
        to: To::ALL[lit[0]],
        quality: QUALITY[lit[1]],
        side: SIDES[lit[2]],
        details: DETAILS[lit[3]],
    }
}

fn pictures(n: usize) -> String {
    format!("{n} {}", if n == 1 { "picture" } else { "pictures" })
}

/// What came of it, when there's more to say than that it's done.
fn said(got: &Converted, total: usize, words: fn(usize) -> String) -> Option<String> {
    let n = got.made.len();
    let mut said = match got.stopped {
        true => format!("Stopped: {n} of {} converted.", words(total)),
        false if got.failed.is_empty() && got.without_subtitles == 0 => return None,
        false => format!("Converted {n} of {}.", words(total)),
    };
    if got.without_subtitles > 0 {
        said.push_str(" Subtitles that an MP4 can't hold were left out.");
    }
    if let Some((name, why)) = got.failed.first() {
        said.push_str(&format!(" {name} couldn't be: {why}"));
        match got.failed.len() - 1 {
            0 => {}
            1 => said.push_str(" Nor could 1 other."),
            n => said.push_str(&format!(" Nor could {n} others.")),
        }
    }
    Some(said)
}

impl Pane {
    /// The pictures picked, when nothing else is.
    pub(super) fn chosen_pictures(&self) -> Vec<Entry> {
        let picked = self.chosen();
        match picked.iter().all(|e| !e.dir && convert::can(&e.name)) {
            true => picked,
            false => vec![],
        }
    }

    pub(super) fn convert_pictures(
        &mut self,
        _: &ConvertPictures,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = self.chosen_pictures();
        if files.is_empty() {
            return self.convert_media(cx);
        }
        let what = match files.as_slice() {
            [] => return,
            [e] => e.name.clone(),
            all => pictures(all.len()),
        };
        let last = cx.try_global::<Last>().map_or(vec![], |l| l.0.clone());
        let me = cx.entity().downgrade();
        let done = move |lit: Vec<usize>, _: &mut Window, cx: &mut App| {
            let want = want(&lit);
            cx.set_global(Last(lit));
            let files = files.clone();
            let _ = me.update(cx, |this, cx| this.convert_now(files, want, cx));
        };
        let about = "The new files go beside the ones they're made from, which stay as they are.";
        options::ask(
            (format!("Convert {what}"), about, "Convert"),
            rows(&last),
            done,
            cx,
        );
    }

    fn convert_now(&mut self, files: Vec<Entry>, want: Want, cx: &mut Context<Self>) {
        let (dev, meter) = (self.dev.clone(), Meter::new(files.len()));
        let (m, total) = (meter.clone(), files.len());
        let run = move || convert::all(&dev, &files, want, &|| m.tick(), &m.stop);
        self.converting(run, (total, pictures), want.to.name(), meter, cx);
    }

    /// Runs `run` off the UI thread, counted by `meter`, and tells what came of it. `n` files
    /// are made into `to`; `words` counts them ("3 pictures").
    fn converting(
        &mut self,
        run: impl FnOnce() -> Converted + Send + 'static,
        (total, words): (usize, fn(usize) -> String),
        to: &'static str,
        meter: std::sync::Arc<Meter>,
        cx: &mut Context<Self>,
    ) {
        let src = self.src.clone();
        let doing = format!("Converting {} to {to}", words(total));
        // One is picked in the list once it's there.
        let made = std::sync::Arc::new(std::sync::Mutex::new(None));
        let put = made.clone();
        self.work_run(
            doing.clone(),
            move || {
                let got = run();
                let said = said(&got, total, words);
                if got.made.is_empty() && !got.stopped {
                    return Err(match got.failed.as_slice() {
                        [(name, why)] => format!("{name} couldn't be converted. {why}"),
                        _ => said.unwrap_or_default(),
                    });
                }
                if let ([one], 1) = (got.made.as_slice(), total) {
                    *put.lock().unwrap_or_else(|p| p.into_inner()) = Some(one.clone());
                }
                let did = match got.made.as_slice() {
                    [] => return Ok((said, None)),
                    [one] => format!("Convert to {}", basename(one)),
                    all => format!("Convert {} to {to}", words(all.len())),
                };
                let made = got.made;
                Ok((said, Some((did, Undo::Copy { to: src, made }))))
            },
            None,
            move |this, _, _| {
                if let Some(one) = made.lock().unwrap_or_else(|p| p.into_inner()).take() {
                    this.pick_none();
                    this.pending_select = Some(one);
                }
            },
            true,
            cx,
        );
        self.counting(doing, meter, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_came_of_it_is_said() {
        let mut got = Converted {
            made: vec!["/a".into(), "/b".into()],
            ..Default::default()
        };
        assert_eq!(said(&got, 2, pictures), None);
        got.without_subtitles = 1;
        assert!(said(&got, 2, pictures).unwrap().ends_with("left out."));
        got.without_subtitles = 0;
        got.failed = vec![("c.png".into(), "It's damaged.".into())];
        let one = "Converted 2 of 3 pictures. c.png couldn't be: It's damaged.";
        assert_eq!(said(&got, 3, pictures).unwrap(), one);
        got.stopped = true;
        got.failed.clear();
        assert_eq!(
            said(&got, 9, pictures).unwrap(),
            "Stopped: 2 of 9 pictures converted."
        );
    }

    #[test]
    fn each_choice_has_its_meaning() {
        let r = rows(&[]);
        assert_eq!(
            [&r[1], &r[2], &r[3]].map(|r| r.choices.len()),
            [QUALITY.len(), SIDES.len(), DETAILS.len()]
        );
        let lit: Vec<_> = r.iter().map(|r| r.on).collect();
        assert_eq!(want(&lit).to, To::Jpeg);
        assert!((r[1].shown)(&lit) && !(r[1].shown)(&[1, 1, 0, 0]));
    }
}
