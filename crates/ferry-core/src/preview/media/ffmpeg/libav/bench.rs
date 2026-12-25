use std::io::Read;
use std::time::Instant;

#[test]
#[ignore]
fn bench() {
    let Ok(input) = std::env::var("FERRY_BENCH_VIDEO") else {
        return;
    };
    assert!(super::available(), "no ffmpeg libraries");
    let (w, h) = (1280u32, 720u32);
    let frame = (w * h * 4) as usize;
    let time = |name: &str, n: u32, f: &mut dyn FnMut()| {
        let s = Instant::now();
        for _ in 0..n {
            f();
        }
        eprintln!("{name}: {:?}", s.elapsed() / n);
    };
    time("probe", 5, &mut || {
        super::streams(&input).unwrap().unwrap();
    });
    let mut at = 1.0;
    time("seek-bar picture (320×180)", 10, &mut || {
        at += 0.7;
        super::still(&input, at, 320, 180).unwrap().unwrap();
    });
    let mut at = 1.0;
    time("first frame after a seek", 5, &mut || {
        at += 1.3;
        let mut d = super::frames(&input, at, w, h).unwrap();
        let mut b = vec![0u8; frame];
        d.take_out().unwrap().read_exact(&mut b).unwrap();
    });
    let s = Instant::now();
    let mut d = super::frames(&input, 0.0, w, h).unwrap();
    let n = d.take_frames(frame).unwrap().take(240).count();
    let took = s.elapsed();
    eprintln!(
        "{n} frames: {took:?}, {:.1}× real time",
        n as f64 / 30.0 / took.as_secs_f64()
    );
}
