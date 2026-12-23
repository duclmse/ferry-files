use super::super::{decode, tools};
use std::io::Read;

/// A 2-second 25 fps video with a moving picture and a tone, made by the ffmpeg program, or
/// None without it or without the libraries.
fn sample(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let t = tools()?;
    super::av()?;
    let out = dir.join("v.mkv");
    let made = crate::platform::command(&t.ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=160x120:r=25:d=2",
        ])
        .args(["-f", "lavfi", "-i", "sine=f=440:r=44100:d=2"])
        .args(["-c:v", "mpeg4", "-g", "10", "-c:a", "flac"])
        .arg(&out)
        .status()
        .ok()?;
    made.success().then_some(out)
}

/// The source tree's ffmpeg (`scripts/ferry.sh libs`) is the version the bindings are for:
/// when it's there, its libraries load, so the tests below aren't skipped.
#[test]
fn the_apps_own_libraries_load() {
    let libs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/ffmpeg");
    for v in super::VERSIONS {
        let name = crate::platform::shared_library("avformat", v[4].1);
        if libs.join("bin").join(&name).exists() || libs.join("lib").join(&name).exists() {
            assert!(super::available());
        }
    }
}

/// The picture `picture` gives for `file` is the one the ffmpeg program shows: the same
/// size, and the same pixels but for the scalers' rounding.
fn picture_as_the_program_shows_it(file: &std::path::Path) {
    let (w, h, here) = super::picture(&file.to_string_lossy()).unwrap().unwrap();
    let a = |x: &str| x.to_string();
    let there = by_program(&[
        a("-v"),
        a("error"),
        a("-i"),
        file.to_string_lossy().into_owned(),
        a("-frames:v"),
        a("1"),
        a("-pix_fmt"),
        a("bgra"),
        a("-f"),
        a("rawvideo"),
        a("pipe:1"),
    ]);
    assert_eq!(here.len(), (w * h * 4) as usize);
    assert_eq!(here.len(), there.len(), "{w}×{h} here");
    let d = here
        .iter()
        .zip(&there)
        .map(|(x, y)| x.abs_diff(*y) as u64)
        .sum::<u64>()
        / here.len() as u64;
    assert!(d < 6, "differs by {d} a byte");
}

/// A HEIC of tiles (as the Mac's `sips` writes a big one) is put together and cropped as
/// ffmpeg's tool does it.
#[cfg(target_os = "macos")]
#[test]
fn a_heic_of_tiles_comes_out_whole() {
    let dir = tempfile::tempdir().unwrap();
    let Some(t) = tools().filter(|_| super::available()) else {
        return;
    };
    let (png, heic) = (dir.path().join("t.png"), dir.path().join("t.heic"));
    let made = crate::platform::command(&t.ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=1500x1000",
        ])
        .args(["-frames:v", "1"])
        .arg(&png)
        .status()
        .unwrap();
    assert!(made.success());
    let made = std::process::Command::new("sips")
        .args(["-s", "format", "heic"])
        .arg(&png)
        .arg("--out")
        .arg(&heic)
        .stdout(std::process::Stdio::null())
        .status();
    if !made.is_ok_and(|s| s.success()) {
        return;
    }
    let (w, h, _) = super::picture(&heic.to_string_lossy()).unwrap().unwrap();
    assert_eq!((w, h), (1500, 1000));
    picture_as_the_program_shows_it(&heic);
}

/// A picture whose file says to turn it is turned as ffmpeg's tool turns it: a quarter
/// each way, a half, and flipped.
#[test]
fn a_turned_picture_comes_out_upright() {
    let dir = tempfile::tempdir().unwrap();
    let Some(t) = tools().filter(|_| super::available()) else {
        return;
    };
    let plain = dir.path().join("plain.mp4");
    let made = crate::platform::command(&t.ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=96x64:d=0.2",
        ])
        .args(["-c:v", "mpeg4", "-q:v", "1"])
        .arg(&plain)
        .status()
        .unwrap();
    assert!(made.success());
    for (i, (turn, flip)) in [("90", false), ("-90", false), ("180", false), ("90", true)]
        .into_iter()
        .enumerate()
    {
        // The turn is written into the copy, not into its pixels.
        let out = dir.path().join(format!("{i}.mp4"));
        let mut cmd = crate::platform::command(&t.ffmpeg);
        cmd.args(["-v", "error", "-y", "-display_rotation", turn]);
        if flip {
            cmd.arg("-display_hflip");
        }
        let made = cmd
            .arg("-i")
            .arg(&plain)
            .args(["-c", "copy"])
            .arg(&out)
            .status()
            .unwrap();
        assert!(made.success());
        let (w, h, _) = super::picture(&out.to_string_lossy()).unwrap().unwrap();
        assert_eq!((w, h), if turn == "180" { (96, 64) } else { (64, 96) });
        picture_as_the_program_shows_it(&out);
    }
}

