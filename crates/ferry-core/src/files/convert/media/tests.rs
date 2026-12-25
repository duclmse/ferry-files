use super::*;
use crate::platform::app_path;
use std::io::Read;
use std::path::{Path, PathBuf};

const RATE: usize = 44100;

fn tone(i: usize) -> i16 {
    ((i as f64 * 440.0 * std::f64::consts::TAU / RATE as f64).sin() * 12000.0) as i16
}

/// A second and a half of a tone in both ears, titled.
fn wav(dir: &Path) -> PathBuf {
    let n = RATE * 3 / 2;
    let info = b"INFOINAM\x05\0\0\0Tone\0\0";
    let mut w = b"RIFF".to_vec();
    w.extend((4 + 24 + 8 + info.len() as u32 + 8 + n as u32 * 4).to_le_bytes());
    w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    w.extend((RATE as u32).to_le_bytes());
    w.extend((RATE as u32 * 4).to_le_bytes());
    w.extend(b"\x04\0\x10\0LIST");
    w.extend((info.len() as u32).to_le_bytes());
    w.extend(info);
    w.extend(b"data");
    w.extend((n as u32 * 4).to_le_bytes());
    for i in 0..n {
        w.extend(tone(i).to_le_bytes());
        w.extend(tone(i).to_le_bytes());
    }
    let path = dir.join("tone.wav");
    std::fs::write(&path, w).unwrap();
    path
}

/// Two seconds of a grey getting lighter, 25 pictures a second.
fn y4m(dir: &Path) -> PathBuf {
    let mut v = b"YUV4MPEG2 W320 H240 F25:1 Ip A1:1 C420jpeg\n".to_vec();
    for i in 0..50u8 {
        v.extend(b"FRAME\n");
        v.extend(vec![40 + i * 3; 320 * 240]);
        v.extend(vec![128; 320 * 240 / 2]);
    }
    let path = dir.join("grey.y4m");
    std::fs::write(&path, v).unwrap();
    path
}

/// A video of a moving picture, two sounds, a title, a chapter and subtitles, or None without
/// the ffmpeg program to make it.
fn film(dir: &Path) -> Option<PathBuf> {
    let t = crate::preview::media::ffmpeg::tools()?;
    let (srt, meta, out) = (dir.join("s.srt"), dir.join("m.txt"), dir.join("film.mkv"));
    std::fs::write(&srt, "1\n00:00:00,500 --> 00:00:01,500\nHello\n").unwrap();
    let chapter = "[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=One\n";
    std::fs::write(&meta, format!(";FFMETADATA1\ntitle=Film\n{chapter}")).unwrap();
    let made = crate::platform::command(&t.ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc=s=320x240:r=25:d=2")
        .args(["-f", "lavfi", "-i", "sine=f=440:r=48000:d=2", "-i"])
        .arg(&srt)
        .arg("-i")
        .arg(&meta)
        .args(["-map", "0", "-map", "1", "-map", "1", "-map", "2"])
        .args(["-map_metadata", "3", "-map_chapters", "3"])
        .args(["-c:v", "mpeg4", "-bf", "2", "-c:a:0", "aac", "-c:a:1"])
        .args(["pcm_s16le", "-c:s", "srt", "-metadata:s:a:1"])
        .arg("language=fre")
        .arg(&out)
        .status()
        .ok()?;
    made.success().then_some(out)
}

fn pc() -> Arc<Device> {
    Arc::new(Device::new(Box::new(crate::local::Local)))
}

fn entry(dev: &Device, p: &Path) -> Entry {
    dev.stat(&app_path(p)).unwrap().unwrap()
}

fn want(to: To) -> Want {
    Want {
        to,
        picture: Picture::AsItIs,
        quality: Quality::Good,
    }
}

const H264: Picture = Picture::H264 { side: None };

/// `p` converted; where it went.
fn made(p: &Path, want: Want) -> PathBuf {
    let dev = pc();
    let far = std::cell::Cell::new(0.0);
    let forward = |f: f64| {
        assert!(f >= far.get() && f <= 1.0001, "{f} after {}", far.get());
        far.set(f);
    };
    let stop = AtomicBool::new(false);
    let got = all(&dev, &[entry(&dev, p)], want, &forward, &stop);
    assert_eq!(got.failed, vec![]);
    assert!((far.get() - 1.0).abs() < 1e-6);
    crate::platform::native(&got.made[0])
}

fn sound_of(p: &Path) -> Vec<i16> {
    let mut d = decode::sound(p.to_str().unwrap(), 0.0).unwrap();
    let mut all = vec![];
    d.take_out().unwrap().read_to_end(&mut all).unwrap();
    let (samples, _) = all.as_chunks::<2>();
    samples.iter().map(|b| i16::from_le_bytes(*b)).collect()
}

fn has(p: &Path, what: &[u8]) -> bool {
    let all = std::fs::read(p).unwrap();
    all.windows(what.len()).any(|w| w == what)
}

fn sounds() -> Vec<To> {
    let mut all = vec![To::M4a, To::Alac, To::Flac, To::Wav];
    all.extend(has_mp3().then_some(To::Mp3));
    all
}

#[test]
fn a_sound_becomes_every_type() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let from = wav(dir.path());
    let before = std::fs::read(&from).unwrap();
    for to in sounds() {
        let out = made(&from, want(to));
        assert_eq!(out.extension().unwrap(), to.ext());
        let info = decode::info(out.to_str().unwrap()).unwrap();
        assert!(
            (info.duration - 1.5).abs() < 0.06,
            "{to:?} {}",
            info.duration
        );
        assert!(has(&out, b"Tone"), "{to:?} keeps its title");
        // The tone's own loudness, and in time but for what MP3 and AAC add at the end.
        let (a, b) = (sound_of(&from), sound_of(&out));
        let long = a.len().abs_diff(b.len());
        assert!(long < 2 * 2 * 2400, "{to:?}: {} for {}", b.len(), a.len());
        let loud = |v: &[i16]| {
            let mid = &v[v.len() / 4..v.len() / 2];
            (mid.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / mid.len() as f64).sqrt()
        };
        assert!((loud(&a) / loud(&b) - 1.0).abs() < 0.05, "{to:?}");
        if matches!(to, To::Alac | To::Flac | To::Wav) {
            let back = std::fs::read(made(&out, want(To::Wav))).unwrap();
            let n = RATE * 3 / 2 * 4;
            assert!(
                back[back.len() - n..] == before[before.len() - n..],
                "{to:?}"
            );
        }
    }
    assert_eq!(std::fs::read(&from).unwrap(), before);
}

