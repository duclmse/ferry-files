//! A chapter's XHTML read as blocks of formatted text, for the reading page: headings,
//! paragraphs with bold, italic, code and links inside them, list items with their markers,
//! quotes, pictures, and table rows. It only reads: nothing here writes a chapter, and the book's
//! styles are ignored. Links are read as written; `link_target` says where one goes.

use super::epub::{resolve, ChapterRef};
use super::xml::unescape;
use std::ops::Range;

/// A run of a paragraph's text that isn't plain: bold, italic, code, or a link.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Span {
    pub range: Range<usize>,
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    /// The link's address as written.
    pub link: Option<String>,
}

/// A paragraph, heading, list item, quote or table cell: its words, and how they're set.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Para {
    pub text: String,
    /// 1 to 6 for a heading, 0 for the rest.
    pub level: u8,
    /// A list item's "•" or "3.".
    pub marker: Option<String>,
    /// How deep in lists and quotes it is.
    pub indent: u8,
    pub quote: bool,
    /// Preformatted: its line breaks and spaces are kept.
    pub pre: bool,
    pub spans: Vec<Span>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(Para),
    /// A picture: its address as written (after `Chapter::resolve`, its path in the book, or
    /// empty when it's outside the book) and its description.
    Picture {
        src: String,
        alt: String,
    },
    /// A table's row, a cell each.
    Row(Vec<Para>),
    Rule,
}

/// A chapter read, and where its ids are.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Chapter {
    pub blocks: Vec<Block>,
    /// An element's id (or an anchor's name) and the block it's in or comes before.
    pub anchors: Vec<(String, usize)>,
}

impl Chapter {
    /// Turns the pictures' addresses into paths in the book (an empty one for a picture outside
    /// it), and lists those paths.
    pub fn resolve(&mut self, chapter: &str) -> Vec<String> {
        let mut paths = vec![];
        for b in &mut self.blocks {
            if let Block::Picture { src, .. } = b {
                *src = resolve(chapter, src).unwrap_or_default();
                if !src.is_empty() {
                    paths.push(src.clone());
                }
            }
        }
        paths
    }

    /// The block an id is at.
    pub fn anchor(&self, id: &str) -> Option<usize> {
        self.anchors.iter().find(|(a, _)| a == id).map(|a| a.1)
    }

    /// A block's plain text, for finding and copying: a row's cells go apart with a tab.
    pub fn text_of(&self, i: usize) -> String {
        match self.blocks.get(i) {
            Some(Block::Text(p)) => p.text.clone(),
            Some(Block::Row(cells)) => cells
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()
                .join("\t"),
            _ => String::new(),
        }
    }
}

/// Where a link in a chapter goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    /// A place in the same chapter.
    Fragment(String),
    /// A file in the book (its path), and a place in it.
    File {
        path: String,
        fragment: Option<String>,
    },
    /// An address outside the book that may be opened: http, https or mailto.
    Web(String),
    /// Anything else (other schemes, an empty address).
    Nowhere,
}

/// Where `href`, written in the chapter at `base`, goes.
pub fn link_target(base: &str, href: &str) -> Link {
    let href = href.trim();
    if href.is_empty() {
        return Link::Nowhere;
    }
    if let Some(f) = href.strip_prefix('#') {
        let f = decode(f);
        return if f.is_empty() {
            Link::Nowhere
        } else {
            Link::Fragment(f)
        };
    }
    let lower = href.to_ascii_lowercase();
    if ["http:", "https:", "mailto:"]
        .iter()
        .any(|s| lower.starts_with(s))
    {
        return Link::Web(href.to_string());
    }
    match resolve(base, href) {
        Some(path) => Link::File {
            path,
            fragment: href
                .split_once('#')
                .map(|(_, f)| decode(f))
                .filter(|f| !f.is_empty()),
        },
        None => Link::Nowhere,
    }
}

fn decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// The chapter in `chapters` that is the file at `path`.
pub fn chapter_at(chapters: &[ChapterRef], path: &str) -> Option<usize> {
    chapters.iter().position(|c| c.path == path)
}

/// The text of the elements in a chapter that aren't shown.
const HIDDEN: &[&str] = &["head", "script", "style", "title"];

/// Elements that start and end a block.
const BLOCKS: &[&str] = &[
    "p",
    "div",
    "li",
    "br",
    "blockquote",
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
    "ul",
    "ol",
    "hr",
    "table",
    "article",
    "aside",
    "header",
    "footer",
    "nav",
    "body",
];

