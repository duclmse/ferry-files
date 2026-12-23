//! A chapter's XHTML as blocks of text, and its pictures: what the reading page shows.

use super::*;

/// The level `blocks` gives a picture; its words are the picture's address, as written.
pub const PICTURE: u8 = u8::MAX;

/// Added to how deep in lists a list's words are: the level `blocks` gives them.
pub const LIST: u8 = 16;

/// How deep in lists a block is, by its level (0: in none).
pub fn list_depth(level: u8) -> u8 {
    match level {
        PICTURE => 0,
        l => l.saturating_sub(LIST),
    }
}

/// A chapter's body as text, block by block: (heading level, 0 for others, over `LIST` in a list;
/// its words), and its pictures (`PICTURE`). Other tags are dropped, the usual entities written out.
pub fn blocks(html: &str) -> Vec<(u8, String)> {
    const BLOCKS: &[&str] = &[
        "p",
        "div",
        "li",
        "br",
        "blockquote",
        "tr",
        "section",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "dt",
        "dd",
        "pre",
        "figcaption",
        "td",
        "th",
    ];
    let mut out: Vec<(u8, String)> = vec![];
    let mut cur = String::new();
    let mut level = 0u8;
    let mut lists = 0u8;
    let mut rest = html;
    let flush = |cur: &mut String, level: u8, out: &mut Vec<(u8, String)>| {
        let words = cur.split_whitespace().collect::<Vec<_>>().join(" ");
        if !words.is_empty() {
            out.push((level, words));
        }
        cur.clear();
    };
    while let Some(i) = rest.find('<') {
        cur.push_str(&entities(&rest[..i]));
        let Some(j) = rest[i..].find('>') else {
            rest = "";
            break;
        };
        let tag = &rest[i + 1..i + j];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        if !closing && (name == "img" || name == "image") {
            flush(&mut cur, level, &mut out);
            if let Some(src) = attr(tag, &["src", "xlink:href", "href"]) {
                out.push((PICTURE, entities(src)));
            }
        } else if name == "ol" || name == "ul" {
            flush(&mut cur, level, &mut out);
            lists = if closing {
                lists.saturating_sub(1)
            } else {
                (lists + 1).min(9)
            };
            level = if lists > 0 { LIST + lists } else { 0 };
        } else if BLOCKS.contains(&name.as_str()) {
            flush(&mut cur, level, &mut out);
            level = match (closing, name.as_bytes()) {
                (false, [b'h', d]) if d.is_ascii_digit() => d - b'0',
                _ if lists > 0 => LIST + lists,
                _ => 0,
            };
        }
        rest = &rest[i + j + 1..];
    }
    cur.push_str(&entities(rest));
    flush(&mut cur, level, &mut out);
    out
}

/// The value of the first of `names` the tag (what's between < and >) has.
fn attr<'a>(tag: &'a str, names: &[&str]) -> Option<&'a str> {
    for n in names {
        let mut from = 0;
        while let Some(k) = tag[from..].find(n) {
            let at = from + k;
            from = at + n.len();
            if !tag[..at].ends_with(char::is_whitespace) {
                continue;
            }
            let Some(rest) = tag[from..].trim_start().strip_prefix('=') else {
                continue;
            };
            let rest = rest.trim_start();
            if let Some(q) = rest.chars().next().filter(|q| *q == '"' || *q == '\'') {
                let v = &rest[1..];
                return v.find(q).map(|e| &v[..e]);
            }
        }
    }
    None
}

/// `blocks`' pictures in the chapter at `chapter`, with their addresses turned into paths in the
/// book (those outside it dropped); and those paths.
pub fn picture_paths(chapter: &str, blocks: Vec<(u8, String)>) -> (Vec<(u8, String)>, Vec<String>) {
    let mut paths = vec![];
    let blocks = blocks
        .into_iter()
        .filter_map(|(h, w)| {
            if h != PICTURE {
                return Some((h, w));
            }
            let p = ferry_core::books::epub::resolve(chapter, &w)?;
            paths.push(p.clone());
            Some((h, p))
        })
        .collect();
    (blocks, paths)
}