#[test]
fn a_picture_becomes_h264() {
    if !available() || !has_h264() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let from = y4m(dir.path());
    let to = |side| Want {
        picture: Picture::H264 { side },
        ..want(To::Mp4)
    };
    for (side, w, h) in [(None, 320, 240), (Some(120), 160, 120)] {
        let out = made(&from, to(side));
        let url = out.to_str().unwrap();
        let info = decode::info(url).unwrap();
        assert!((info.duration - 2.0).abs() < 0.05, "{}", info.duration);
        assert!(has(&out, b"avc1"));
        let mut d = decode::frames(url, 0.0, w, h).unwrap();
        let mut all = vec![];
        d.take_out().unwrap().read_to_end(&mut all).unwrap();
        let mut d = decode::frames(from.to_str().unwrap(), 0.0, w, h).unwrap();
        let mut old = vec![];
        d.take_out().unwrap().read_to_end(&mut old).unwrap();
        // As many pictures, each as light as it was.
        assert_eq!(all.len(), old.len());
        let one = (w * h * 4) as usize;
        for i in 0..all.len() / one {
            let at = i * one + one / 2;
            let (a, b) = (all[at] as i32, old[at] as i32);
            assert!((a - b).abs() < 6, "picture {i}: {a} for {b}");
        }
    }
}