fn all(mut d: decode::Decoding) -> Vec<u8> {
    let mut out = Vec::new();
    d.take_out().unwrap().read_to_end(&mut out).unwrap();
    out
}

/// The ffmpeg program's frames or sound, for comparing.
fn by_program(args: &[String]) -> Vec<u8> {
    let t = tools().unwrap();
    crate::platform::command(&t.ffmpeg)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
        .stdout
}

#[test]
fn a_video_decodes_here_as_the_ffmpeg_program_decodes_it() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = sample(dir.path()) else {
        return;
    };
    let input = v.to_string_lossy().into_owned();

    let (duration, streams) = super::streams(&input).unwrap().unwrap();
    assert!((duration - 2.0).abs() < 0.1, "{duration}");
    let video = streams.iter().find(|s| s.codec_type == "video").unwrap();
    assert_eq!((video.width, video.height), (Some(160), Some(120)));
    assert_eq!(video.codec_name, "mpeg4");
    assert!(
        streams
            .iter()
            .any(|s| s.codec_type == "audio" && s.codec_name == "flac")
    );

    // From 0.5 s: 1.5 s at 30 frames a second, as the program's fps filter gives them.
    let (w, h) = (32u32, 24u32);
    let frame = (w * h * 4) as usize;
    let here = all(super::frames(&input, 0.5, w, h).unwrap());
    let a = |x: &str| x.to_string();
    let there = by_program(&[
        a("-v"),
        a("error"),
        a("-ss"),
        a("0.500"),
        a("-i"),
        input.clone(),
        a("-map"),
        a("0:v:0"),
        a("-vf"),
        format!("scale={w}:{h},fps=30"),
        a("-pix_fmt"),
        a("bgra"),
        a("-f"),
        a("rawvideo"),
        a("pipe:1"),
    ]);
    assert_eq!(here.len() % frame, 0);
    let (n_here, n_there) = (here.len() / frame, there.len() / frame);
    assert!(
        n_here.abs_diff(n_there) <= 1,
        "{n_here} frames against {n_there}"
    );
    // The same pictures, but for the scalers' rounding.
    let diff = |a: &[u8], b: &[u8]| {
        a.iter()
            .zip(b)
            .map(|(x, y)| x.abs_diff(*y) as u64)
            .sum::<u64>()
            / a.len() as u64
    };
    for i in [0, n_here.min(n_there) - 1] {
        let d = diff(&here[i * frame..][..frame], &there[i * frame..][..frame]);
        assert!(d < 12, "frame {i} differs by {d} a byte");
    }

    let sound = all(super::sound(&input, 0.5).unwrap());
    let samples = sound.len() / 4;
    assert!(
        samples.abs_diff(72_000) < 2_400,
        "{samples} samples for 1.5 s"
    );

    let still = super::still(&input, 1.0, w, h).unwrap().unwrap();
    assert_eq!(still.len(), frame);
}

#[test]
fn a_phones_video_is_read_through_the_pieces_kept() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = sample(dir.path()) else {
        return;
    };
    let size = std::fs::metadata(&v).unwrap().len();
    let dev = std::sync::Arc::new(crate::Device::new(Box::new(crate::local::Local)));
    let path = crate::platform::app_path(&v);
    let url = super::serve::server()
        .unwrap()
        .add_input(super::Input::Device(dev, path, size))
        .1;
    assert!(url.starts_with("http://"));
    let (duration, _) = super::streams(&url).unwrap().unwrap();
    assert!((duration - 2.0).abs() < 0.1, "{duration}");
    let frames = all(super::frames(&url, 1.0, 16, 12).unwrap());
    assert!(frames.len() >= 16 * 12 * 4 * 25, "{} bytes", frames.len());
}

#[test]
fn stopping_ends_the_decoding_thread() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = sample(dir.path()) else {
        return;
    };
    let mut d = super::frames(&v.to_string_lossy(), 0.0, 16, 12).unwrap();
    let mut out = d.take_out().unwrap();
    let mut one = vec![0u8; 16 * 12 * 4];
    out.read_exact(&mut one).unwrap();
    drop(d);
    // What was sent before it stopped, then the end.
    let mut rest = Vec::new();
    out.read_to_end(&mut rest).unwrap();
    assert!(rest.len() < 16 * 12 * 4 * 10, "{}", rest.len());
}