/// A picture ready to draw: a raster downscaled to about twice the size it's drawn at (so a
/// 6000 px photo isn't held, uploaded and scaled whole), or an SVG, which GPUI draws itself.
#[derive(Clone)]
pub enum Picture {
    Raster(Arc<gpui::RenderImage>),
    Vector(Arc<gpui::Image>),
}

impl Picture {
    pub fn source(&self) -> gpui::ImageSource {
        match self {
            Picture::Raster(r) => gpui::ImageSource::Render(r.clone()),
            Picture::Vector(i) => gpui::ImageSource::Image(i.clone()),
        }
    }

    /// Frees what a picture no longer shown holds: its texture, or the decode GPUI kept.
    pub fn free(self, window: &mut Window, cx: &mut App) {
        match self {
            Picture::Raster(r) => cx.drop_image(r, Some(window)),
            Picture::Vector(i) => {
                // The decode GPUI cached is the one on the atlas: take it (it's there already
                // when the picture was drawn), free its texture, then drop the asset.
                if let Some(r) = i.clone().get_render_image(window, cx) {
                    cx.drop_image(r, Some(window));
                }
                i.remove_asset(cx);
            }
        }
    }
}

/// Splices a whole list after its items changed (so each is measured again) and puts it back
/// where it was: `ListState::splice` over the item scrolled to sends the list to the range's
/// start.
pub fn resplice(list: &gpui::ListState, count: usize) {
    let (was, top) = (list.item_count(), list.logical_scroll_top());
    list.splice(0..was, count);
    if let Some(top) = clamp_top(top, count) {
        list.scroll_to(top);
    }
}

/// A scroll position kept for a list of `count` items: past the end, the last item's top;
/// None when there are no items.
pub fn clamp_top(top: gpui::ListOffset, count: usize) -> Option<gpui::ListOffset> {
    let last = count.checked_sub(1)?;
    Some(if top.item_ix > last {
        gpui::ListOffset {
            item_ix: last,
            offset_in_item: gpui::px(0.),
        }
    } else {
        top
    })
}

/// Pictures dropped from a view, freed at its next render (which has a window to free them in).
pub fn free_all(retired: &mut Vec<Picture>, window: &mut Window, cx: &mut App) {
    for p in retired.drain(..) {
        p.free(window, cx);
    }
}

/// A picture of a chapter, read: as wide as the text at most.
pub fn picture_block(image: Option<&Picture>) -> gpui::AnyElement {
    match image {
        Some(i) => div()
            .flex()
            .justify_center()
            .child(gpui::img(i.source()).max_w_full())
            .into_any_element(),
        None => div().into_any_element(),
    }
}

/// The size of a picture `w` by `h` with its longer side at most `max`, the shape kept.
pub fn fit_size(w: u32, h: u32, max: u32) -> (u32, u32) {
    if w == 0 || h == 0 || (w <= max && h <= max) {
        return (w, h);
    }
    let s = max as f64 / w.max(h) as f64;
    (
        ((w as f64 * s).round() as u32).max(1),
        ((h as f64 * s).round() as u32).max(1),
    )
}

/// A picture's bytes, read as its type (by its name) says, if GPUI can show it. Meant for a
/// background thread: it decodes, and scales to `max` pixels on its longer side (an animated GIF
/// keeps its first frame).
pub fn picture_of(path: &str, bytes: Vec<u8>, max: u32) -> Option<Picture> {
    picture_of_type(media_guess(path), bytes, max)
}

/// `picture_of`, with the media type known.
pub fn picture_of_type(mime: &str, bytes: Vec<u8>, max: u32) -> Option<Picture> {
    picture_of_format(crate::epub_peek::picture_format(mime)?, bytes, max)
}