struct Reader {
    out: Vec<Block>,
    anchors: Vec<(String, usize)>,
    cur: Para,
    /// A row being read, its cells so far.
    row: Option<Vec<Para>>,
    /// The lists open: whether each is numbered, and how many items it has had.
    lists: Vec<(bool, usize)>,
    marker: Option<String>,
    quotes: usize,
    pre: usize,
    bold: usize,
    italic: usize,
    mono: usize,
    link: Option<String>,
    hidden: usize,
}

impl Reader {
    fn style(&self) -> Span {
        Span {
            range: 0..0,
            bold: self.bold > 0,
            italic: self.italic > 0,
            mono: self.mono > 0,
            link: self.link.clone(),
        }
    }

    /// Adds text to the paragraph being read, white space collapsed to one space (unless it's
    /// preformatted), keeping which parts are bold and so on.
    fn push(&mut self, s: &str) {
        if self.hidden > 0 || s.is_empty() {
            return;
        }
        let from = self.cur.text.len();
        if self.pre > 0 {
            self.cur.text.push_str(s);
        } else {
            for c in s.chars() {
                if c.is_whitespace() {
                    if !self.cur.text.is_empty() && !self.cur.text.ends_with(' ') {
                        self.cur.text.push(' ');
                    }
                } else {
                    self.cur.text.push(c);
                }
            }
        }
        let to = self.cur.text.len();
        if to == from {
            return;
        }
        let mut st = self.style();
        if !(st.bold || st.italic || st.mono || st.link.is_some()) {
            return;
        }
        st.range = from..to;
        match self.cur.spans.last_mut() {
            Some(l)
                if l.range.end == from
                    && (l.bold, l.italic, l.mono, &l.link)
                        == (st.bold, st.italic, st.mono, &st.link) =>
            {
                l.range.end = to
            }
            _ => self.cur.spans.push(st),
        }
    }

    /// Ends the paragraph being read: it becomes a block (or a table cell's words) if it has
    /// any words.
    fn flush(&mut self) {
        let mut p = std::mem::take(&mut self.cur);
        if p.text.ends_with(' ') && self.pre == 0 {
            p.text.pop();
        }
        let len = p.text.len();
        p.spans.retain_mut(|s| {
            s.range.end = s.range.end.min(len);
            s.range.start < s.range.end
        });
        if p.text.trim().is_empty() {
            return;
        }
        p.marker = self.marker.take();
        p.indent = (self.lists.len() + self.quotes).min(6) as u8;
        p.quote = self.quotes > 0;
        p.pre = self.pre > 0;
        match &mut self.row {
            Some(cells) => match cells.last_mut() {
                // Another paragraph in a cell goes after what it has.
                Some(c) if !c.text.is_empty() => {
                    c.text.push(' ');
                    let at = c.text.len();
                    c.text.push_str(&p.text);
                    c.spans.extend(p.spans.into_iter().map(|mut s| {
                        s.range = s.range.start + at..s.range.end + at;
                        s
                    }));
                }
                Some(c) => *c = p,
                None => cells.push(p),
            },
            None => self.out.push(Block::Text(p)),
        }
    }

    /// The ends of the paragraph, set for the next: its level, and its restart.
    fn begin(&mut self, level: u8) {
        self.cur = Para {
            level,
            ..Para::default()
        };
    }
}

