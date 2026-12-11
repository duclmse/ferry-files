//! EPUB books for the page's preview, read by `ferry_logic::books::epub` as Ferry reads them:
//! the title, authors and chapters with the contents' labels, and a chapter's body with its
//! pictures as data URLs. A book stays open here, by number, until the page closes it, so each
//! chapter isn't unzipped again.

use crate::data_url;
use ferry_logic::books::epub::{self, Book};
use ferry_logic::books::xml;
use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {
    static BOOKS: RefCell<Vec<Option<Book>>> = const { RefCell::new(Vec::new()) };
}

/// Opens a book: `{"book": number, "title", "creators", "chapters": [{"path", "label", "depth"}]}`.
pub fn open(bytes: &[u8]) -> Result<Value, String> {
    let book = Book::open(bytes, String::new(), String::new())?;
    let meta = book.meta()?;
    let chapters = book.chapters()?;
    if chapters.is_empty() {
        return Err("This book has no chapters.".into());
    }
    let n = BOOKS.with_borrow_mut(|books| {
        let at = books
            .iter()
            .position(Option::is_none)
            .unwrap_or(books.len());
        if at == books.len() {
            books.push(None);
        }
        books[at] = Some(book);
        at
    });
    Ok(json!({
        "book": n,
        "title": meta.title,
        "creators": meta.creators,
        "chapters": chapters,
    }))
}

/// A chapter's body, its pictures as data URLs: `{"html"}`.
pub fn chapter(n: usize, path: &str) -> Result<Value, String> {
    BOOKS.with_borrow(|books| {
        let book = books
            .get(n)
            .and_then(Option::as_ref)
            .ok_or("The book isn't open.")?;
        Ok(json!({ "html": with_pictures(book, path, &book.body_inner(path)?) }))
    })
}

pub fn close(n: usize) {
    BOOKS.with_borrow_mut(|books| {
        if let Some(b) = books.get_mut(n) {
            *b = None;
        }
    });
}

/// `html` (from the chapter at `path`) with each picture its tags name (`src`, an SVG image's
/// `href` or `xlink:href`) in the book put in as a data URL.
fn with_pictures(book: &Book, path: &str, html: &str) -> String {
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
            if let (true, Some(bytes)) = (media.starts_with("image/"), book.file(&p)) {
                out.push_str(&html[from..s]);
                out.push_str(&data_url(&media, bytes));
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
    use ferry_logic::books::epub::sample::sample_bytes;

    #[test]
    fn opens_reads_and_closes_a_book() {
        let v = open(&sample_bytes()).expect("the sample opens");
        let n = v["book"].as_u64().expect("a number") as usize;
        let first = v["chapters"][0]["path"]
            .as_str()
            .expect("a chapter")
            .to_string();
        assert!(!v["title"].as_str().unwrap_or_default().is_empty(), "{v}");
        let c = chapter(n, &first).expect("the chapter reads");
        assert!(c["html"].as_str().is_some_and(|h| h.contains('<')), "{c}");
        close(n);
        assert!(chapter(n, &first).is_err());
        // A picture becomes a data URL; a link to a chapter stays.
        let book = Book::open(&sample_bytes(), String::new(), String::new()).expect("opens");
        let html = with_pictures(
            &book,
            "OEBPS/text/ch2.xhtml",
            r#"<p><a href="ch2.xhtml">on</a><img alt="" src="../images/pic.png"/></p>"#,
        );
        assert_eq!(
            html,
            r#"<p><a href="ch2.xhtml">on</a><img alt="" src="data:image/png;base64,UE5H"/></p>"#
        );
        // The place is used again.
        let again = open(&sample_bytes()).expect("the sample opens");
        assert_eq!(again["book"], n);
        close(n);
    }
}
