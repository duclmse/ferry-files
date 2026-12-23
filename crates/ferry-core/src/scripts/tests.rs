use super::*;
use crate::files::pack::zip_time;

static NEVER: AtomicBool = AtomicBool::new(false);

/// A script run for real, its progress dropped.
fn run(
    dev: Arc<Device>,
    dir: &str,
    items: &[String],
    name: &str,
    code: &str,
    stop: &'static AtomicBool,
) -> ScriptReport {
    run_with(dev, dir, items, name, code, stop, false, &|_| {}, quiet())
}

/// `super::run` on a folder and what's picked in it.
#[allow(clippy::too_many_arguments)]
fn run_with(
    dev: Arc<Device>,
    dir: &str,
    items: &[String],
    name: &str,
    code: &str,
    stop: &'static AtomicBool,
    trial: bool,
    tick: &(dyn Fn(ScriptProgress) + Sync),
    ask: Asker,
) -> ScriptReport {
    let on = On {
        dev,
        dir: dir.into(),
        items: items.to_vec(),
        searched: None,
    };
    super::run(&on, name, code, None, stop, trial, tick, ask)
}

/// `run_with` for the example script `file` of scripts/lua, which takes modules from its lib.
fn run_example(
    dev: Arc<Device>,
    dir: &str,
    items: &[String],
    file: &str,
    trial: bool,
    ask: Asker,
) -> ScriptReport {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/lua");
    let path = root.join(file);
    let code = std::fs::read_to_string(&path).unwrap();
    let on = On {
        dev,
        dir: dir.into(),
        items: items.to_vec(),
        searched: None,
    };
    let m = modules::Modules::of(&path, Some(&root));
    super::run(&on, file, &code, m, &NEVER, trial, &|_| {}, ask)
}

/// No one to ask: every question is cancelled.
fn quiet() -> Asker {
    Arc::new(|_, _, _| Ok(None))
}

/// Answers the script's questions with `answers`, in turn (then cancels), and notes each
/// question as "ask: text [default]" or "confirm: text".
fn answering(answers: &[Option<&str>], asked: Arc<Mutex<Vec<String>>>) -> Asker {
    let left = Mutex::new(
        answers
            .iter()
            .map(|a| a.map(String::from))
            .collect::<std::collections::VecDeque<_>>(),
    );
    Arc::new(move |text, default, confirm| {
        asked.lock().unwrap().push(if confirm {
            format!("confirm: {text}")
        } else {
            format!("ask: {text} [{}]", default.unwrap_or_default())
        });
        Ok(left.lock().unwrap().pop_front().flatten())
    })
}

/// A scratch folder on this computer, removed afterwards.
struct Scratch(std::path::PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> (Scratch, String) {
    let dir = std::env::temp_dir().join(format!("ferry-script-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let app = crate::platform::app_path(&dir);
    (Scratch(dir), app)
}

#[test]
fn scripts_list_read_and_write_through_the_device() {
    let (_s, dir) = scratch("rw");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let a = device::join(&dir, "a.txt");
    dev.write(&a, b"hello", None, true).unwrap();
    let code = r#"
        for _, e in ipairs(ferry.list(ferry.dir)) do print(e.name, e.size) end
        local s = ferry.read(ferry.items[1])
        ferry.write(ferry.join(ferry.dir, "b.txt"), s:upper())
        ferry.mkdir(ferry.join(ferry.dir, "sub"))
        print(ferry.basename(ferry.rename(ferry.join(ferry.dir, "b.txt"), "c.txt")))
    "#;
    let r = run(
        dev.clone(),
        &dir,
        std::slice::from_ref(&a),
        "t",
        code,
        &NEVER,
    );
    assert_eq!(r.error, None);
    assert_eq!(r.output, ["a.txt\t5", "c.txt"]);
    assert_eq!(r.changed, 3);
    assert_eq!(dev.read(&device::join(&dir, "c.txt")).unwrap().0, b"HELLO");
    assert!(
        dev.stat(&device::join(&dir, "sub"))
            .unwrap()
            .is_some_and(|e| e.dir)
    );
}

#[test]
fn scripts_get_no_io_or_os_and_say_what_went_wrong() {
    let (_s, dir) = scratch("sandbox");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    for code in ["io.open('x')", "os.remove('x')", "require('x')"] {
        let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
        assert!(r.error.is_some(), "{code}");
    }
    // Lua's base library comes with every Lua: its functions that read files aren't given.
    let r = run(
        dev.clone(),
        &dir,
        &[],
        "t",
        "assert(dofile == nil and loadfile == nil, 'dofile or loadfile is there')
assert(load('return 1 + 1')() == 2)
assert(not load(string.dump(function() end)), 'a binary chunk was loaded')",
        &NEVER,
    );
    assert_eq!(r.error, None);
    let r = run(
        dev.clone(),
        &dir,
        &[],
        "t",
        "ferry.read(ferry.join(ferry.dir, 'none.txt'))",
        &NEVER,
    );
    assert!(
        r.error
            .as_deref()
            .is_some_and(|e| e.starts_with("t.lua:1: No such file") && e.contains("none.txt")),
        "{:?}",
        r.error
    );
    // Caught, the error is a string, with the script's line.
    let r = run(
        dev.clone(),
        &dir,
        &[],
        "t",
        "local ok, e = pcall(function() local s = ferry.read('x') return s end)
print('skipped: ' .. e)",
        &NEVER,
    );
    assert_eq!(r.error, None);
    assert!(
        r.output[0].starts_with("skipped: t.lua:1: "),
        "{:?}",
        r.output
    );
    // A device error can be caught.
    let r = run(
        dev,
        &dir,
        &[],
        "t",
        "print(pcall(ferry.remove, ferry.join(ferry.dir, 'none')))",
        &NEVER,
    );
    assert_eq!(r.error, None);
    assert!(r.output[0].starts_with("false"), "{:?}", r.output);
}

#[test]
fn scripts_make_copy_move_and_delete_files_and_folders() {
    let (_s, dir) = scratch("tree");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = r#"
        local d = ferry.dir
        ferry.mkdir(ferry.join(d, "a/b/c"), true)
        ferry.create(ferry.join(d, "a/b/c/one.txt"), "1")
        ferry.create(ferry.join(d, "a/two.txt"))
        ferry.append(ferry.join(d, "a/two.txt"), "2")
        ferry.append(ferry.join(d, "a/two.txt"), "2")
        print(pcall(ferry.create, ferry.join(d, "a/two.txt"), "again"))
        ferry.copy(ferry.join(d, "a"), ferry.join(d, "copy"))
        print(pcall(ferry.copy, ferry.join(d, "a"), ferry.join(d, "copy")))
        print(pcall(ferry.copy, ferry.join(d, "a"), ferry.join(d, "a/b/in")))
        ferry.move(ferry.join(d, "copy"), ferry.join(d, "moved"))
        print(ferry.exists(ferry.join(d, "copy")), ferry.read(ferry.join(d, "moved/b/c/one.txt")), ferry.read(ferry.join(d, "moved/two.txt")))
        print(pcall(ferry.remove, ferry.join(d, "moved")))
        ferry.remove(ferry.join(d, "moved"), true)
        print(ferry.exists(ferry.join(d, "moved")))
    "#;
    let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
    assert_eq!(r.error, None, "{:?}", r.output);
    assert!(
        r.output[0].starts_with("false\t") && r.output[0].contains("already exists"),
        "{:?}",
        r.output
    );
    assert!(
        r.output[1].starts_with("false\t") && r.output[1].contains("Not replaced"),
        "{:?}",
        r.output
    );
    assert!(r.output[2].contains("into itself"), "{:?}", r.output);
    assert_eq!(r.output[3], "false\t1\t22");
    assert!(
        r.output[4].starts_with("false\t"),
        "a folder with things in it isn't deleted without `true`: {:?}",
        r.output
    );
    assert_eq!(r.output[5], "false");
    // The original is as it was.
    assert_eq!(
        dev.read(&device::join(&dir, "a/b/c/one.txt")).unwrap().0,
        b"1"
    );
}

/// The start of a PNG `w` × `h`: enough for its size to be read.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    b
}

#[test]
fn the_cleanup_script_keeps_only_big_media() {
    let (_s, dir) = scratch("clean");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let put = |name: &str, data: &[u8]| {
        dev.write(&device::join(&dir, name), data, None, true)
            .unwrap()
    };
    put("big.png", &png(800, 600));
    put("wide.png", &png(1200, 300));
    put("small.png", &png(120, 90));
    put("notes.txt", b"hello");
    put("song.mp3", b"ID3");
    dev.mkdir(&device::join(&dir, "sub")).unwrap();
    put("sub/tiny.png", &png(10, 10));
    let code = include_str!("../../../../scripts/lua/delete non-media and small media.lua");
    let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
    assert_eq!(r.error, None, "{:?}", r.output);
    let left: Vec<String> = dev
        .listdir(&dir)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    // Folders aren't gone into unless asked, and sounds are media.
    assert_eq!(left, ["big.png", "song.mp3", "sub"], "{:?}", r.output);
    assert!(
        dev.stat(&device::join(&dir, "sub/tiny.png"))
            .unwrap()
            .is_some()
    );
    assert_eq!(r.changed, 3);
}

#[test]
fn scripts_tell_gray_pages_from_colour_ones() {
    let (_s, dir) = scratch("colour");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let put = |name: &str, img: image::RgbImage| {
        let mut b = std::io::Cursor::new(Vec::new());
        img.write_to(&mut b, image::ImageFormat::Png).unwrap();
        dev.write(&device::join(&dir, name), b.get_ref(), None, true)
            .unwrap()
    };
    let gray = image::RgbImage::from_fn(200, 200, |x, _| {
        image::Rgb(if x % 10 < 2 { [0; 3] } else { [240; 3] })
    });
    let mut corner = gray.clone();
    for (x, y, p) in corner.enumerate_pixels_mut() {
        if x < 50 && y < 50 {
            *p = image::Rgb([200, 30, 30]);
        }
    }
    put("gray.png", gray);
    put("corner.png", corner);
    put(
        "photo.png",
        image::RgbImage::from_pixel(80, 60, image::Rgb([40, 120, 220])),
    );
    dev.write(&device::join(&dir, "notes.txt"), b"hi", None, true)
        .unwrap();
    let code = r#"
        for _, n in ipairs({"gray.png", "corner.png", "photo.png", "notes.txt"}) do
            local c = ferry.color(ferry.join(ferry.dir, n))
            if c then print(n, c.share > 0.5, c.peak > 0.5) else print(n, "nil") end
        end
    "#;
    let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output,
        [
            "gray.png\tfalse\tfalse",
            "corner.png\tfalse\ttrue",
            "photo.png\ttrue\ttrue",
            "notes.txt\tnil"
        ]
    );
    assert_eq!(r.changed, 0);
}

#[test]
fn the_grayscale_script_moves_gray_pictures_three_levels_down() {
    let (s, dir) = scratch("gray");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let put = |name: &str, img: image::RgbImage| {
        let mut b = std::io::Cursor::new(Vec::new());
        img.write_to(&mut b, image::ImageFormat::Png).unwrap();
        let path = device::join(&dir, name);
        std::fs::create_dir_all(s.0.join(name).parent().unwrap()).unwrap();
        dev.write(&path, b.get_ref(), None, true).unwrap()
    };
    let gray = image::RgbImage::from_fn(120, 120, |x, _| {
        image::Rgb(if x % 10 < 2 { [0; 3] } else { [240; 3] })
    });
    let mut corner = gray.clone();
    for (x, y, p) in corner.enumerate_pixels_mut() {
        if x < 30 && y < 30 {
            *p = image::Rgb([200, 30, 30]);
        }
    }
    put("a.png", gray.clone());
    put("b.png", corner);
    put(
        "c.png",
        image::RgbImage::from_pixel(40, 40, image::Rgb([40, 120, 220])),
    );
    put("x/a.png", gray.clone());
    put("x/y/z/deep.png", gray.clone());
    put("x/y/z/w/too deep.png", gray);
    dev.write(&device::join(&dir, "notes.txt"), b"hi", None, true)
        .unwrap();
    let code = include_str!("../../../../scripts/lua/move grayscale pictures.lua");
    // Tried first: it says what it would move, and moves nothing.
    let r = run_with(
        dev.clone(),
        &dir,
        &[],
        "t",
        code,
        &NEVER,
        true,
        &|_| {},
        quiet(),
    );
    assert_eq!(r.error, None, "{:?}", r.output);
    assert!(
        r.output
            .contains(&"Would move x/a.png to Grayscale/x/a.png".to_string())
    );
    assert_eq!(
        r.output.last().unwrap(),
        "Would move 3 grayscale pictures to Grayscale."
    );
    assert!(
        dev.stat(&device::join(&dir, "Grayscale"))
            .unwrap()
            .is_none()
    );
    let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
    assert_eq!(r.error, None, "{:?}", r.output);
    let is = |p: &str| dev.stat(&device::join(&dir, p)).unwrap().is_some();
    for p in [
        "Grayscale/a.png",
        "Grayscale/x/a.png",
        "Grayscale/x/y/z/deep.png",
    ] {
        assert!(is(p), "{p} {:?}", r.output);
    }
    for p in ["b.png", "c.png", "notes.txt", "x/y/z/w/too deep.png"] {
        assert!(is(p), "{p} {:?}", r.output);
    }
    assert!(!is("a.png") && !is("x/a.png"));
    assert_eq!(
        r.output.last().unwrap(),
        "Moved 3 grayscale pictures to Grayscale."
    );
}

#[cfg(feature = "archive")]
#[test]
fn scripts_read_whats_in_a_tar_as_in_a_zip() {
    let (_s, dir) = scratch("tar");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let tar = crate::preview::packed::tests::tar_of(&[
        ("ch1/a.txt", b"plain text"),
        ("b.txt", &b"abc".repeat(100)),
    ]);
    let a = device::join(&dir, "a.cbt");
    dev.write(&a, &tar, None, true).unwrap();
    let code = r#"
        local t = ferry.items[1]
        local items, total = ferry.zip(t)
        print(total)
        for _, e in ipairs(items) do print(e.name, e.size, e.dir, e.stored) end
        print(ferry.unzip(t, "ch1/a.txt"))
        print(ferry.unzip(t, "/b.txt", 298, 10))
        print(pcall(ferry.unzip, t, "nope.txt"))
    "#;
    let stop = Box::leak(Box::new(AtomicBool::new(false)));
    let r = run(dev, &dir, std::slice::from_ref(&a), "tar", code, stop);
    assert_eq!(r.error, None);
    assert_eq!(
        r.output[..5],
        [
            "2",
            "ch1/a.txt	10	false	true",
            "b.txt	300	false	true",
            "plain text	10",
            "bc	300",
        ]
    );
    assert!(
        r.output[5].starts_with("false	") && r.output[5].contains("isn't in the tar archive"),
        "{}",
        r.output[5]
    );
}

/// The pictures in a RAR, made smaller and packed into a new ZIP with what else was in it.
#[cfg(feature = "archive")]
#[test]
fn scripts_resize_the_pictures_in_a_rar_into_a_new_zip() {
    use std::io::{Cursor, Read};
    let (_s, dir) = scratch("rar-resize");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let encoded = |img: image::DynamicImage, f: image::ImageFormat| {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), f).unwrap();
        out
    };
    let jpg = encoded(
        image::RgbImage::from_pixel(300, 200, image::Rgb([20, 120, 220])).into(),
        image::ImageFormat::Jpeg,
    );
    let png = encoded(
        image::RgbaImage::from_pixel(100, 100, image::Rgba([0, 0, 0, 0])).into(),
        image::ImageFormat::Png,
    );
    let rar = crate::preview::packed::tests::rar_of(&[
        ("pages/01.jpeg", &jpg),
        ("pages/02.png", &png),
        ("ComicInfo.xml", b"<ComicInfo/>"),
    ]);
    let a = device::join(&dir, "book.cbr");
    dev.write(&a, &rar, None, true).unwrap();
    let code = r#"
        local rar = ferry.items[1]
        local z = ferry.new_zip(ferry.join(ferry.dir, "small.zip"))
        for _, e in ipairs(ferry.zip(rar)) do
          if not e.dir then
            local data = ferry.unzip(rar, e.name)
            local small, ext, w, h = ferry.resize(data, 64)
            if small then
              local name = e.name:gsub("%.[^./]+$", "") .. "." .. ext
              z:add(name, small)
              print(name, w, h)
            else
              z:add(e.name, data)
              print(e.name, "as it was")
            end
          end
        end
        print(pcall(z.add, z, "ComicInfo.xml", "again"))
        print(pcall(z.add, z, "../up.txt", "x"))
        print(z:close())
        print(pcall(z.add, z, "late.txt", "x"))
        print(pcall(ferry.new_zip, ferry.join(ferry.dir, "small.zip")))
        ferry.new_zip(ferry.join(ferry.dir, "never.zip")):add("a.txt", "a")
    "#;
    let stop = Box::leak(Box::new(AtomicBool::new(false)));
    let r = run(
        dev.clone(),
        &dir,
        std::slice::from_ref(&a),
        "rar",
        code,
        stop,
    );
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output[..],
        [
            "pages/01.jpg\t64\t43".to_string(),
            "pages/02.png\t64\t64".into(),
            "ComicInfo.xml\tas it was".into(),
            "false\tComicInfo.xml is in the ZIP already.".into(),
            "false\t“../up.txt” can't be a name in a ZIP: give one like Photos/a.jpg.".into(),
            "3".into(),
            "false\tThis ZIP is closed: add files before zip:close().".into(),
            format!("false\t{dir}/small.zip is already there. Not replaced."),
            "never.zip wasn't made: zip:close() makes it.".into(),
        ]
    );
    assert!(
        dev.stat(&device::join(&dir, "never.zip"))
            .unwrap()
            .is_none()
    );

    let (zipped, _) = dev.read(&device::join(&dir, "small.zip")).unwrap();
    let mut z = zip::ZipArchive::new(Cursor::new(zipped)).unwrap();
    let mut names: Vec<_> = (0..z.len())
        .map(|i| z.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    names.sort();
    assert_eq!(names, ["ComicInfo.xml", "pages/01.jpg", "pages/02.png"]);
    let mut read = |name: &str| {
        let mut out = vec![];
        z.by_name(name).unwrap().read_to_end(&mut out).unwrap();
        out
    };
    let page = image::load_from_memory(&read("pages/01.jpg")).unwrap();
    assert_eq!((page.width(), page.height()), (64, 43));
    let page = image::load_from_memory(&read("pages/02.png")).unwrap();
    assert!(page.color().has_alpha());
    assert_eq!(read("ComicInfo.xml"), b"<ComicInfo/>");
}

