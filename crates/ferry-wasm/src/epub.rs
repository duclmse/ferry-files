//! EPUB books for the page's preview, read by `ferry_logic::books::epub` as Ferry reads them:
//! the title, authors and chapters with the contents' labels, and a chapter's body with its
//! pictures as data URLs. Only what's shown is read: the container, package and contents to
//! open the book, then a chapter and its pictures at a time.

use crate::json::{obj, Json};
use crate::{data_url, File};
use ferry_logic::books::epub::{self, Book};
use ferry_logic::books::xml;

/// No part of a book read for the preview unpacks to more than this.
const PART_MAX: u64 = 64 * 1024 * 1024;

/// Opens the book file `f` is: `{"title", "creators", "chapters": [{"path", "label", "depth"}]}`.
pub fn open(f: &mut File) -> Result<Json, String> {
    // The container names the package, which names the contents: all asked for together.
    f.want(|name| {
        name == "META-INF/container.xml" || name.ends_with(".opf") || name.ends_with(".ncx")
    })?;
    let zip = f.zip()?;
    let book = Book::contents_only(&mut |path| {
        zip.read_name(path, PART_MAX)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{path} isn't in the book."))
    })?;
    let meta = book.meta()?;
    let chapters = book.chapters()?;
    if chapters.is_empty() {
        return Err("This book has no chapters.".into());
    }
    f.book = Some(book);
    let chapters: Json = chapters
        .into_iter()
        .map(|c| obj! { "path" => c.path, "label" => c.label, "depth" => c.depth })
        .collect();
    Ok(obj! { "title" => meta.title, "creators" => meta.creators, "chapters" => chapters })
}

/// A chapter's body, its pictures as data URLs: `{"html"}`.
pub fn chapter(f: &mut File, path: &str) -> Result<Json, String> {
    let book = f.book.take().ok_or("The book isn't open.")?;
    let html = chapter_html(f, &book, path);
    f.book = Some(book);
    Ok(obj! { "html" => html? })
}

fn chapter_html(f: &mut File, book: &Book, path: &str) -> Result<String, String> {
    let zip = f.zip()?;
    let data = zip
        .read_name(path, PART_MAX)
        .map_err(|e| format!("{path} can't be read: {e}."))?
        .ok_or_else(|| format!("{path} isn't in the book."))?;
    let body = Book::body_inner_alone(path, data)?;
    Ok(with_pictures(book, path, &body, &mut |p| {
        zip.read_name(p, PART_MAX).ok().flatten()
    }))
}

/// `html` (from the chapter at `path`) with each picture its tags name (`src`, an SVG image's
/// `href` or `xlink:href`) put in as a data URL, its bytes from `get`.
fn with_pictures(
    book: &Book,
    path: &str,
    html: &str,
    get: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) -> String {
    let Ok(toks) = xml::tokenize(html) else {
        return html.to_string();
    };
    let mut out = String::with_capacity(html.len());
    let mut from = 0;
    for t in toks.iter().filter(|t| t.is_start()) {
        for name in ["src", "href", "xlink:href"] {
            let Some((href, (s, e))) = t.attr_at(name) else {
                continue;
            };
            let Some(p) = epub::resolve(path, href) else {
                continue;
            };
            let media = book.media_type(&p);
            if !media.starts_with("image/") {
                continue;
            }
            if let Some(bytes) = get(&p) {
                out.push_str(&html[from..s]);
                out.push_str(&data_url(&media, &bytes));
                from = e;
            }
        }
    }
    out.push_str(&html[from..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parsed;
    use crate::{file_close, file_open, with_file, Answer, FILES};
    use ferry_logic::books::epub::sample::sample_bytes;
    use serde_json::Value;

    /// Runs `op` on file `n` of `data` as the page does: fetching what it needs and asking again.
    pub fn fetching(
        n: usize,
        data: &[u8],
        op: &mut dyn FnMut(&mut File) -> Result<Answer, String>,
    ) -> Value {
        loop {
            let Ok(Answer::Json(v)) = with_file(n, &mut *op) else {
                panic!("not JSON");
            };
            let v = parsed(&v);
            let Some(need) = v.get("need") else {
                return v;
            };
            for need in need.as_array().unwrap() {
                let s = need["start"].as_u64().unwrap() as usize;
                let e = s + need["len"].as_u64().unwrap() as usize;
                FILES.with_borrow_mut(|f| {
                    let file = f.0[n].as_mut().unwrap();
                    file.pieces.0.borrow_mut().put(s as u64, &data[s..e]);
                });
            }
        }
    }

    #[test]
    fn opens_a_book_and_reads_a_chapter_in_pieces() {
        let data = sample_bytes();
        let n = file_open(data.len() as f64);
        let v = fetching(n, &data, &mut |f| open(f).map(Answer::Json));
        assert!(!v["title"].as_str().unwrap_or_default().is_empty(), "{v}");
        let first = v["chapters"][0]["path"].as_str().unwrap().to_string();
        let c = fetching(n, &data, &mut |f| chapter(f, &first).map(Answer::Json));
        let html = c["html"].as_str().unwrap();
        assert!(
            html.contains(r#"src="data:image/png;base64,UE5H""#),
            "{html}"
        );
        file_close(n);
        assert!(with_file(n, |_| Ok(Json::Null.into())).is_err());
    }
}