#[test]
fn a_film_keeps_what_an_mp4_holds() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let Some(from) = film(dir.path()) else {
        return;
    };
    let mut ways = vec![Picture::AsItIs];
    ways.extend(has_h264().then_some(H264));
    for picture in ways {
        let out = made(
            &from,
            Want {
                picture,
                ..want(To::Mp4)
            },
        );
        let url = out.to_str().unwrap();
        let info = decode::info(url).unwrap();
        assert!((info.duration - 2.0).abs() < 0.1, "{}", info.duration);
        for words in [&b"Film"[..], b"One", b"fre", b"faststart"].iter().take(3) {
            assert!(has(&out, words), "{picture:?}");
        }
        // Its index is before its contents.
        let all = std::fs::read(&out).unwrap();
        let at = |w: &[u8]| all.windows(4).position(|x| x == w).unwrap();
        assert!(at(b"moov") < at(b"mdat"));
        // Both sounds are there, as AAC.
        assert_eq!(all.windows(4).filter(|w| *w == b"mp4a").count(), 2);
        let secs = sound_of(&out).len() as f64 / sound_of(&from).len() as f64;
        assert!((secs - 1.0).abs() < 0.05, "{secs}");
    }
    let alone = made(&from, want(To::M4a));
    assert!(has(&alone, b"Film") && !has(&alone, b"mp4v"));
    // Its subtitles were left out, and that's said.
    let dev = pc();
    let stop = AtomicBool::new(false);
    let e = entry(&dev, &from);
    let got = all(&dev, &[e], want(To::Mp4), &|_| {}, &stop);
    assert_eq!(got.without_subtitles, 1);
}

/// `args` run by the ffmpeg program, making `out` in `dir`; None without it, or without what
/// they ask of it.
fn by_program(dir: &Path, args: &str, out: &str) -> Option<PathBuf> {
    let t = crate::preview::media::ffmpeg::tools()?;
    let out = dir.join(out);
    let made = crate::platform::command(&t.ffmpeg)
        .current_dir(dir)
        .args(["-v", "error", "-y"])
        .args(args.split(' '))
        .arg(&out)
        .status()
        .ok()?;
    made.success().then_some(out)
}

const PICTURES: &str = "-f lavfi -i testsrc=s=320x240:r=25:d=2";

#[test]
fn a_turned_video_stays_turned() {
    let dir = tempfile::tempdir().unwrap();
    let args = format!("{PICTURES} -c:v mpeg4");
    let flat = by_program(dir.path(), &args, "flat.mp4").filter(|_| available());
    let turned = "-display_rotation 90 -i flat.mp4 -c copy";
    let Some(from) = flat.and_then(|_| by_program(dir.path(), turned, "turned.mp4")) else {
        return;
    };
    let mut ways = vec![Picture::AsItIs];
    ways.extend(has_h264().then_some(H264));
    for picture in ways {
        let to = Want {
            picture,
            ..want(To::Mp4)
        };
        // How it's turned is written the same in both: a matrix of 16.16 numbers.
        let turned: Vec<u8> = [0, -65536, 0, 65536, 0, 0]
            .iter()
            .flat_map(|v: &i32| v.to_be_bytes())
            .collect();
        assert!(has(&from, &turned), "the sample is turned");
        assert!(has(&made(&from, to), &turned), "{picture:?}");
    }
}

#[test]
fn an_hdr_video_isnt_made_h264() {
    let dir = tempfile::tempdir().unwrap();
    let hdr = "-vf format=yuv420p10le,setparams=color_trc=smpte2084";
    let args = format!("{PICTURES} -c:v libx265 -x265-params log-level=none {hdr} -tag:v hev1");
    let Some(from) = by_program(dir.path(), &args, "hdr.mp4").filter(|_| available()) else {
        return;
    };
    // As it is, it's marked as Apple's players want it.
    let kept = made(&from, want(To::Mp4));
    assert!(has(&kept, b"hvc1") && !has(&kept, b"hev1"));
    if has_h264() {
        let dev = pc();
        let to = Want {
            picture: H264,
            ..want(To::Mp4)
        };
        let e = entry(&dev, &from);
        let got = all(&dev, &[e], to, &|_| {}, &AtomicBool::new(false));
        assert!(got.failed[0].1.contains("HDR"), "{:?}", got.failed);
    }
}

/// A recording's times start wherever they do, and its sound may have a hole.
#[test]
fn a_recording_starts_at_nothing_and_stays_in_time() {
    let dir = tempfile::tempdir().unwrap();
    let args = format!(
        "{PICTURES} -f lavfi -i sine=r=48000:d=2 -af aselect='not(between(t,0.5,1))' \
         -c:v mpeg2video -c:a mp2 -output_ts_offset 100"
    );
    let Some(from) = by_program(dir.path(), &args, "r.ts").filter(|_| available()) else {
        return;
    };
    let mut ways = vec![Picture::AsItIs];
    ways.extend(has_h264().then_some(H264));
    for picture in ways {
        let to = Want {
            picture,
            ..want(To::Mp4)
        };
        let out = made(&from, to);
        let info = decode::info(out.to_str().unwrap()).unwrap();
        assert!((info.duration - 2.0).abs() < 0.1, "{}", info.duration);
    }
    let sound = sound_of(&made(&from, want(To::Wav)));
    let secs = sound.len() as f64 / 2.0 / 48000.0;
    assert!((secs - 2.0).abs() < 0.1, "{secs}");
    let quiet = &sound[(0.7 * 96000.0) as usize..(0.9 * 96000.0) as usize];
    assert!(quiet.iter().all(|s| s.abs() < 50));
}