/// The example script that makes pictures smaller, by the side asked for, in place or into a
/// "resized" folder.
#[test]
fn the_resize_pictures_script_makes_them_smaller_by_the_side_asked() {
    use std::io::Cursor;
    let (_s, dir) = scratch("resize-pictures");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let at = |p: &str| device::join(&dir, p);
    std::fs::create_dir_all(crate::platform::native(&at("a/sub"))).unwrap();
    let put = |p: &str, img: image::DynamicImage, f: image::ImageFormat| {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), f).unwrap();
        dev.write(&at(p), &out, None, true).unwrap();
    };
    let rgb = |w, h| image::DynamicImage::from(image::RgbImage::new(w, h));
    let size = |p: &str| {
        let (data, _) = dev.read(&at(p)).unwrap();
        let i = image::load_from_memory(&data).unwrap();
        (i.width(), i.height())
    };
    use image::ImageFormat::{Bmp, Jpeg, Png};
    put("a/wide.jpg", rgb(300, 200), Jpeg);
    put("a/tall.png", rgb(100, 400), Png);
    // Made a JPEG: x.jpg.
    put("a/x.bmp", rgb(80, 160), Bmp);
    // Fits already.
    put("a/small.jpg", rgb(40, 20), Jpeg);
    put("a/sub/in.jpg", rgb(300, 200), Jpeg);
    dev.write(&at("a/note.txt"), b"text", None, true).unwrap();

    // By the height, in place, folders inside too.
    let asked = Arc::new(Mutex::new(vec![]));
    let ask = answering(
        &[Some("100 height"), Some("yes"), Some("yes")],
        asked.clone(),
    );
    let r = run_example(
        dev.clone(),
        &dir,
        &[at("a")],
        "resize pictures.lua",
        false,
        ask,
    );
    assert_eq!(r.error, None, "{:?}", r.output);
    let asked = asked.lock().unwrap().clone();
    assert!(asked[1].starts_with("confirm: Also make the pictures in the folders inside"));
    assert!(
        asked[2].starts_with("confirm: Replace the 5 pictures"),
        "{asked:?}"
    );
    assert_eq!(size("a/wide.jpg"), (150, 100));
    assert_eq!(size("a/tall.png"), (25, 100));
    assert_eq!(size("a/x.jpg"), (50, 100));
    assert!(dev.stat(&at("a/x.bmp")).unwrap().is_none());
    assert_eq!(size("a/small.jpg"), (40, 20));
    assert_eq!(size("a/sub/in.jpg"), (150, 100));
    assert_eq!(
        r.output.last().unwrap(),
        "Made 4 of 5 pictures 100 pixels high, 1 fits already."
    );

    // By the shorter side, into "resized", this folder only; a name there already is kept.
    std::fs::create_dir(crate::platform::native(&at("a/resized"))).unwrap();
    put("a/resized/tall.png", rgb(1, 1), Png);
    let ask = answering(
        &[Some("10 shorter"), None, None],
        Arc::new(Mutex::new(vec![])),
    );
    let r = run_example(
        dev.clone(),
        &dir,
        &[at("a")],
        "resize pictures.lua",
        false,
        ask,
    );
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(size("a/resized/wide.jpg"), (15, 10));
    assert_eq!(size("a/resized/small.jpg"), (20, 10));
    assert_eq!(size("a/resized/tall.png"), (1, 1));
    assert_eq!(size("a/wide.jpg"), (150, 100));
    assert!(dev.stat(&at("a/resized/in.jpg")).unwrap().is_none());
    let out = r.output.join("\n");
    assert!(
        out.contains("tall.png: kept as it is, resized/tall.png is already there"),
        "{out}"
    );
    assert!(
        out.ends_with("Made 3 of 4 pictures 10 pixels on the shorter side, 1 kept as it is."),
        "{out}"
    );

    // What isn't a size stops it, changing nothing.
    let ask = answering(&[Some("1600 huge")], Arc::new(Mutex::new(vec![])));
    let r = run_example(
        dev.clone(),
        &dir,
        &[at("a")],
        "resize pictures.lua",
        false,
        ask,
    );
    assert_eq!(r.error, None);
    assert_eq!(
        r.output,
        [
            "1600 huge isn't a size: “huge” isn't a size or a side. Type a whole number such as 1600, or 1600 width."
        ]
    );
}

