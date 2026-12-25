//! Writes down what PDFium gives for every PDF in a folder, to compare one PDFium, or one
//! version of its bindings, with another:
//!
//! ```sh
//! cargo run --release -p ferry-core --example pdf_dump -- PDFS OUT [--pixels]
//! ```
//!
//! For each `PDFS/a.pdf`, `OUT/a.pdf.txt` has its pages' sizes, outline, info, text, letters'
//! boxes, links, and each page drawn as its size and a checksum, so `diff -r` of two `OUT`
//! folders (without `times.tsv`) shows what changed. `--pixels` keeps the pages drawn too.
//! `OUT/times.tsv` has what each step took. The PDFs are only read.

use ferry_core::preview::pdf::{self, pdfium};
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pixels = args.iter().any(|a| a == "--pixels");
    let dirs: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let [from, out] = dirs[..] else {
        eprintln!("pdf_dump PDFS OUT [--pixels]");
        std::process::exit(2);
    };
    if pdfium::pdfium().is_none() {
        eprintln!("{}", pdfium::NO_PDFIUM);
        std::process::exit(1);
    }
    std::fs::create_dir_all(out).expect("the output folder");
    let mut files: Vec<_> = std::fs::read_dir(from)
        .expect("the folder of PDFs")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        .collect();
    files.sort();
    let mut times = String::from("file\topen\tinfo\ttext\tlayer\tdraw\ttile\n");
    for f in &files {
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        let (text, took) = dump(f, &Path::new(out).join(&*name), pixels);
        std::fs::write(Path::new(out).join(format!("{name}.txt")), text).expect("the results");
        let _ = write!(times, "{name}");
        for t in took {
            let _ = write!(times, "\t{:.2}", t * 1000.0);
        }
        times.push('\n');
    }
    std::fs::write(Path::new(out).join("times.tsv"), times).expect("the times");
    println!("{} PDFs", files.len());
}

/// FNV-1a: enough to tell two pictures apart, and the same on every computer.
fn sum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
    })
}

fn dump(f: &Path, out: &Path, pixels: bool) -> (String, [f64; 6]) {
    let mut s = String::new();
    let mut took = [0.0; 6];
    let dev = ferry_core::device::Device::new(Box::new(ferry_core::local::Local));
    let path = ferry_core::platform::app_path(f);
    let key = pdfium::Key {
        src: "dump".into(),
        path: path.clone(),
        size: 0,
        mtime: 0,
        inner: None,
    };
    let mut timed = |k: usize, at: Instant| took[k] += at.elapsed().as_secs_f64();
    let at = Instant::now();
    let doc = pdfium::doc(key, None, || pdfium::reader_of(&dev, &path));
    timed(0, at);
    let doc = match doc {
        Ok(d) => d,
        Err(e) => {
            let _ = writeln!(s, "doesn't open: {e}");
            return (s, took);
        }
    };
    let at = Instant::now();
    let sizes = pdfium::sizes(&doc);
    let _ = writeln!(s, "sizes {sizes:?}");
    let _ = writeln!(s, "{:#?}", pdf::info(&doc));
    let _ = writeln!(s, "{:#?}", pdf::outline(&doc));
    timed(1, at);
    // One past the end too, for what it says.
    for n in 0..=sizes.len() {
        let _ = writeln!(s, "== page {}", n + 1);
        let at = Instant::now();
        match pdfium::text_of(&doc, n) {
            Ok(t) => {
                let _ = writeln!(s, "text {:?}", t.text);
                for (i, c) in t.text.char_indices() {
                    let _ = writeln!(s, "{c:?} {:?}", t.boxes((i, i + c.len_utf8())));
                }
            }
            Err(e) => {
                let _ = writeln!(s, "no text: {e}");
            }
        }
        timed(2, at);
        let at = Instant::now();
        let _ = writeln!(s, "{:?}", pdfium::layer_of(&doc, n));
        let _ = writeln!(s, "links {:?}", pdf::links(&doc, n + 1));
        timed(3, at);
        let tile = Some([300, 300, 900, 700]);
        for (k, what, width, tile) in [(4, "page", 800, None), (5, "tile", 3000, tile)] {
            let at = Instant::now();
            let drawn = pdfium::render(&doc, n, width, tile);
            timed(k, at);
            match drawn {
                Ok(px) => {
                    let side =
                        |a: usize| u32::from_le_bytes([px[a], px[a + 1], px[a + 2], px[a + 3]]);
                    let _ = writeln!(s, "{what} {} x {} {:016x}", side(0), side(4), sum(&px));
                    if pixels {
                        let to = format!("{}.{}.{what}.rgba", out.display(), n + 1);
                        std::fs::write(to, &px).expect("the pixels");
                    }
                }
                Err(e) => {
                    let _ = writeln!(s, "{what} not drawn: {e}");
                }
            }
        }
    }
    (s, took)
}