/// The best M4A of an MP4's AAC sound is that sound.
#[test]
fn the_best_of_a_sound_already_right_is_that_sound() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let first = made(&wav(dir.path()), want(To::M4a));
    let best = Want {
        quality: Quality::Best,
        ..want(To::M4a)
    };
    let second = made(&first, best);
    assert_ne!(first, second);
    assert!(sound_of(&first) == sound_of(&second));
}

#[test]
fn a_file_never_replaces_another_and_none_is_left_when_stopped() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let from = wav(dir.path());
    let again = made(&from, want(To::Wav));
    assert_ne!(again, from);
    let dev = pc();
    let bad = dir.path().join("bad.mp4");
    std::fs::write(&bad, b"not a video").unwrap();
    let files = [entry(&dev, &bad), entry(&dev, &from)];
    let go = AtomicBool::new(false);
    let got = all(&dev, &files, want(To::Flac), &|_| {}, &go);
    assert_eq!((got.made.len(), got.failed.len()), (1, 1));
    assert_eq!(got.failed[0].0, "bad.mp4");
    let video = all(&dev, &files[1..], want(To::Mp4), &|_| {}, &go);
    assert_eq!(video.failed[0].1, "There's no video in it.");

    let there = std::fs::read_dir(dir.path()).unwrap().count();
    let stop = AtomicBool::new(false);
    let soon = |_: f64| stop.store(true, Ordering::Relaxed);
    let got = all(&dev, &files[1..], want(To::M4a), &soon, &stop);
    assert!(got.stopped && got.made.is_empty() && got.failed.is_empty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), there);
}

/// A file in a ZIP is read through `serve`, as a phone's is.
#[test]
fn a_file_that_isnt_on_the_disk_is_converted_too() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let from = wav(dir.path());
    let dev = pc();
    let zip = format!("{}/a.zip", app_path(dir.path()));
    let mut w = ferry_zip::Writer::new(std::io::Cursor::new(vec![])).unwrap();
    w.start("tone.wav", Default::default()).unwrap();
    std::io::Write::write_all(&mut w, &std::fs::read(&from).unwrap()).unwrap();
    let bytes = w.finish().unwrap().into_inner();
    dev.write(&zip, &bytes, None, true).unwrap();
    let inside = format!("{zip}!/tone.wav");
    let e = dev.stat(&inside).unwrap().unwrap();
    let go = AtomicBool::new(false);
    let got = all(&dev, &[e], want(To::Flac), &|_| {}, &go);
    assert_eq!(got.failed, vec![]);
    assert_eq!(got.made, [format!("{zip}!/tone.flac")]);
    let out = dir.path().join("out.flac");
    std::fs::write(&out, dev.read(&got.made[0]).unwrap().0).unwrap();
    assert!(sound_of(&out).len().abs_diff(sound_of(&from).len()) < 200);
}

/// Converts a folder's videos and sounds to each type, beside them: for playing them in another
/// program.
#[test]
#[ignore = "needs a scratch folder of videos and sounds: FERRY_TEST_MEDIA"]
fn real_media() {
    let dev = pc();
    let files = dev.listdir(&std::env::var("FERRY_TEST_MEDIA").unwrap());
    let mut ways: Vec<Want> = sounds().into_iter().map(want).collect();
    ways.push(want(To::Mp4));
    if has_h264() {
        ways.push(Want {
            picture: H264,
            ..want(To::Mp4)
        });
    }
    for w in ways {
        for e in files.as_ref().unwrap().iter().filter(|e| !e.dir) {
            let began = std::time::Instant::now();
            let one = std::slice::from_ref(e);
            let got = all(&dev, one, w, &|_| {}, &AtomicBool::new(false));
            println!("{:?} in {:.1?}: {got:?}", w, began.elapsed());
        }
    }
}