/// The example script that converts archives to ZIPs, shrinking the pictures in them.
#[cfg(feature = "archive")]
#[test]
fn the_convert_archives_script_makes_zips_with_smaller_pictures() {
    use std::io::{Cursor, Read};
    let (_s, dir) = scratch("convert-archives");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let at = |p: &str| device::join(&dir, p);
    let encoded = |img: image::DynamicImage, f: image::ImageFormat| {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), f).unwrap();
        out
    };
    let rgb = |w, h| image::RgbImage::from_pixel(w, h, image::Rgb([20, 120, 220]));
    let jpg = encoded(rgb(300, 200).into(), image::ImageFormat::Jpeg);
    let png = encoded(
        image::RgbaImage::from_pixel(100, 100, image::Rgba([0, 0, 0, 0])).into(),
        image::ImageFormat::Png,
    );
    let bmp = encoded(rgb(80, 80).into(), image::ImageFormat::Bmp);
    let tiny = encoded(rgb(10, 10).into(), image::ImageFormat::Jpeg);
    let rar = crate::preview::packed::tests::rar_of(&[
        ("pages/01.jpeg", &jpg),
        ("pages/02.png", &png),
        // Made a JPEG, so 03.jpg.
        ("pages/03.bmp", &bmp),
        // 04.jpg is taken: kept as it is.
        ("pages/04.bmp", &bmp),
        ("pages/04.jpg", &tiny),
        ("ComicInfo.xml", b"<ComicInfo/>"),
    ]);
    dev.write(&at("book.cbr"), &rar, None, true).unwrap();
    // book.cbz is taken: the script asks for another name.
    dev.write(&at("book.cbz"), b"someone else's", None, true)
        .unwrap();
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    let mut h = tar::Header::new_gnu();
    h.set_size(5);
    h.set_mode(0o644);
    tar.append_data(&mut h, "logs/a.txt", &b"hello"[..])
        .unwrap();
    let tgz = tar.into_inner().unwrap().finish().unwrap();
    dev.write(&at("logs.tar.gz"), &tgz, None, true).unwrap();
    dev.write(&at("note.txt"), b"not an archive", None, true)
        .unwrap();
    let script = "convert archives to zip.lua";
    let items = [at("book.cbr"), at("logs.tar.gz"), at("note.txt")];
    let answers = [Some("64"), Some("yes"), Some("book new.cbz")];

    // Tried: it asks the same, says what it would do, and changes nothing.
    let ask = answering(&answers, Arc::new(Mutex::new(vec![])));
    let r = run_example(dev.clone(), &dir, &items, script, true, ask);
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output,
        [
            "Would make book new.cbz",
            "Would delete book.cbr",
            "Would make logs.zip",
            "Would delete logs.tar.gz",
            "Would convert 2 of 2, then delete them.",
        ]
    );
    assert!(dev.stat(&at("book new.cbz")).unwrap().is_none());
    assert!(dev.stat(&at("logs.zip")).unwrap().is_none());
    assert!(dev.stat(&at("book.cbr")).unwrap().is_some());

    let asked = Arc::new(Mutex::new(vec![]));
    let ask = answering(&answers, asked.clone());
    let r = run_example(dev.clone(), &dir, &items, script, false, ask);
    assert_eq!(r.error, None, "{:?}", r.output);
    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 3, "{asked:?}");
    assert!(asked[0].starts_with("ask: Make the pictures inside at most"));
    assert!(asked[1].starts_with("confirm: Delete 2 archives once converted?"));
    assert_eq!(
        asked[2],
        "ask: book.cbz is already there. Name the ZIP for book.cbr (Cancel skips it): [book (2).cbz]"
    );
    assert_eq!(
        r.output,
        [
            "converted book.cbr into book new.cbz (6 files, 3 pictures made smaller)",
            "deleted book.cbr",
            "converted logs.tar.gz into logs.zip (1 file, 0 pictures made smaller)",
            "deleted logs.tar.gz",
            "Converted 2 of 2, deleted 2, 0 not converted.",
        ]
    );
    assert_eq!(
        zip_names(&at("book new.cbz")),
        [
            "ComicInfo.xml",
            "pages/01.jpeg",
            "pages/02.png",
            "pages/03.jpg",
            "pages/04.bmp",
            "pages/04.jpg"
        ]
    );
    assert_eq!(zip_names(&at("logs.zip")), ["logs/a.txt"]);
    let f = std::fs::File::open(crate::platform::native(&at("book new.cbz"))).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut read = |name: &str| {
        let mut out = vec![];
        z.by_name(name).unwrap().read_to_end(&mut out).unwrap();
        out
    };
    let size = |b: &[u8]| {
        let p = image::load_from_memory(b).unwrap();
        (p.width(), p.height())
    };
    assert_eq!(size(&read("pages/01.jpeg")), (64, 43));
    assert_eq!(size(&read("pages/02.png")), (64, 64));
    assert_eq!(size(&read("pages/03.jpg")), (64, 64));
    assert_eq!(read("pages/04.bmp"), bmp);
    assert_eq!(read("pages/04.jpg"), tiny);
    assert_eq!(read("ComicInfo.xml"), b"<ComicInfo/>");
    // The originals are gone, backed up; the file that was there isn't touched.
    assert!(dev.stat(&at("book.cbr")).unwrap().is_none());
    assert!(dev.stat(&at("logs.tar.gz")).unwrap().is_none());
    assert_eq!(dev.read(&at("book.cbz")).unwrap().0, b"someone else's");
    assert!(dev.stat(&at("note.txt")).unwrap().is_some());
}

/// The example rule that shrinks downloaded archives' pictures to 2560 pixels, in place.
#[cfg(feature = "archive")]
#[test]
fn the_downloaded_archives_rule_shrinks_their_pictures() {
    use std::io::{Cursor, Read, Write};
    let (_s, dir) = scratch("shrink-downloads");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let at = |p: &str| device::join(&dir, p);
    let size_of = |b: &[u8]| {
        let p = image::load_from_memory(b).unwrap();
        (p.width(), p.height())
    };
    let picture = |w, h| {
        let mut out = Vec::new();
        image::DynamicImage::from(image::RgbImage::from_pixel(
            w,
            h,
            image::Rgb([20, 120, 220]),
        ))
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
        out
    };
    let wide = picture(3000, 120);
    let small = picture(200, 100);
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("a/wide.png", &wide),
        ("a/small.png", &small),
        ("note.txt", &b"hi".to_vec()),
    ] {
        z.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(data).unwrap();
    }
    let big_zip = z.finish().unwrap().into_inner();
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    z.start_file("small.png", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(&small).unwrap();
    let fits_zip = z.finish().unwrap().into_inner();
    let rar = crate::preview::packed::tests::rar_of(&[("01.png", &picture(1000, 2600))]);
    dev.write(&at("pics.zip"), &big_zip, None, true).unwrap();
    dev.write(&at("fits.zip"), &fits_zip, None, true).unwrap();
    dev.write(&at("comic.cbr"), &rar, None, true).unwrap();
    let items = [at("pics.zip"), at("fits.zip"), at("comic.cbr")];
    let script = "shrink downloaded archives.lua";
    let code = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/lua")
            .join(script),
    )
    .unwrap();
    let ons: Vec<_> = code
        .lines()
        .filter_map(|l| l.strip_prefix("--@on "))
        .collect();
    assert_eq!(ons.len(), 1);
    for on in ons {
        let t = super::rules::Trigger::parse(on).unwrap();
        assert!(format!("{t:?}").contains("Downloads"), "{t:?}");
    }

    let r = run_example(dev.clone(), &dir, &items, script, true, quiet());
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output,
        [
            "Would make pics (smaller).zip",
            "Would make 1 of 3 files in pics.zip smaller",
            "fits.zip: every picture fits in 2560 pixels already",
            "Would make comic (smaller).cbz",
            "Would make 1 of 1 files in comic.cbr smaller",
        ]
    );
    assert_eq!(dev.read(&at("pics.zip")).unwrap().0, big_zip);

    let r = run_example(dev.clone(), &dir, &items, script, false, quiet());
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output,
        [
            "pics.zip: 1 pictures made smaller, now pics.zip",
            "fits.zip: every picture fits in 2560 pixels already",
            "comic.cbr: 1 pictures made smaller, now comic.cbz",
        ]
    );
    assert_eq!(
        zip_names(&at("pics.zip")),
        ["a/small.png", "a/wide.png", "note.txt"]
    );
    let f = std::fs::File::open(crate::platform::native(&at("pics.zip"))).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut read = |name: &str| {
        let mut out = vec![];
        z.by_name(name).unwrap().read_to_end(&mut out).unwrap();
        out
    };
    assert_eq!(size_of(&read("a/wide.png")), (2560, 102));
    assert_eq!(read("a/small.png"), small);
    assert_eq!(read("note.txt"), b"hi");
    let f = std::fs::File::open(crate::platform::native(&at("comic.cbz"))).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut out = vec![];
    z.by_name("01.png").unwrap().read_to_end(&mut out).unwrap();
    assert_eq!(size_of(&out), (985, 2560));
    assert!(dev.stat(&at("comic.cbr")).unwrap().is_none());
    assert!(dev.stat(&at("pics (smaller).zip")).unwrap().is_none());
    assert_eq!(dev.read(&at("fits.zip")).unwrap().0, fits_zip);
}

/// A trial makes no ZIP: it checks the names and says it would make one.
#[test]
fn a_trial_makes_no_zip() {
    let (_s, dir) = scratch("zip-trial");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = r#"
        local z = ferry.new_zip(ferry.join(ferry.dir, "out.zip"))
        z:add("a.txt", "a")
        print(z:close(), ferry.exists(z.path))
        print(pcall(ferry.new_zip, ferry.join(ferry.dir, "out.zip")))
        print(pcall(ferry.new_zip, ferry.join(ferry.dir, "nope/out.zip")))
        print(ferry.resize("not a picture", 10))
        print(pcall(ferry.resize, "x", 0))
        print(pcall(ferry.resize, "x", 10, {format = "gif"}))
    "#;
    let stop = Box::leak(Box::new(AtomicBool::new(false)));
    let r = run_with(
        dev.clone(),
        &dir,
        &[],
        "trial",
        code,
        stop,
        true,
        &|_| {},
        quiet(),
    );
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output[..],
        [
            "Would make out.zip".to_string(),
            "1\ttrue".into(),
            format!("false\t{dir}/out.zip is already there. Not replaced."),
            format!("false\tThe folder {dir}/nope isn't there."),
            "nil".into(),
            "false\tferry.resize needs a size of at least 1 pixel.".into(),
            "false\tferry.resize makes \"jpg\" or \"png\", not “gif”.".into(),
        ]
    );
    assert!(dev.stat(&device::join(&dir, "out.zip")).unwrap().is_none());
}

/// `ferry.pack` makes a tar, gzipped or not, or bzip2ed, when the name says so, and Ferry reads
/// each back as it reads a ZIP.
#[cfg(feature = "archive")]
#[test]
fn scripts_pack_folders_into_tars() {
    let (_s, dir) = scratch("tars");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    dev.mkdir(&device::join(&dir, "Trip")).unwrap();
    dev.write(&device::join(&dir, "Trip/a.txt"), b"aaa", None, true)
        .unwrap();
    let code = r#"
        for _, name in ipairs({"t.tar", "t.tar.gz", "t.tar.bz2"}) do
          local to = ferry.join(ferry.dir, name)
          local n = ferry.pack(ferry.join(ferry.dir, "Trip"), to)
          local names = {}
          for _, e in ipairs(ferry.zip(to)) do names[#names + 1] = e.name end
          print(name, n, table.concat(names, " "), (ferry.unzip(to, "Trip/a.txt")))
        end
        print(pcall(ferry.new_zip, ferry.join(ferry.dir, "x.tgz")))
    "#;
    let stop = Box::leak(Box::new(AtomicBool::new(false)));
    let r = run(dev, &dir, &[], "tars", code, stop);
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output[..],
        [
            "t.tar\t1\tTrip/ Trip/a.txt\taaa",
            "t.tar.gz\t1\tTrip/ Trip/a.txt\taaa",
            "t.tar.bz2\t1\tTrip/ Trip/a.txt\taaa",
            "false\tferry.new_zip makes ZIPs, not a tar.gz: name it .zip, or ferry.pack a folder into a tar.gz.",
        ]
    );
}