/// Reads the chapter in `html`: what's in its body, block by block.
pub fn parse(html: &str) -> Chapter {
    let mut r = Reader {
        out: vec![],
        anchors: vec![],
        cur: Para::default(),
        row: None,
        lists: vec![],
        marker: None,
        quotes: 0,
        pre: 0,
        bold: 0,
        italic: 0,
        mono: 0,
        link: None,
        hidden: 0,
    };
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        r.push(&unescape(&rest[..i]));
        let after = &rest[i + 1..];
        // A comment, up to its end.
        if let Some(c) = after.strip_prefix("!--") {
            rest = c.find("-->").map_or("", |e| &c[e + 3..]);
            continue;
        }
        let Some(j) = tag_end(after) else {
            rest = "";
            break;
        };
        let tag = &after[..j];
        rest = &after[j + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == ':')
            .collect::<String>()
            .to_lowercase();
        let name = name.rsplit(':').next().unwrap_or("").to_string();
        let name = name.as_str();
        let selfclosed = tag.ends_with('/');
        if HIDDEN.contains(&name) {
            if closing {
                r.hidden = r.hidden.saturating_sub(1);
            } else if !selfclosed {
                r.hidden += 1;
            }
            continue;
        }
        if r.hidden > 0 {
            continue;
        }
        let is_block = BLOCKS.contains(&name) || matches!(name, "tr" | "td" | "th");
        if is_block {
            r.flush();
        }
        // An id, where the next words are.
        if !closing {
            for id in ids(tag) {
                let at = r.out.len();
                r.anchors.push((id, at));
            }
        }
        match (name, closing) {
            ("img" | "image", false) => {
                r.flush();
                let src = attr(tag, &["src", "xlink:href", "href"]).map(unescape);
                let alt = attr(tag, &["alt"]).map(unescape).unwrap_or_default();
                if let Some(src) = src {
                    let b = Block::Picture { src, alt };
                    match &mut r.row {
                        Some(_) => {}
                        None => r.out.push(b),
                    }
                }
            }
            ("hr", false) => r.out.push(Block::Rule),
            ("a", false) => r.link = attr(tag, &["href"]).map(unescape),
            ("a", true) => r.link = None,
            ("b" | "strong", false) => r.bold += 1,
            ("b" | "strong", true) => r.bold = r.bold.saturating_sub(1),
            ("i" | "em" | "cite" | "dfn" | "var", false) => r.italic += 1,
            ("i" | "em" | "cite" | "dfn" | "var", true) => r.italic = r.italic.saturating_sub(1),
            ("code" | "tt" | "kbd" | "samp", false) => r.mono += 1,
            ("code" | "tt" | "kbd" | "samp", true) => r.mono = r.mono.saturating_sub(1),
            ("ul" | "ol", false) => {
                r.lists.push((name == "ol", 0));
                r.begin(0);
            }
            ("ul" | "ol", true) => {
                r.lists.pop();
                r.marker = None;
                r.begin(0);
            }
            ("li", false) => {
                r.marker = Some(match r.lists.last_mut() {
                    Some((true, n)) => {
                        *n += 1;
                        format!("{n}.")
                    }
                    _ => "\u{2022}".to_string(),
                });
                r.begin(0);
            }
            ("li", true) => {
                r.marker = None;
                r.begin(0);
            }
            ("blockquote", false) => {
                r.quotes += 1;
                r.begin(0);
            }
            ("blockquote", true) => {
                r.quotes = r.quotes.saturating_sub(1);
                r.begin(0);
            }
            ("pre", false) => {
                r.pre += 1;
                r.begin(0);
            }
            ("pre", true) => {
                r.pre = r.pre.saturating_sub(1);
                r.begin(0);
            }
            ("tr", false) => r.row = Some(vec![]),
            ("tr", true) => {
                if let Some(cells) = r.row.take() {
                    let cells: Vec<Para> = cells
                        .into_iter()
                        .filter(|c| !c.text.trim().is_empty())
                        .collect();
                    if !cells.is_empty() {
                        r.out.push(Block::Row(cells));
                    }
                }
                r.begin(0);
            }
            ("td" | "th", false) => {
                if let Some(cells) = &mut r.row {
                    cells.push(Para::default());
                }
                r.begin(0);
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                r.begin(name.as_bytes()[1] - b'0');
            }
            _ if is_block => r.begin(0),
            _ => {}
        }
    }
    r.push(&unescape(rest));
    r.flush();
    // A row left open (no </tr>) still shows.
    if let Some(cells) = r.row.take() {
        let cells: Vec<Para> = cells
            .into_iter()
            .filter(|c| !c.text.trim().is_empty())
            .collect();
        if !cells.is_empty() {
            r.out.push(Block::Row(cells));
        }
    }
    Chapter {
        blocks: r.out,
        anchors: r.anchors,
    }
}

/// Where the tag that starts at `s` (just after its `<`) ends, its `>`: one inside quotes
/// doesn't count.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '>') => return Some(i),
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            _ => {}
        }
    }
    None
}

