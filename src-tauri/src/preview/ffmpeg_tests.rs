use super::*;

fn stream(index: usize, kind: &str, codec: &str, profile: &str, level: i64) -> Stream {
    Stream {
        index,
        codec_type: kind.into(),
        codec_name: codec.into(),
        profile: Some(profile.into()),
        level: Some(level),
        pix_fmt: (kind == "video").then(|| "yuv420p".into()),
        width: (kind == "video").then_some(1920),
        height: (kind == "video").then_some(1080),
        ..Stream::default()
    }
}

fn can(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

const WEB: &[&str] = &["h264", "aac", "mp3", "opus", "flac", "vp9"];

#[test]
fn playable_streams_are_copied_with_their_codecs() {
    let p = Probe {
        streams: vec![
            stream(0, "video", "h264", "High", 41),
            stream(1, "audio", "aac", "LC", -99),
        ],
        format: Format {
            duration: Some("61.5".into()),
            start_time: None,
        },
    };
    let plan = plan(&p, &can(WEB), false).unwrap();
    assert_eq!(plan.video, Some((0, Out::Copy)));
    assert_eq!(plan.audio, Some((1, Out::Copy)));
    assert_eq!(plan.mime, "video/mp4; codecs=\"avc1.640029,mp4a.40.2\"");
    assert_eq!(plan.duration, 61.5);
    assert!(!plan.converts());
}

#[test]
fn sound_the_web_view_cant_play_is_converted_alone() {
    let p = Probe {
        streams: vec![
            stream(0, "video", "h264", "Main", 31),
            stream(1, "audio", "dts", "DTS", 0),
        ],
        ..Probe::default()
    };
    let plan = plan(&p, &can(WEB), false).unwrap();
    assert_eq!(plan.video, Some((0, Out::Copy)));
    assert_eq!(plan.audio, Some((1, Out::Encode(&AAC))));
    assert_eq!(plan.mime, "video/mp4; codecs=\"avc1.4D401F,mp4a.40.2\"");
    let a = args(&plan, "in.mkv", 12.5);
    let at = |k: &str| a.iter().position(|x| x == k).unwrap();
    assert_eq!(a[at("-ss") + 1], "12.500");
    assert!(at("-ss") < at("-i"), "seeks the input, before reading it");
    assert_eq!(a[at("-c:v") + 1], "copy");
    assert_eq!(a[at("-c:a") + 1], "aac");
    assert_eq!(a.last().unwrap(), "pipe:1");
}

#[test]
fn a_sound_file_keeps_its_sound_and_drops_its_cover() {
    let mut cover = stream(0, "video", "mjpeg", "Baseline", 0);
    cover.disposition.attached_pic = 1;
    let p = Probe {
        streams: vec![cover, stream(1, "audio", "wmav2", "", 0)],
        ..Probe::default()
    };
    let plan = plan(&p, &can(WEB), false).unwrap();
    assert_eq!(plan.video, None);
    assert_eq!(plan.audio, Some((1, Out::Encode(&AAC))));
    assert_eq!(plan.mime, "audio/mp4; codecs=\"mp4a.40.2\"");
    let a = args(&plan, "in.wma", 0.0);
    assert!(!a.contains(&"-ss".to_string()));
    assert!(!a.contains(&"0:0".to_string()), "{a:?}");
}

#[test]
fn ten_bit_or_unknown_profiles_are_not_copied() {
    let mut s = stream(0, "video", "h264", "High 10", 51);
    s.pix_fmt = Some("yuv420p10le".into());
    assert_eq!(copied_codec(&s, &can(WEB)), None);
    let s = stream(0, "video", "hevc", "Main", 120);
    assert_eq!(
        copied_codec(&s, &can(WEB)),
        None,
        "not if the web view can't"
    );
    assert_eq!(
        copied_codec(&s, &can(&["hevc"])).as_deref(),
        Some("hvc1.1.6.L120.B0")
    );
    assert_eq!(
        copied_codec(&stream(0, "audio", "mp3", "", 0), &can(WEB)).as_deref(),
        Some("mp4a.69")
    );
}

#[test]
fn nothing_to_play_says_so() {
    let p = Probe {
        streams: vec![stream(0, "subtitle", "subrip", "", 0)],
        ..Probe::default()
    };
    assert!(plan(&p, &can(WEB), false).is_err());
}

/// Makes made-up files with the ffmpeg found (the app's, or one on the PATH), plays each through
/// the server, and checks fragmented MP4 comes back, from the start and from 3 s in:
/// `cargo test --lib ffmpeg_plays -- --ignored --nocapture`
#[test]
#[ignore]
fn ffmpeg_plays_what_the_web_view_cant() {
    let t = tools().expect("an ffmpeg");
    let dir = std::env::temp_dir().join(format!("ferry-ffmpeg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let make = |name: &str, args: &[&str]| {
        let out = dir.join(name);
        let ok = platform::command(&t.ffmpeg)
            .args(["-v", "error", "-y"])
            .args(args)
            .arg(&out)
            .status()
            .unwrap()
            .success();
        ok.then_some(out)
    };
    let src = [
        "-f",
        "lavfi",
        "-i",
        "testsrc=s=640x360:d=6:r=25",
        "-f",
        "lavfi",
        "-i",
        "sine=d=6",
    ];
    let files = [
        // MPEG-4 Part 2 and MP3 in AVI: converted.
        make(
            "a.avi",
            &[&src[..], &["-c:v", "mpeg4", "-c:a", "libmp3lame"]].concat(),
        ),
        // WMV and WMA: both converted.
        make(
            "b.wmv",
            &[&src[..], &["-c:v", "wmv2", "-c:a", "wmav2"]].concat(),
        ),
        // AIFF: sound converted.
        make("c.aiff", &["-f", "lavfi", "-i", "sine=d=6"]),
        // H.264 and AAC in MKV: copied (when this ffmpeg has libx264 to make it).
        make(
            "d.mkv",
            &[
                &src[..],
                &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"],
            ]
            .concat(),
        ),
    ];
    let server = serve::server().unwrap();
    for f in files.into_iter().flatten() {
        let (token, input) = server.add_input(serve::Input::File(f.clone()));
        let p = probe(&input).unwrap();
        let plan = plan(&p, &can(WEB), false).unwrap();
        let url = server.add_output(&token, plan.clone());
        for at in [0.0, 3.0] {
            let started = std::time::Instant::now();
            let mut body = ureq::get(&format!("{url}?t={at}"))
                .call()
                .unwrap()
                .into_body();
            let data = body.read_to_vec().unwrap();
            println!(
                "{} from {at} s: {} ({}), {} bytes in {:.2} s",
                f.display(),
                plan.mime,
                if plan.converts() {
                    "converted"
                } else {
                    "copied"
                },
                data.len(),
                started.elapsed().as_secs_f64()
            );
            assert_eq!(&data[4..8], b"ftyp", "an MP4");
            assert!(data.windows(4).any(|w| w == b"moof"), "in pieces");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Serves made-up files for a minute, for a browser to play through Media Source Extensions: the
/// addresses and types go to `$OUT/streams.json`.
/// `OUT=… cargo test --lib ffmpeg_serves_a_browser -- --ignored --nocapture`
#[test]
#[ignore]
fn ffmpeg_serves_a_browser() {
    let t = tools().expect("an ffmpeg");
    let out = PathBuf::from(std::env::var("OUT").expect("OUT"));
    let src = [
        "-f",
        "lavfi",
        "-i",
        "testsrc=s=640x360:d=20:r=25",
        "-f",
        "lavfi",
        "-i",
        "sine=d=20",
    ];
    let mut streams = vec![];
    for (name, args) in [
        (
            "copy.mkv",
            vec![
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "50", "-c:a", "aac",
            ],
        ),
        ("convert.wmv", vec!["-c:v", "wmv2", "-c:a", "wmav2"]),
    ] {
        let f = out.join(name);
        let ok = platform::command(&t.ffmpeg)
            .args(["-v", "error", "-y"])
            .args(src)
            .args(&args)
            .arg(&f)
            .status()
            .unwrap()
            .success();
        if !ok {
            continue;
        }
        let server = serve::server().unwrap();
        let (token, input) = server.add_input(serve::Input::File(f));
        let plan = plan(&probe(&input).unwrap(), &can(WEB), false).unwrap();
        let url = server.add_output(&token, plan.clone());
        streams.push(serde_json::json!({
            "name": name, "url": url, "mime": plan.mime, "duration": plan.duration
        }));
    }
    std::fs::write(
        out.join("streams.json"),
        serde_json::to_string(&streams).unwrap(),
    )
    .unwrap();
    println!("serving {streams:?}");
    std::thread::sleep(std::time::Duration::from_secs(90));
}