/// Paths are taken as they are, a name with `$`, `~` or `%` in it too; the script makes the
/// system's own paths app paths, with `ferry.app_path` or `ferry.expand`, when it wants to.
#[test]
fn scripts_choose_how_the_computers_own_paths_are_read() {
    let (_s, dir) = scratch("given");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let odd = device::join(&dir, "$HOME ~ %P%.txt");
    dev.write(&odd, b"odd", None, true).unwrap();
    let native = crate::platform::native(&odd).display().to_string();
    let home = crate::platform::app_path(&dirs::home_dir().unwrap());
    let code = format!(
        r#"
        print(ferry.read(ferry.list(ferry.dir)[1].path))
        print(ferry.read(ferry.app_path({native:?})))
        print(ferry.expand("~/x") == {home:?} .. "/x", ferry.app_path("~/x"))
        print(ferry.os)
        print(pcall(ferry.read, "~/x"))
    "#
    );
    let stop = Box::leak(Box::new(AtomicBool::new(false)));
    let r = run(dev, &dir, &[], "given", &code, stop);
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output[..4],
        ["odd", "odd", "true\t~/x", std::env::consts::OS]
    );
    assert!(r.output[4].starts_with("false\t"), "{:?}", r.output);
}

#[test]
fn scripts_read_whats_in_a_zip_a_range_at_a_time() {
    use std::io::Write;
    let (_s, dir) = scratch("zip");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = |how| zip::write::SimpleFileOptions::default().compression_method(how);
        z.add_directory("ch1/", o(zip::CompressionMethod::Stored))
            .unwrap();
        z.start_file("ch1/stored.txt", o(zip::CompressionMethod::Stored))
            .unwrap();
        z.write_all(b"plain text").unwrap();
        z.start_file("ch1/packed.txt", o(zip::CompressionMethod::Deflated))
            .unwrap();
        z.write_all(&b"abc".repeat(100)).unwrap();
        z.finish().unwrap();
    }
    let a = device::join(&dir, "a.cbz");
    dev.write(&a, buf.get_ref(), None, true).unwrap();
    let code = r#"
        local zip = ferry.items[1]
        local items, total = ferry.zip(zip)
        print(total)
        for _, e in ipairs(items) do print(e.name, e.size, e.dir, e.stored) end
        print(ferry.unzip(zip, "ch1/stored.txt"))
        print(ferry.unzip(zip, "/ch1/stored.txt", 6))
        print(ferry.unzip(zip, "ch1/packed.txt", 298, 10))
        print(#ferry.unzip(zip, "ch1/packed.txt"))
        print(pcall(ferry.unzip, zip, "nope.txt"))
        print(pcall(ferry.zip, ferry.dir))
    "#;
    let stop = Box::leak(Box::new(AtomicBool::new(false)));
    let r = run(dev, &dir, std::slice::from_ref(&a), "zip", code, stop);
    assert_eq!(r.error, None);
    assert_eq!(
        r.output[..8],
        [
            "3",
            "ch1/\t0\ttrue\ttrue",
            "ch1/stored.txt\t10\tfalse\ttrue",
            "ch1/packed.txt\t300\tfalse\tfalse",
            "plain text\t10",
            "text\t10",
            "bc\t300",
            "300",
        ]
    );
    assert!(
        r.output[8].starts_with("false\t") && r.output[8].contains("nope.txt: not in the archive."),
        "{}",
        r.output[8]
    );
    assert!(
        r.output[9].contains("is a folder, not an archive."),
        "{}",
        r.output[9]
    );
}

#[test]
fn a_trial_tells_its_changes_and_makes_none() {
    let (_s, dir) = scratch("trial");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let a = device::join(&dir, "a.txt");
    dev.write(&a, b"hello", None, true).unwrap();
    let code = r#"
        ferry.write(ferry.join(ferry.dir, "b.txt"), "new")
        ferry.mkdir(ferry.join(ferry.dir, "sub/deeper"), true)
        print(ferry.exists(ferry.join(ferry.dir, "sub")))
        ferry.move(ferry.items[1], ferry.join(ferry.dir, "sub/a.txt"))
        print(ferry.exists(ferry.items[1]), ferry.stat(ferry.items[1]))
        print(pcall(ferry.create, ferry.join(ferry.dir, "sub/a.txt")))
        ferry.remove(ferry.join(ferry.dir, "sub"), true)
    "#;
    let r = run_with(
        dev.clone(),
        &dir,
        std::slice::from_ref(&a),
        "t",
        code,
        &NEVER,
        true,
        &|_| {},
        quiet(),
    );
    assert_eq!(r.error, None, "{:?}", r.output);
    let sub_a = device::join(&dir, "sub/a.txt");
    assert_eq!(
        r.output,
        [
            "Would write b.txt".to_string(),
            "Would make folder sub/deeper".into(),
            "true".into(),
            "Would move a.txt to sub/a.txt".into(),
            "false\tnil".into(),
            format!("false\t{sub_a} is already there. Not replaced."),
            "Would delete sub".into(),
        ]
    );
    assert_eq!(r.changed, 4);
    let names: Vec<String> = dev
        .listdir(&dir)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["a.txt"]);
    assert_eq!(dev.read(&a).unwrap().0, b"hello");
}

#[test]
fn what_a_script_prints_comes_while_it_runs() {
    let (s, dir) = scratch("live");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let flag = s.0.join("seen");
    let got = Mutex::new(Vec::<ScriptProgress>::new());
    let tick = |p: ScriptProgress| {
        if p.lines.iter().any(|l| l == "first") {
            let _ = std::fs::write(&flag, b"");
        }
        got.lock().unwrap().push(p);
    };
    // Waits (for a while at most) until the first line has been sent.
    let code = r#"
        print("first")
        local seen = ferry.join(ferry.dir, "seen")
        for _ = 1, 1000000 do
          if ferry.exists(seen) then break end
        end
        print("second")
    "#;
    let r = run_with(dev, &dir, &[], "t", code, &NEVER, false, &tick, quiet());
    assert_eq!(r.error, None);
    assert_eq!(r.output, ["first", "second"]);
    let got = got.into_inner().unwrap();
    assert_eq!(
        got.first().map(|p| p.lines.clone()),
        Some(vec!["first".to_string()])
    );
}

#[test]
fn new_lines_are_told_once_even_past_the_last_kept() {
    let out = Out::default();
    out.push("a".into());
    let (lines, seen) = out.since(0);
    assert_eq!((lines, seen), (vec!["a".to_string()], 1));
    for i in 0..OUTPUT_MAX + 5 {
        out.push(i.to_string());
    }
    let (lines, seen) = out.since(seen);
    assert_eq!(lines.len(), OUTPUT_MAX);
    assert_eq!(lines.last().map(String::as_str), Some("2004"));
    assert_eq!(out.since(seen).0, Vec::<String>::new());
}

#[test]
fn stop_ends_a_script() {
    let (_s, dir) = scratch("stop");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let r = run(dev, &dir, &[], "t", "while true do end", &STOPPED);
    assert_eq!(
        r.error.as_deref().map(|e| e.contains("Stopped.")),
        Some(true),
        "{:?}",
        r.error
    );
}

#[test]
fn about_is_the_first_comment() {
    assert_eq!(about("-- Lists sizes.\nprint(1)"), "Lists sizes.");
    assert_eq!(about("print(1)"), "");
}

#[test]
fn scripts_read_json_toml_yaml_and_xml() {
    let (_s, dir) = scratch("config");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = r#"
        local j = ferry.json('{"name": "x", "list": [1, null, 3], "n": null}')
        print(j.name, #j.list, j.list[2] == ferry.null, j.n == ferry.null)
        print(ferry.json("null"), math.type(ferry.json("2")), ferry.json("2.5"))
        local t = ferry.toml('[server]\nport = 8080\nhosts = ["a", "b"]\n')
        print(t.server.port, t.server.hosts[2])
        local a, b = ferry.yaml("x: 1\n---\n- y\n- ~\n")
        print(a.x, b[1], b[2] == ferry.null)
        local x = ferry.xml('<conf v="2"><name>A &amp; B</name><empty/></conf>')
        print(x.tag, x.attr.v, #x, x[1].tag, x[1][1], x[2].tag, #x[2])
        print(pcall(ferry.yaml, "a: 1\na: 2\n"))
        print(pcall(ferry.json, "{"))
        print(pcall(ferry.xml, "<a><b></a>"))
    "#;
    let r = run(dev, &dir, &[], "t", code, &NEVER);
    assert_eq!(r.error, None);
    assert_eq!(
        r.output[..5],
        [
            "x\t3\ttrue\ttrue",
            "nil\tinteger\t2.5",
            "8080\tb",
            "1\ty\ttrue",
            "conf\t2\t2\tname\tA & B\tempty\t0",
        ]
    );
    assert_eq!(
        r.output[5],
        "false\tYAML line 2: the key \"a\" is there twice"
    );
    assert!(
        r.output[6].starts_with("false\tJSON line 1: "),
        "{}",
        r.output[6]
    );
    assert!(
        r.output[7].starts_with("false\tXML line 1: "),
        "{}",
        r.output[7]
    );
}

#[test]
fn the_cbz_script_names_each_from_its_comicinfo_xml_or_info_yaml() {
    use std::io::Write;
    let (_s, dir) = scratch("cbz-names");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let cbz = |name: &str, info: &[(&str, &str)]| {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("001.jpg", o).unwrap();
            z.write_all(b"x").unwrap();
            for (at, text) in info {
                z.start_file(*at, o).unwrap();
                z.write_all(text.as_bytes()).unwrap();
            }
            z.finish().unwrap();
        }
        dev.write(&device::join(&dir, name), buf.get_ref(), None, true)
            .unwrap();
    };
    cbz(
        "a.cbz",
        &[("info.yaml", "Title: \"Night: Part 1\"\nAuthor: Kim\n")],
    );
    cbz(
        "b.cbz",
        &[("x/Info.YAML", "title: Two\nauthors:\n  - A\n  - B/C\n")],
    );
    cbz("c.cbz", &[("info.yaml", "title: Alone\n")]);
    cbz("d.cbz", &[]);
    cbz("e.cbz", &[("info.yaml", "title: [broken\n")]);
    cbz("f.cbz", &[("info.yaml", "title: Alone\n")]);
    // ComicInfo.xml: series, number and title; writers as one line.
    cbz(
        "g.cbz",
        &[(
            "ComicInfo.xml",
            "<?xml version=\"1.0\"?>\n<ComicInfo>\n  <Series>Rock &amp; Roll</Series>\n  \
             <Number>3</Number>\n  <Title>Chapter Three</Title>\n  \
             <Writer>Ann Lee,Bo Park</Writer>\n</ComicInfo>\n",
        )],
    );
    // Both: ComicInfo.xml's title, info.yaml's author (ComicInfo.xml has none).
    cbz(
        "h.cbz",
        &[
            ("info.yaml", "title: Other\nauthor: Lee\n"),
            (
                "comicinfo.XML",
                "<ComicInfo><Title>Solo</Title></ComicInfo>",
            ),
        ],
    );
    cbz("i.cbz", &[("ComicInfo.xml", "<ComicInfo><Title>Open")]);
    // Tried first: the names it would give, and nothing renamed.
    let r = run_example(dev.clone(), &dir, &[], "rename cbz.lua", true, quiet());
    assert_eq!(r.error, None, "{:?}", r.output);
    assert!(dev.stat(&device::join(&dir, "a.cbz")).unwrap().is_some());
    let r = run_example(dev.clone(), &dir, &[], "rename cbz.lua", false, quiet());
    assert_eq!(r.error, None, "{:?}", r.output);
    let mut names: Vec<String> = dev
        .listdir(&dir)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "Alone.cbz",
            "[A, B_C] Two.cbz",
            "[Ann Lee, Bo Park] Rock & Roll #3 - Chapter Three.cbz",
            "[Kim] Night - Part 1.cbz",
            "[Lee] Solo.cbz",
            "d.cbz",
            "e.cbz",
            "f.cbz",
            "i.cbz",
        ],
        "{:?}",
        r.output
    );
    let out = r.output.join("\n");
    assert!(
        out.contains("d.cbz: kept, no ComicInfo.xml or info.yaml in it"),
        "{out}"
    );
    assert!(out.contains("i.cbz: kept, XML"), "{out}");
    assert!(out.contains("e.cbz: kept, YAML line 1"), "{out}");
    assert!(
        out.contains("f.cbz: kept, Alone.cbz is already there"),
        "{out}"
    );
    assert!(
        out.ends_with("Renamed 5 of 9 CBZs, 4 kept as they are."),
        "{out}"
    );
}