/// The ids a tag gives: its `id`, and a link's `name`.
fn ids(tag: &str) -> Vec<String> {
    ["id", "name"]
        .iter()
        .filter_map(|n| attr(tag, &[n]))
        .map(unescape)
        .filter(|s| !s.is_empty())
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(c: &Chapter) -> Vec<String> {
        (0..c.blocks.len()).map(|i| c.text_of(i)).collect()
    }

    #[test]
    fn inline_formatting_becomes_spans() {
        let c =
            parse("<p>One <b>bold</b> and <i>it<b>alic</b></i> <a href=\"x.xhtml#y\">go</a>.</p>");
        let Block::Text(p) = &c.blocks[0] else {
            panic!()
        };
        assert_eq!(p.text, "One bold and italic go.");
        let got: Vec<(&str, bool, bool, Option<&str>)> = p
            .spans
            .iter()
            .map(|s| {
                (
                    &p.text[s.range.clone()],
                    s.bold,
                    s.italic,
                    s.link.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("bold", true, false, None),
                ("it", false, true, None),
                ("alic", true, true, None),
                ("go", false, false, Some("x.xhtml#y")),
            ]
        );
    }

    #[test]
    fn lists_have_markers_and_depth() {
        let c = parse("<ul><li>a</li><li>b<ol><li>one</li><li>two</li></ol></li></ul><p>after</p>");
        let got: Vec<(Option<String>, u8, String)> = c
            .blocks
            .iter()
            .map(|b| match b {
                Block::Text(p) => (p.marker.clone(), p.indent, p.text.clone()),
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (Some("\u{2022}".into()), 1, "a".into()),
                (Some("\u{2022}".into()), 1, "b".into()),
                (Some("1.".into()), 2, "one".into()),
                (Some("2.".into()), 2, "two".into()),
                (None, 0, "after".into()),
            ]
        );
    }

    #[test]
    fn tables_become_rows_and_pictures_stay_blocks() {
        let mut c = parse(
            "<p>x</p><table><tr><th>Name</th><td>Size</td></tr><tr><td><p>a</p><p>b</p></td><td>9</td></tr></table><img alt=\"A cat\" src=\"../i/c.png\"/><hr/>",
        );
        assert_eq!(texts(&c), vec!["x", "Name\tSize", "a b\t9", "", ""]);
        assert!(matches!(c.blocks[1], Block::Row(ref cells) if cells.len() == 2));
        let paths = c.resolve("t/ch.xhtml");
        assert_eq!(paths, vec!["i/c.png".to_string()]);
        assert!(
            matches!(&c.blocks[3], Block::Picture { src, alt } if src == "i/c.png" && alt == "A cat")
        );
        assert_eq!(c.blocks[4], Block::Rule);
    }

    #[test]
    fn headings_quotes_and_pre() {
        let c = parse(
            "<head><title>Skip</title></head><body><h2 id=\"top\">A &amp; B</h2><blockquote><p>Said</p></blockquote><pre>a  b\nc</pre><!-- no --><p>z</p></body>",
        );
        let Block::Text(h) = &c.blocks[0] else {
            panic!()
        };
        assert_eq!((h.level, h.text.as_str()), (2, "A & B"));
        let Block::Text(q) = &c.blocks[1] else {
            panic!()
        };
        assert!(q.quote && q.indent == 1);
        let Block::Text(p) = &c.blocks[2] else {
            panic!()
        };
        assert!(p.pre);
        assert_eq!(p.text, "a  b\nc");
        assert_eq!(c.blocks.len(), 4);
    }

    #[test]
    fn ids_point_at_blocks() {
        let c = parse("<p>a</p><p id=\"mid\">b</p><p>c <a name=\"in\"></a>d</p><a id=\"end\"/>");
        assert_eq!(c.anchor("mid"), Some(1));
        assert_eq!(c.anchor("in"), Some(2));
        // After the last block: the end.
        assert_eq!(c.anchor("end"), Some(3));
        assert_eq!(c.anchor("nope"), None);
    }

    #[test]
    fn links_go_where_they_say() {
        let at = "OEBPS/text/ch1.xhtml";
        assert_eq!(link_target(at, "#n1"), Link::Fragment("n1".into()));
        assert_eq!(
            link_target(at, "ch2.xhtml#top"),
            Link::File {
                path: "OEBPS/text/ch2.xhtml".into(),
                fragment: Some("top".into())
            }
        );
        assert_eq!(
            link_target(at, "../ch%203.xhtml"),
            Link::File {
                path: "OEBPS/ch 3.xhtml".into(),
                fragment: None
            }
        );
        assert_eq!(
            link_target(at, "https://a.b/c"),
            Link::Web("https://a.b/c".into())
        );
        assert_eq!(link_target(at, "javascript:x()"), Link::Nowhere);
        assert_eq!(link_target(at, ""), Link::Nowhere);
        let chapters = vec![
            ChapterRef {
                path: "OEBPS/text/ch1.xhtml".into(),
                label: "1".into(),
                depth: 1,
            },
            ChapterRef {
                path: "OEBPS/text/ch2.xhtml".into(),
                label: "2".into(),
                depth: 1,
            },
        ];
        assert_eq!(chapter_at(&chapters, "OEBPS/text/ch2.xhtml"), Some(1));
        assert_eq!(chapter_at(&chapters, "x"), None);
    }
}