/// `picture_of`, with the picture's format known (any GPUI shows).
pub fn picture_of_format(f: gpui::ImageFormat, bytes: Vec<u8>, max: u32) -> Option<Picture> {
    if f == gpui::ImageFormat::Svg {
        return Some(Picture::Vector(Arc::new(gpui::Image::from_bytes(f, bytes))));
    }
    let mut img = image::load_from_memory(&bytes).ok()?;
    let (w, h) = fit_size(img.width(), img.height(), max);
    if (w, h) != (img.width(), img.height()) {
        img = img.resize_exact(w, h, image::imageops::FilterType::Triangle);
    }
    let mut rgba = img.into_rgba8();
    for p in rgba.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    Some(Picture::Raster(Arc::new(gpui::RenderImage::new(vec![
        image::Frame::new(rgba),
    ]))))
}

/// The longest side chapter pictures are kept at, and the covers' (Info's and the preview's).
pub const PICTURE_PX: u32 = 1600;
pub const COVER_PX: u32 = 720;

fn entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find(';').filter(|j| *j <= 10) else {
            out.push('&');
            rest = after;
            continue;
        };
        let name = &after[..j];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16)
                .ok()
                .and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => out.push(c),
            None => out.push_str(&rest[i..i + j + 2]),
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn nested_lists_keep_their_depth() {
        use super::{blocks, list_depth};
        let b = blocks(
            "<h1>Contents</h1><ol><li><a>One</a><ol><li>Two</li></ol></li><li>Three</li></ol><p>End</p>",
        );
        let got: Vec<(&str, u8)> = b
            .iter()
            .map(|(l, w)| (w.as_str(), list_depth(*l)))
            .collect();
        assert_eq!(
            got,
            [
                ("Contents", 0),
                ("One", 1),
                ("Two", 2),
                ("Three", 1),
                ("End", 0)
            ]
        );
        assert_eq!((b[0].0, b[4].0), (1, 0));
    }

    #[test]
    fn pictures_are_fitted_to_a_side() {
        use super::fit_size;
        assert_eq!(fit_size(100, 50, 200), (100, 50));
        assert_eq!(fit_size(4000, 2000, 1000), (1000, 500));
        assert_eq!(fit_size(1000, 3000, 600), (200, 600));
        assert_eq!(fit_size(10000, 1, 100), (100, 1));
        assert_eq!(fit_size(0, 5, 100), (0, 5));
    }

    #[test]
    fn a_chapter_becomes_blocks_of_text() {
        let b = super::blocks(
            "<p>a</p><img alt=\"x\" src=\"../i/one.png\"/><svg><image width=\"2\" xlink:href='two.jpg'/></svg><p>b</p>",
        );
        let pic = super::PICTURE;
        assert_eq!(
            b,
            vec![
                (0, "a".into()),
                (pic, "../i/one.png".into()),
                (pic, "two.jpg".into()),
                (0, "b".into())
            ]
        );
        let (b, paths) = super::picture_paths("t/ch.xhtml", b);
        assert_eq!(
            paths,
            vec!["i/one.png".to_string(), "t/two.jpg".to_string()]
        );
        assert_eq!(b[1], (pic, "i/one.png".into()));
        let b = super::blocks(
            "<h1 class=\"t\">One &amp; only</h1>\n<p>First  <em>line</em>.</p><p>Second&#x2014;more&nbsp;x</p>",
        );
        assert_eq!(
            b,
            vec![
                (1, "One & only".to_string()),
                (0, "First line.".to_string()),
                // A no-break space is a space between words like the others.
                (0, "Second\u{2014}more x".to_string())
            ]
        );
    }
}

#[cfg(test)]
mod resplice_tests {
    use super::*;
    use gpui::{ListOffset, px};

    #[test]
    fn scroll_top_is_kept_or_clamped() {
        let at = |i, o| ListOffset {
            item_ix: i,
            offset_in_item: px(o),
        };
        let k = clamp_top(at(3, 12.), 10).unwrap();
        assert_eq!((k.item_ix, k.offset_in_item), (3, px(12.)));
        let k = clamp_top(at(30, 12.), 10).unwrap();
        assert_eq!((k.item_ix, k.offset_in_item), (9, px(0.)));
        assert!(clamp_top(at(0, 0.), 0).is_none());
    }
}