#[test]
fn the_index_script_puts_each_zip_and_cbz_in_a_database_and_follows_changes() {
    use std::io::Write;
    let (_s, dir) = scratch("index-archives");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let at = |p: &str| device::join(&dir, p);
    std::fs::create_dir_all(crate::platform::native(&at("a/sub"))).unwrap();
    let zip_of = |p: &str, files: &[(&str, &str)]| {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            z.add_directory("pages/", o).unwrap();
            for (name, text) in files {
                z.start_file(*name, o).unwrap();
                z.write_all(text.as_bytes()).unwrap();
            }
            z.finish().unwrap();
        }
        std::fs::write(crate::platform::native(&at(p)), buf.get_ref()).unwrap();
    };
    zip_of(
        "a/one.cbz",
        &[
            ("pages/001.jpg", "xx"),
            ("pages/002.png", "yyy"),
            (
                "ComicInfo.xml",
                "<ComicInfo><Series>Night</Series><Number>2</Number><Writer>Kim</Writer></ComicInfo>",
            ),
        ],
    );
    zip_of("a/sub/two.zip", &[("notes.txt", "hello")]);
    dev.write(&at("a/bad.zip"), b"not a zip", None, true)
        .unwrap();
    dev.write(&at("a/note.txt"), b"text", None, true).unwrap();
    let name = format!("archives-{}.sqlite", std::process::id());
    let db = crate::platform::native(&at(&format!("a/{name}")));
    let index = |trial: bool| {
        let asked = Arc::new(Mutex::new(vec![]));
        let ask = answering(&[Some(name.as_str())], asked.clone());
        let r = run_example(dev.clone(), &at("a"), &[], "index cbz.lua", trial, ask);
        assert_eq!(r.error, None, "{:?}", r.output);
        let asked = asked.lock().unwrap().clone();
        assert!(
            asked[0].ends_with(&format!("[{}]", at("a/archives.sqlite"))),
            "{asked:?}"
        );
        r.output
    };

    // Tried: nothing made.
    let out = index(true);
    assert!(!db.exists());
    assert_eq!(
        out.last().unwrap(),
        &format!(
            "Would index 3 archives into {}: 3 added, 0 updated, 0 taken out, 0 unchanged.",
            at(&format!("a/{name}"))
        )
    );

    let out = index(false);
    assert!(
        out.last()
            .unwrap()
            .ends_with(": 3 added, 0 updated, 0 taken out, 0 unchanged, 1 couldn't be read."),
        "{out:?}"
    );
    let c = rusqlite::Connection::open(&db).unwrap();
    let row = |path: &str| -> (
        i64,
        i64,
        i64,
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
    ) {
        c.query_row(
            "SELECT files, pictures, unpacked, partial, title, author, info_from FROM archives \
             WHERE path = ?1",
            [at(path)],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .unwrap()
    };
    let (files, pictures, unpacked, partial, title, author, from) = row("a/one.cbz");
    assert_eq!((files, pictures, partial), (3, 2, 0));
    assert!(unpacked > 5);
    assert_eq!(title.as_deref(), Some("Night #2"));
    assert_eq!(author.as_deref(), Some("Kim"));
    assert_eq!(from.as_deref(), Some("ComicInfo.xml"));
    assert_eq!(row("a/sub/two.zip").4, None);
    let error: Option<String> = c
        .query_row(
            "SELECT error FROM archives WHERE path = ?1",
            [at("a/bad.zip")],
            |r| r.get(0),
        )
        .unwrap();
    assert!(error.is_some_and(|e| !e.is_empty()));
    let entries = |c: &rusqlite::Connection| -> Vec<String> {
        let mut s = c
            .prepare(
                "SELECT a.name || ':' || e.name FROM entries e JOIN archives a \
                 ON a.id = e.archive_id ORDER BY 1",
            )
            .unwrap();
        s.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(
        entries(&c),
        [
            "one.cbz:ComicInfo.xml",
            "one.cbz:pages/",
            "one.cbz:pages/001.jpg",
            "one.cbz:pages/002.png",
            "two.zip:notes.txt",
            "two.zip:pages/",
        ]
    );
    drop(c);

    // Run again: one changed (its size), one gone, one new; the rest left as they are.
    zip_of(
        "a/sub/two.zip",
        &[("notes.txt", "hello again"), ("more.txt", "x")],
    );
    std::fs::remove_file(crate::platform::native(&at("a/bad.zip"))).unwrap();
    zip_of("a/three.cbz", &[("p.webp", "z")]);
    let out = index(false);
    assert!(
        out.last()
            .unwrap()
            .ends_with(": 1 added, 1 updated, 1 taken out, 1 unchanged."),
        "{out:?}"
    );
    let c = rusqlite::Connection::open(&db).unwrap();
    assert_eq!(
        entries(&c),
        [
            "one.cbz:ComicInfo.xml",
            "one.cbz:pages/",
            "one.cbz:pages/001.jpg",
            "one.cbz:pages/002.png",
            "three.cbz:p.webp",
            "three.cbz:pages/",
            "two.zip:more.txt",
            "two.zip:notes.txt",
            "two.zip:pages/",
        ]
    );
    let archives: i64 = c
        .query_row("SELECT count(*) FROM archives", [], |r| r.get(0))
        .unwrap();
    assert_eq!(archives, 3);
    drop(c);
    drop_backups(&name);
}

#[test]
fn scripts_ask_and_confirm_and_wait_for_the_answer() {
    let (_s, dir) = scratch("ask");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let asked = Arc::new(Mutex::new(vec![]));
    let code = r#"
        print(ferry.ask("Name?", "x.txt"))
        print(ferry.confirm("Sure?"))
        print(ferry.confirm("Really?"))
        print(ferry.ask("Again?"))
    "#;
    let ask = answering(&[Some("y.txt"), Some("yes"), None], asked.clone());
    let r = run_with(dev, &dir, &[], "t", code, &NEVER, false, &|_| {}, ask);
    assert_eq!(r.error, None);
    assert_eq!(r.output, ["y.txt", "true", "false", "nil"]);
    assert_eq!(
        *asked.lock().unwrap(),
        [
            "ask: Name? [x.txt]",
            "confirm: Sure?",
            "confirm: Really?",
            "ask: Again? []"
        ]
    );
}

/// The names in the ZIP at `path`, sorted.
fn zip_names(path: &str) -> Vec<String> {
    let f = std::fs::File::open(crate::platform::native(path)).unwrap();
    let z = zip::ZipArchive::new(f).unwrap();
    let mut names: Vec<String> = z.file_names().map(|n| n.unwrap().to_string()).collect();
    names.sort();
    names
}

#[test]
fn the_zip_folders_script_packs_then_deletes_each_folder() {
    let (_s, dir) = scratch("zip-folders");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let at = |p: &str| device::join(&dir, p);
    dev.mkdir(&at("a")).unwrap();
    dev.mkdir(&at("a/sub")).unwrap();
    dev.mkdir(&at("a/empty")).unwrap();
    dev.write(&at("a/one.txt"), b"one one one", None, true)
        .unwrap();
    dev.write(&at("a/sub/two.jpg"), b"\xff\xd8 not really", None, true)
        .unwrap();
    dev.mkdir(&at("b")).unwrap();
    dev.write(&at("b/three.txt"), b"3", None, true).unwrap();
    // b.zip is taken: the script asks for another name.
    dev.write(&at("b.zip"), b"someone else's", None, true)
        .unwrap();
    dev.write(&at("loose.txt"), b"not a folder", None, true)
        .unwrap();
    let code = include_str!("../../../../scripts/lua/zip folders.lua");
    let items = [at("a"), at("b"), at("loose.txt")];

    // Tried: it asks the same, says what it would do, and changes nothing.
    let asked = Arc::new(Mutex::new(vec![]));
    let ask = answering(&[Some("yes"), Some("b packed")], asked.clone());
    let r = run_with(
        dev.clone(),
        &dir,
        &items,
        "t",
        code,
        &NEVER,
        true,
        &|_| {},
        ask,
    );
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output,
        [
            "Would pack a into a.zip",
            "Would delete a and everything in it",
            "Would pack b into b packed.zip",
            "Would delete b and everything in it",
            "Would pack 2 of 2, then delete them.",
        ]
    );
    assert!(dev.stat(&at("a")).unwrap().is_some());
    assert!(dev.stat(&at("a.zip")).unwrap().is_none());

    let asked = Arc::new(Mutex::new(vec![]));
    let ask = answering(&[Some("yes"), Some("b packed")], asked.clone());
    let r = run_with(
        dev.clone(),
        &dir,
        &items,
        "t",
        code,
        &NEVER,
        false,
        &|_| {},
        ask,
    );
    assert_eq!(r.error, None, "{:?}", r.output);
    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[0].starts_with("confirm: Delete 2 folders once packed?"));
    assert!(
        asked[1].starts_with("ask: b.zip is already there."),
        "{asked:?}"
    );
    assert!(asked[1].ends_with("[b (2).zip]"), "{asked:?}");
    assert_eq!(
        r.output.last().unwrap(),
        "Packed 2 of 2, deleted 2, kept 0."
    );
    assert_eq!(
        zip_names(&at("a.zip")),
        ["a/", "a/empty/", "a/one.txt", "a/sub/", "a/sub/two.jpg"]
    );
    assert_eq!(zip_names(&at("b packed.zip")), ["b/", "b/three.txt"]);
    // What's packed reads back as it was.
    let (one, _) = crate::preview::archive::unpack_part(
        dev.stat(&at("a.zip")).unwrap().unwrap().size,
        &mut |s, n| {
            dev.read_range(&at("a.zip"), s, n)
                .map_err(|e| e.to_string())
        },
        "a/one.txt",
        0,
        u64::MAX,
        READ_MAX,
    )
    .unwrap();
    assert_eq!(one, b"one one one");
    assert!(dev.stat(&at("a")).unwrap().is_none());
    assert!(dev.stat(&at("b")).unwrap().is_none());
    assert_eq!(dev.read(&at("b.zip")).unwrap().0, b"someone else's");
    assert!(dev.stat(&at("loose.txt")).unwrap().is_some());
}

#[test]
fn zip_folders_keeps_the_folders_when_told_no() {
    let (_s, dir) = scratch("zip-keep");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let at = |p: &str| device::join(&dir, p);
    dev.mkdir(&at("a")).unwrap();
    dev.write(&at("a/one.txt"), b"1", None, true).unwrap();
    let code = include_str!("../../../../scripts/lua/zip folders.lua");
    let ask = answering(&[None], Arc::new(Mutex::new(vec![])));
    let r = run_with(
        dev.clone(),
        &dir,
        &[at("a")],
        "t",
        code,
        &NEVER,
        false,
        &|_| {},
        ask,
    );
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(zip_names(&at("a.zip")), ["a/", "a/one.txt"]);
    assert!(dev.stat(&at("a/one.txt")).unwrap().is_some());
    assert_eq!(
        r.output.last().unwrap(),
        "Packed 1 of 1, deleted 0, kept 1."
    );
}

#[test]
fn zip_dates_are_the_files_own() {
    // 2024-02-29 13:45:30 UTC.
    let d = zip_time(1_709_214_330);
    assert_eq!(
        (
            d.year(),
            d.month(),
            d.day(),
            d.hour(),
            d.minute(),
            d.second()
        ),
        (2024, 2, 29, 13, 45, 30)
    );
    // Before 1980 a ZIP can't say: its first day instead.
    assert_eq!(zip_time(0).year(), 1980);
}

#[test]
fn scripts_read_a_database_and_cannot_change_it() {
    use crate::db::testdb;
    let t = testdb::sample();
    let before = std::fs::read(&t.path).unwrap();
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let path = crate::platform::app_path(&t.path);
    let dir = device::dirname(&path);
    let code = r#"
        local db = ferry.db(ferry.items[1])
        for _, e in ipairs(db:tables()) do print(e.kind, e.name) end
        local rows = db:query("SELECT id, title, score, body, data FROM notes ORDER BY id")
        print(#rows, math.type(rows[1].id), rows[7].title == ferry.null, rows[4].score)
        print(#rows[1].body, #rows[2].data, rows[2].data:byte(2))
        print(#db:query("SELECT * FROM notes WHERE id < 0"))
        print(pcall(db.query, db, "DELETE FROM notes"))
        print(pcall(ferry.db, ferry.dir))
    "#;
    let r = run(dev, &dir, std::slice::from_ref(&path), "t", code, &NEVER);
    assert_eq!(r.error, None, "{:?}", r.output);
    let out: Vec<&str> = r.output.iter().map(String::as_str).collect();
    assert!(out.contains(&"table\tnotes"), "{out:?}");
    assert!(out.contains(&"view\ttitled"), "{out:?}");
    let n = testdb::NOTES;
    assert!(
        out.contains(&format!("{n}\tinteger\ttrue\t2").as_str()),
        "{out:?}"
    );
    let long = testdb::long_text().len();
    assert!(
        out.contains(&format!("{long}\t6000\t1").as_str()),
        "{out:?}"
    );
    assert!(out.contains(&"0"), "{out:?}");
    assert!(out.contains(&"false\tThis database is open read-only, so it can't be changed here."));
    assert!(
        out.last()
            .unwrap()
            .ends_with("is a folder, not a database."),
        "{out:?}"
    );
    assert_eq!(r.changed, 0);
    assert_eq!(std::fs::read(&t.path).unwrap(), before);
}

#[test]
fn stop_ends_a_query_that_is_running() {
    static STOP_DB: AtomicBool = AtomicBool::new(false);
    let t = crate::db::testdb::sample();
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let path = crate::platform::app_path(&t.path);
    let code = r#"
        ferry.db(ferry.items[1]):query(
          "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c")
    "#;
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(300));
        STOP_DB.store(true, Ordering::SeqCst);
    });
    let started = std::time::Instant::now();
    let r = run(
        dev,
        &device::dirname(&path),
        std::slice::from_ref(&path),
        "t",
        code,
        &STOP_DB,
    );
    assert!(r.error.is_some());
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

/// The computer's files as a phone would be: changed only through `Device::write`, so a database
/// is a copy that goes back.
struct Phone;

impl crate::device::Transport for Phone {
    fn kind(&self) -> &'static str {
        "test-phone"
    }
    fn label(&self) -> String {
        "Test phone".into()
    }
    fn default_dir(&self) -> String {
        "/".into()
    }
    fn quick_dirs(&self) -> Vec<(String, String)> {
        vec![]
    }
    fn listdir(&self, path: &str) -> crate::device::Result<Vec<Entry>> {
        crate::local::Local.listdir(path)
    }
    fn stat(&self, path: &str) -> crate::device::Result<Option<Entry>> {
        crate::local::Local.stat(path)
    }
    fn read(&self, path: &str) -> crate::device::Result<(Vec<u8>, String)> {
        crate::local::Local.read(path)
    }
    fn read_range(&self, path: &str, start: u64, len: u64) -> crate::device::Result<Vec<u8>> {
        crate::local::Local.read_range(path, start, len)
    }
    fn version(&self, path: &str) -> crate::device::Result<Option<String>> {
        crate::local::Local.version(path)
    }
    fn replace(&self, path: &str, data: &[u8], exists: bool) -> crate::device::Result<String> {
        crate::local::Local.replace(path, data, exists)
    }
    fn delete(&self, path: &str, is_dir: bool) -> crate::device::Result<()> {
        crate::local::Local.delete(path, is_dir)
    }
    fn make_dir(&self, path: &str) -> crate::device::Result<()> {
        crate::local::Local.make_dir(path)
    }
    fn rename(&self, path: &str, new_name: &str) -> crate::device::Result<()> {
        crate::local::Local.rename(path, new_name)
    }
}

/// The sample database copied to `dir` under a name of its own, so its backups can be found
/// and taken away afterwards.
fn scratch_db(dir: &str, name: &str) -> (String, std::path::PathBuf) {
    let t = crate::db::testdb::sample();
    let path = device::join(dir, &format!("{name}-{}.db", std::process::id()));
    let native = crate::platform::native(&path);
    std::fs::copy(&t.path, &native).unwrap();
    (path, native)
}

/// Removes the backups made of `path` (by its name), and says how many there were.
fn drop_backups(path: &str) -> usize {
    let name = device::basename(path).to_string();
    let Ok(all) = std::fs::read_dir(crate::device::backup_dir()) else {
        return 0;
    };
    let mine: Vec<_> = all
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(&name))
        .collect();
    for e in &mine {
        let _ = std::fs::remove_file(e.path());
    }
    mine.len()
}

fn count(file: &std::path::Path, sql: &str) -> i64 {
    rusqlite::Connection::open(file)
        .unwrap()
        .query_row(sql, [], |r| r.get(0))
        .unwrap()
}

#[test]
fn scripts_change_a_database_on_the_computer_with_a_backup() {
    let (_s, dir) = scratch("db-write");
    let (path, native) = scratch_db(&dir, "ferry-script-db");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = r#"
        local ro = ferry.db(ferry.items[1])
        print(pcall(ro.exec, ro, "UPDATE notes SET score = 0"))
        local db = ferry.db(ferry.items[1], {write = true})
        print(db:exec("UPDATE notes SET score = 1 WHERE id <= 10"))
        print(db:exec("INSERT INTO notes (id, title) VALUES (5000, " .. db:quote("it's") .. ")"))
        print(db:query("SELECT title FROM notes WHERE id = 5000")[1].title)
        print(db:quote(nil), db:quote(ferry.null), db:quote(2.5), db:quote("\255"))
        print(pcall(db.exec, db, "DELETE FROM notes"))
        print(db:exec("DELETE FROM tags"))
    "#;
    let asked = Arc::new(Mutex::new(vec![]));
    let r = run_with(
        dev,
        &dir,
        std::slice::from_ref(&path),
        "t",
        code,
        &NEVER,
        false,
        &|_| {},
        answering(&[None, Some("")], asked.clone()),
    );
    let backups = drop_backups(&path);
    assert_eq!(r.error, None, "{:?}", r.output);
    let out: Vec<&str> = r.output.iter().map(String::as_str).collect();
    assert!(
        out[0].starts_with("false\tOpen the database with"),
        "{out:?}"
    );
    assert_eq!(&out[1..4], ["10", "1", "it's"], "{out:?}");
    assert_eq!(out[4], "NULL\tNULL\t2.5\tX'FF'");
    assert!(
        out[5].starts_with("false\tNot run, as you said:"),
        "{out:?}"
    );
    assert_eq!(out[6], crate::db::testdb::TAGS.to_string());
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[0].contains("backed up first"), "{asked:?}");
    assert_eq!(r.changed, 1);
    assert_eq!(backups, 1, "one backup, before the first change");
    assert_eq!(
        count(&native, "SELECT count(*) FROM notes WHERE score = 1"),
        10
    );
    assert_eq!(count(&native, "SELECT count(*) FROM tags"), 0);
    assert_eq!(
        count(&native, "SELECT count(*) FROM notes"),
        crate::db::testdb::NOTES + 1
    );
}

#[test]
fn a_trial_says_what_it_would_run_and_changes_no_database() {
    let (_s, dir) = scratch("db-trial");
    let (path, native) = scratch_db(&dir, "ferry-script-db-trial");
    let before = std::fs::read(&native).unwrap();
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = r#"
        local db = ferry.db(ferry.items[1], {write = true})
        print(db:exec("DELETE   FROM notes\n WHERE id > 3"))
        print(#db:query("SELECT * FROM notes"))
    "#;
    let r = run_with(
        dev,
        &dir,
        std::slice::from_ref(&path),
        "t",
        code,
        &NEVER,
        true,
        &|_| {},
        quiet(),
    );
    assert_eq!(drop_backups(&path), 0);
    assert_eq!(r.error, None, "{:?}", r.output);
    let name = device::basename(&path);
    assert_eq!(
        r.output,
        [
            format!("Would change {name}: DELETE FROM notes WHERE id > 3"),
            "0".into(),
            crate::db::testdb::NOTES.to_string()
        ]
    );
    assert_eq!(std::fs::read(&native).unwrap(), before);
}

#[test]
fn a_database_on_a_phone_is_changed_as_a_copy_that_goes_back() {
    let (_s, dir) = scratch("db-phone");
    let (path, native) = scratch_db(&dir, "ferry-script-db-phone");
    let dev = Arc::new(Device::new(Box::new(Phone)));
    let code = r#"
        local db = ferry.db(ferry.items[1], {write = true})
        db:exec("UPDATE notes SET title = 'changed' WHERE id = 1")
        print(db:query("SELECT title FROM notes WHERE id = 1")[1].title)
    "#;
    let r = run(
        dev.clone(),
        &dir,
        std::slice::from_ref(&path),
        "t",
        code,
        &NEVER,
    );
    let backups = drop_backups(&path);
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(r.output, ["changed"]);
    let title: String = rusqlite::Connection::open(&native)
        .unwrap()
        .query_row("SELECT title FROM notes WHERE id = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(title, "changed");
    assert_eq!(r.changed, 1);
    assert_eq!(backups, 1, "the file there is backed up as it's replaced");

    // Changed there while the script ran: the copy doesn't go back, and the script says so.
    let code = r#"
        local db = ferry.db(ferry.items[1], {write = true})
        db:exec("UPDATE notes SET title = 'mine' WHERE id = 1")
        ferry.write(ferry.items[1], "not a database any more")
    "#;
    let r = run(dev, &dir, std::slice::from_ref(&path), "t", code, &NEVER);
    drop_backups(&path);
    let e = r.error.unwrap_or_default();
    assert!(e.contains("weren't written back"), "{e}");
    assert_eq!(std::fs::read(&native).unwrap(), b"not a database any more");
}

/// The sample book in `dir`, under a name of its own so its backups can be found.
fn scratch_book(dir: &str, name: &str) -> String {
    let path = device::join(dir, &format!("{name}-{}.epub", std::process::id()));
    std::fs::write(
        crate::platform::native(&path),
        crate::books::epub::sample::sample_bytes(),
    )
    .unwrap();
    path
}

#[test]
fn scripts_edit_a_book_and_save_it_with_a_backup() {
    let (_s, dir) = scratch("epub");
    let path = scratch_book(&dir, "ferry-script-epub");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = r#"
        local book = ferry.epub(ferry.items[1])
        print(book:meta().title, #book:meta().creators, book:cover())
        book:set_meta{title = "New", creators = {"Cat"}}
        for i, c in ipairs(book:chapters()) do print(i, c.title, c.depth, book:text(c)) end
        local hits, total = book:find("cat", {word = true})
        print(#hits, total, hits[1].title, hits[1].matches[1])
        print(book:replace("cat", "dog", {chapter = 2, word = true}))
        print(book:replace("(h)at", "${1}ood", {regex = true}))
        local at = book:add_chapter("Three", {after = 1, html = "<p>Body &amp; all</p>"})
        print(at, book:text(at))
        book:rename_chapter(at, "Third")
        book:move_chapter(at, 3)
        for i, c in ipairs(book:chapters()) do print(i, c.title, (book:text(c):gsub("\n", "/"))) end
        print(book:fill_toc(), book:fill_toc())
        book:add_bookmark(1, "Start")
        book:indent_entry(2)
        for _, e in ipairs(book:toc()) do print(e.depth, e.title) end
        print(book:save(), book:save())
        book:remove_chapter(at)
        book:save_as(ferry.join(ferry.dir, "copy.epub"))
        print(#ferry.epub(ferry.join(ferry.dir, "copy.epub")):chapters(), #book:check())
    "#;
    let r = run(
        dev.clone(),
        &dir,
        std::slice::from_ref(&path),
        "t",
        code,
        &NEVER,
    );
    let backups = drop_backups(&path);
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(
        r.output,
        [
            "Old & Tired\t2\tnil",
            "1\tChapter One\t1\tThe cat & the hat.",
            "2\tTwo\t1\tConcatenate the cat.",
            "2\t2\tChapter One\tThe cat & the hat.",
            "1",
            "1",
            "OEBPS/text/chapter-1.xhtml\tThree\nBody & all",
            "1\tChapter One\tThe cat & the hood.",
            "2\tTwo\tConcatenate the dog.",
            "3\tThird\tThird/Body & all",
            "0\t0",
            "1\tStart",
            "2\tChapter One",
            "1\tTwo",
            "1\tThird",
            "true\tfalse",
            // The contents page is among the chapters now.
            "3\t2",
        ]
    );
    assert_eq!(r.changed, 2);
    assert_eq!(backups, 1);
    let (data, _) = dev.read(&path).unwrap();
    let b = crate::books::epub::Book::open(&data, String::new(), String::new()).unwrap();
    let m = b.meta().unwrap();
    assert_eq!((m.title.as_str(), m.creators), ("New", vec!["Cat".into()]));
    assert_eq!(m.language, "en");
}

#[test]
fn a_book_not_saved_or_only_tried_stays_as_it_was() {
    let (_s, dir) = scratch("epub-trial");
    let path = scratch_book(&dir, "ferry-script-epub-trial");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let before = dev.read(&path).unwrap().0;
    let items = std::slice::from_ref(&path);
    let name = device::basename(&path);
    let edit = "local b = ferry.epub(ferry.items[1])\nb:replace('cat', 'dog')\n";
    let r = run(dev.clone(), &dir, items, "t", edit, &NEVER);
    assert_eq!(r.error, None);
    assert_eq!(
        r.output,
        [format!(
            "{name} was changed but not saved: book:save() writes it."
        )]
    );
    let r = run_with(
        dev.clone(),
        &dir,
        items,
        "t",
        &format!("{edit}b:save()"),
        &NEVER,
        true,
        &|_| {},
        quiet(),
    );
    assert_eq!(r.error, None);
    assert_eq!(r.output, [format!("Would replace {name}")]);
    assert_eq!(dev.read(&path).unwrap().0, before);
    // Mistakes are said, and change nothing.
    for (code, says) in [
        ("b:replace('a', 'b', {regexp = true})", "no option “regexp”"),
        ("b:text(9)", "no chapter 9: the book has 2"),
        ("b.chapters()", "with a colon"),
        ("b:set_source(1, '<p>')", "ch 1.xhtml"),
        ("b:add_chapter('X', {html = '<p>'})", ""),
        ("b:replace(' ', 'x')", "Say what to find"),
        ("b:rename_entry(7, 'x')", "no contents entry 7"),
    ] {
        let code = format!("local b = ferry.epub(ferry.items[1])\n{code}");
        let r = run(dev.clone(), &dir, items, "t", &code, &NEVER);
        let e = r.error.unwrap_or_default();
        assert!(
            e.starts_with("t.lua:2: ") && e.contains(says),
            "{code}: {e}"
        );
        assert_eq!(r.output, [""; 0], "{code}");
    }
    // Changed by something else meanwhile: not written over.
    let code = format!("{edit}ferry.write(ferry.items[1], 'other')\nb:save()");
    let r = run(dev.clone(), &dir, items, "t", &code, &NEVER);
    drop_backups(&path);
    assert!(r.error.is_some());
    assert_eq!(dev.read(&path).unwrap().0, b"other");
}

#[test]
fn the_example_replaces_in_the_books_agreed_to() {
    let (_s, dir) = scratch("epub-example");
    let path = scratch_book(&dir, "ferry-script-epub-example");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let asked = Arc::new(Mutex::new(vec![]));
    let r = run_with(
        dev.clone(),
        &dir,
        &[],
        "t",
        include_str!("../../../../scripts/lua/replace in books.lua"),
        &NEVER,
        false,
        &|_| {},
        answering(&[Some("cat"), Some("dog"), Some("")], asked.clone()),
    );
    drop_backups(&path);
    let name = device::basename(&path);
    assert_eq!(r.error, None, "{:?}", r.output);
    assert_eq!(r.output.last(), Some(&format!("{name}: replaced 2")));
    assert_eq!(asked.lock().unwrap().len(), 3);
    let b =
        crate::books::epub::Book::open(&dev.read(&path).unwrap().0, String::new(), String::new())
            .unwrap();
    assert_eq!(
        b.plain_text("OEBPS/text/ch2.xhtml").unwrap(),
        "Concatenate the dog."
    );
}

#[test]
fn the_guides_book_examples_run() {
    let (_s, dir) = scratch("epub-guide");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let examples: Vec<&str> = GUIDE
        .split("```lua\n")
        .skip(1)
        .filter_map(|b| b.split("```").next())
        .filter(|b| b.contains("ferry.epub("))
        .collect();
    assert_eq!(examples.len(), 2);
    for (code, out) in examples.into_iter().zip([1, 0]) {
        let path = scratch_book(&dir, "ferry-script-epub-guide");
        let r = run(
            dev.clone(),
            &dir,
            std::slice::from_ref(&path),
            "t",
            code,
            &NEVER,
        );
        drop_backups(&path);
        assert_eq!((r.error, r.output.len()), (None, out), "{code}");
    }
    let named = device::join(&dir, "Ann - Old & Tired.epub");
    assert!(dev.stat(&named).unwrap().is_some());
}

/// A script run on a search's results.
fn run_on_results(
    dev: Arc<Device>,
    dir: &str,
    items: &[&str],
    searched: Option<Searched>,
    code: &str,
) -> ScriptReport {
    let on = On {
        dev,
        dir: dir.into(),
        items: items.iter().map(|s| s.to_string()).collect(),
        searched,
    };
    super::run(&on, "t", code, None, &NEVER, false, &|_| {}, quiet())
}

#[test]
fn scripts_know_the_search_they_run_on_and_not_the_folder_behind_it() {
    let (_s, dir) = scratch("searched");
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = r#"
        print(#ferry.items, ferry.searched.text, ferry.searched.dir, ferry.searched.complete)
        print(pcall(function() return ferry.dir end))
        ferry.mkdir(ferry.join(ferry.dir, "x"))
    "#;
    let everywhere = Searched {
        text: "ext:pdf".into(),
        dir: None,
        complete: false,
    };
    let r = run_on_results(
        dev.clone(),
        &dir,
        &["/a.pdf", "/b.pdf"],
        Some(everywhere),
        code,
    );
    assert_eq!(r.output[0], "2\text:pdf\tnil\tfalse");
    assert!(
        r.output[1].starts_with("false\t") && r.output[1].contains("There's no ferry.dir here"),
        "{}",
        r.output[1]
    );
    assert!(
        r.error
            .as_deref()
            .is_some_and(|e| e.starts_with("t.lua:4: There's no ferry.dir here")),
        "{:?}",
        r.error
    );
    assert_eq!(r.changed, 0);
    // A folder that was searched is one the user sees.
    let here = Searched {
        text: "a".into(),
        dir: Some(dir.clone()),
        complete: true,
    };
    let code = "print(ferry.dir == ferry.searched.dir)";
    let r = run_on_results(dev.clone(), &dir, &["/a"], Some(here), code);
    assert_eq!((r.output, r.error), (vec!["true".to_string()], None));
    // No search: nothing says there was.
    let r = run_on_results(dev, &dir, &[], None, "print(ferry.searched, ferry.dir)");
    assert_eq!(r.output, [format!("nil\t{dir}")]);
}

#[test]
fn scripts_find_by_name_kind_size_and_date_in_the_folders_inside() {
    let (_s, dir) = scratch("find");
    let root = crate::platform::native(&dir);
    std::fs::create_dir_all(root.join("sub/deep")).unwrap();
    std::fs::create_dir_all(root.join(".secret")).unwrap();
    for (name, size) in [
        ("one.jpg", 10),
        ("sub/Two.JPG", 2000),
        ("sub/notes.txt", 5),
        ("sub/deep/three.png", 30),
        (".secret/four.jpg", 1),
    ] {
        std::fs::write(root.join(name), vec![0; size]).unwrap();
    }
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
    std::fs::File::options()
        .write(true)
        .open(root.join("sub/notes.txt"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    // A link back up: gone into, the walk would find everything again and again.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&root, root.join("sub/loop")).unwrap();
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = r#"
        local function show(...)
          local found, all = ferry.find(ferry.dir, ...)
          local names = {}
          for _, e in ipairs(found) do names[#names + 1] = e.name end
          print(table.concat(names, " ") .. " " .. tostring(all))
        end
        show("*.jpg")
        show("T")
        show(nil, {kind = "picture"})
        show(nil, {kind = "folder", depth = 1})
        show("^t", {regex = true, case = true})
        show(nil, {ext = {"jpg", ".TXT"}, max_size = 10})
        show(nil, {kind = "file", min_size = 1000})
        show(nil, {older = 30})
        show(nil, {kind = "file", newer = 1, hidden = true, ext = "jpg"})
        show(nil, {kind = "picture", max = 2})
        show(nil, {kind = "picture", max = 3})
        show(nil, {kind = "picture", depth = 1})
        show("none")
    "#;
    let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
    assert_eq!(r.error, None);
    assert_eq!(
        r.output,
        [
            "one.jpg Two.JPG true",
            "notes.txt Two.JPG three.png true",
            "one.jpg Two.JPG three.png true",
            "sub true",
            "three.png true",
            "one.jpg notes.txt true",
            "Two.JPG true",
            "notes.txt true",
            "one.jpg four.jpg Two.JPG true",
            "one.jpg Two.JPG false",
            "one.jpg Two.JPG three.png true",
            "one.jpg true",
            " true",
        ]
    );
    for (code, says) in [
        ("ferry.find(ferry.dir, 'a', {kinds = 'file'})", "kinds"),
        ("ferry.find(ferry.dir, 'a', {kind = 'photo'})", "picture"),
        ("ferry.find(ferry.dir, '(', {regex = true})", "pattern"),
        ("ferry.find(ferry.dir, nil, {newer = 'x'})", "newer"),
        ("ferry.find(ferry.join(ferry.dir, 'gone'))", "No such"),
        ("ferry.find(ferry.join(ferry.dir, 'one.jpg'))", "a folder"),
        ("ferry.search('  ')", "something to search for"),
    ] {
        let e = run(dev.clone(), &dir, &[], "t", code, &NEVER).error;
        assert!(
            e.as_deref()
                .is_some_and(|e| e.starts_with("t.lua:1: ") && e.contains(says)),
            "{code}: {e:?}"
        );
    }
}

#[test]
fn a_phone_has_no_index_to_search() {
    let (_s, dir) = scratch("noindex");
    let dev = Arc::new(Device::new(Box::new(Phone)));
    let r = run(dev, &dir, &[], "t", "ferry.search('a')", &NEVER);
    // Never the computer's files, which the script couldn't reach from there.
    assert!(
        r.error
            .as_deref()
            .is_some_and(|e| e.contains("Test phone has no index") && e.contains("ferry.find")),
        "{:?}",
        r.error
    );
}

/// The files of a server with an index: it answers a search itself, all of it or only a part.
struct Indexed(bool);

impl crate::device::Transport for Indexed {
    fn kind(&self) -> &'static str {
        "test-index"
    }
    fn label(&self) -> String {
        "Indexed".into()
    }
    fn default_dir(&self) -> String {
        "/".into()
    }
    fn quick_dirs(&self) -> Vec<(String, String)> {
        vec![]
    }
    fn listdir(&self, path: &str) -> crate::device::Result<Vec<Entry>> {
        crate::local::Local.listdir(path)
    }
    fn stat(&self, path: &str) -> crate::device::Result<Option<Entry>> {
        crate::local::Local.stat(path)
    }
    fn read(&self, path: &str) -> crate::device::Result<(Vec<u8>, String)> {
        crate::local::Local.read(path)
    }
    fn read_range(&self, path: &str, start: u64, len: u64) -> crate::device::Result<Vec<u8>> {
        crate::local::Local.read_range(path, start, len)
    }
    fn version(&self, path: &str) -> crate::device::Result<Option<String>> {
        crate::local::Local.version(path)
    }
    fn replace(&self, _: &str, _: &[u8], _: bool) -> crate::device::Result<String> {
        unreachable!()
    }
    fn delete(&self, _: &str, _: bool) -> crate::device::Result<()> {
        unreachable!()
    }
    fn make_dir(&self, _: &str) -> crate::device::Result<()> {
        unreachable!()
    }
    fn rename(&self, _: &str, _: &str) -> crate::device::Result<()> {
        unreachable!()
    }
    fn search(
        &self,
        dir: &str,
        text: &str,
        _: bool,
        _: bool,
        typed: bool,
        _: usize,
    ) -> Option<crate::device::Result<(Vec<Entry>, bool)>> {
        let hit = |path: String| Entry {
            name: device::basename(&path).to_string(),
            path,
            ..Default::default()
        };
        let dir = dir.trim_end_matches('/');
        Some(Ok((
            vec![
                hit(format!("{dir}/indexed-{text}.txt")),
                hit(format!("{dir}/.git/{text}.txt")),
                hit(format!("{dir}/typed-{typed}.md")),
            ],
            self.0,
        )))
    }
}

#[test]
fn an_index_answers_unless_it_gives_only_a_part() {
    let (_s, dir) = scratch("index");
    std::fs::write(crate::platform::native(&dir).join("walked-a.txt"), "x").unwrap();
    let code = r#"
        local found, all = ferry.find(ferry.dir, "a", {ext = "txt"})
        print(#found, found[1].name, all)
        found, all = ferry.search("size:>1")
        print(#found, found[3].name, all)
    "#;
    let dev = |all| Arc::new(Device::new(Box::new(Indexed(all))));
    let r = run(dev(true), &dir, &[], "t", code, &NEVER);
    assert_eq!(
        (r.output.as_slice(), r.error),
        (
            &[
                "1\tindexed-a.txt\ttrue".to_string(),
                "3\ttyped-true.md\ttrue".into()
            ][..],
            None
        )
    );
    let r = run(dev(false), &dir, &[], "t", code, &NEVER);
    assert_eq!(r.output[0], "1\twalked-a.txt\ttrue");
    assert!(r.output[1].ends_with("false"));
}

#[test]
fn a_script_shows_lists_of_whats_there() {
    let (_s, dir) = scratch("show");
    let root = crate::platform::native(&dir);
    std::fs::write(root.join("a.txt"), "aa").unwrap();
    std::fs::write(root.join("b.txt"), "b").unwrap();
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = r#"
        local a, b = ferry.join(ferry.dir, "a.txt"), ferry.join(ferry.dir, "b.txt")
        print(ferry.show({a, ferry.stat(b), a, ferry.join(ferry.dir, "gone")}, "Two\nfiles"))
        print(ferry.show({}))
        error("after")
    "#;
    let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
    assert_eq!(r.output, ["2", "0"]);
    // Shown though it stopped, and nothing counts as changed.
    assert!(r.error.is_some());
    assert_eq!(r.changed, 0);
    let names: Vec<_> = r.shows[0].entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        (r.shows[0].title.as_str(), names),
        ("Two files", vec!["a.txt", "b.txt"])
    );
    assert_eq!(
        (r.shows[1].title.as_str(), r.shows[1].entries.len()),
        ("Found by a script", 0)
    );
    for code in [
        "ferry.show({1.5})",
        "ferry.show({{name = 'a'}})",
        "for i = 1, 11 do ferry.show({}) end",
    ] {
        let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
        assert!(
            r.error
                .as_deref()
                .is_some_and(|e| e.starts_with("t.lua:1: ")),
            "{code}: {:?}",
            r.error
        );
    }
}

#[test]
fn the_duplicate_names_script_shows_a_folders_or_a_searchs() {
    let (_s, dir) = scratch("same-names");
    let root = crate::platform::native(&dir);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    for f in ["a.txt", "b.txt", "sub/A.txt", "sub/c.txt"] {
        std::fs::write(root.join(f), "x").unwrap();
    }
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let code = include_str!("../../../../scripts/lua/list duplicate names.lua");
    let shown = |r: &ScriptReport| -> Vec<String> {
        assert_eq!(r.error, None);
        let of = r.shows.iter().flat_map(|s| &s.entries);
        of.map(|e| e.name.clone()).collect()
    };
    let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
    assert_eq!(shown(&r), ["a.txt", "A.txt"]);
    let everywhere = Searched {
        text: "txt".into(),
        dir: None,
        complete: false,
    };
    let (a, b) = (format!("{dir}/a.txt"), format!("{dir}/b.txt"));
    let r = run_on_results(dev, &dir, &[&a, &b], Some(everywhere), code);
    assert!(shown(&r).is_empty());
    assert_eq!(r.output.len(), 2);
}

/// The examples under "Searching" in the guide run as written.
#[test]
fn the_guides_search_examples_run() {
    let (_s, dir) = scratch("guide-search");
    let root = crate::platform::native(&dir);
    std::fs::write(root.join("x.part"), "x").unwrap();
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let section = GUIDE
        .split("\n### ")
        .find(|s| s.starts_with("Searching"))
        .unwrap();
    let examples: Vec<&str> = section
        .split("```lua\n")
        .skip(1)
        .map(|s| s.split("```").next().unwrap())
        .collect();
    assert_eq!(examples.len(), 2);
    for code in examples {
        let r = run(dev.clone(), &dir, &[], "t", code, &NEVER);
        assert_eq!(r.error, None, "{code}");
    }
}

/// Scripts in folders inside the scripts folder are listed with the folders they're in; a
/// `lib` folder's and hidden ones aren't.
#[test]
fn scripts_in_folders_are_listed_with_their_folders() {
    let (_s, dir) = scratch("folders");
    let root = crate::platform::native(&dir);
    let put = |rel: &str, text: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    put("b.lua", "-- B");
    put("A.lua", "-- A");
    put("comics/convert.lua", "-- Converts");
    put("comics/old/fix.lua", "");
    put("comics/lib/pages.lua", "return {}");
    put("lib/util.lua", "return {}");
    put(".git/hook.lua", "");
    put("notes.txt", "");
    let got = list(&[], Some(&dir)).unwrap();
    let seen: Vec<_> = got
        .iter()
        .map(|s| format!("{}|{}|{}", s.folder, s.name, s.about))
        .collect();
    assert_eq!(
        seen,
        ["|A|A", "|b|B", "comics|convert|Converts", "comics/old|fix|"]
    );
    assert!(got.iter().all(|s| s.root == dir), "{got:?}");
    assert_eq!(got[3].path, format!("{dir}/comics/old/fix.lua"));
}

/// `require` runs a module once, found beside the script, in a folder above it up to the
/// scripts folder, or in a `lib` folder of one of them; and says plainly when it can't.
#[test]
fn scripts_require_modules_from_their_scripts_folder() {
    let (_s, dir) = scratch("require");
    let root = crate::platform::native(&dir).join("scripts");
    let put = |rel: &str, text: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    put(
        "lib/util.lua",
        "print('util loads', ...)\nreturn { twice = function(x) return x * 2 end }",
    );
    put("comics/near.lua", "return 'near'");
    put("lib/comics/pages/init.lua", "return 'pages'");
    put("lib/broken.lua", "local x = 1\nerror('broken here')");
    put("lib/a.lua", "return require('b')");
    // A tail call: the error still names b.lua's line.
    put("lib/b.lua", "return require('a')");
    put("lib/none.lua", "local x = 1");
    // Above the scripts folder: never looked in.
    put("../outside.lua", "return 'outside'");
    let script = root.join("comics/run.lua");
    let code = r#"
        local u = require("util")
        print(u.twice(21), require("util") == u)
        print(require("near"), require("comics.pages"), require("none"))
        print(pcall(require, "outside"))
        print(pcall(require, "../x"))
        print(pcall(require, "broken"))
        print(pcall(require, "a"))
        local function tail() return require("gone") end
        print(pcall(tail))
        require("missing")
    "#;
    let on = On {
        dev: Arc::new(Device::new(Box::new(crate::local::Local))),
        dir: dir.clone(),
        items: vec![],
        searched: None,
    };
    let m = modules::Modules::of(&script, Some(&root));
    let r = super::run(&on, "run", code, m, &NEVER, false, &|_| {}, quiet());
    let util = crate::platform::app_path(&root.join("lib/util.lua"));
    assert_eq!(
        r.output,
        [
            format!("util loads\tutil\t{util}"),
            "42\ttrue".into(),
            "near\tpages\ttrue".into(),
            "false\tThere's no module outside: put outside.lua beside the script, in a folder above it in the scripts folder, or in a lib folder of one of them.".into(),
            "false\t“../x” isn't a module's name: give one like \"util\" (util.lua) or \"comics.pages\" (comics/pages.lua).".into(),
            "false\tlib/broken.lua:2: broken here".into(),
            "false\tlib/b.lua:1: a is required again while it loads: two modules require each other".into(),
            "false\trun.lua:9: There's no module gone: put gone.lua beside the script, in a folder above it in the scripts folder, or in a lib folder of one of them.".into(),
        ]
    );
    assert_eq!(
        r.error.as_deref(),
        Some(
            "run.lua:11: There's no module missing: put missing.lua beside the script, in a folder above it in the scripts folder, or in a lib folder of one of them."
        )
    );
}
