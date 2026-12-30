//! The book's table of contents, as entries to add and remove: in the EPUB 3 nav document and
//! the EPUB 2 NCX, whichever the book has (both when it has both).
//!
//! An entry's depth follows the EPUB standard: the contents are nested lists (`<ol>` in `<li>`
//! in the nav, `<navPoint>` in `<navPoint>` in the NCX), and depth 1 is the outer list. A new
//! entry goes where its place falls in reading order. Its level is said relative to the entry
//! before it: a chapter beside it, a section one level up (a part, say, holding what follows),
//! a subsection one level in, under it.
//!
//! Adding or removing rewrites the list's structure (the `<ol>`s and `<li>`s, or the
//! `<navPoint>`s) but keeps each entry's own markup: its `<li>` tag and its link (or label and
//! content) keep their exact bytes. The rest of both files is untouched.

use super::part::{blocks, cut_block};
use super::*;

/// An entry of the contents, as the editor lists it.
#[derive(Debug, Clone, Serialize)]
pub struct TocEntry {
    pub label: String,
    /// The chapter it opens, and the place in it (an id), if it names one.
    pub path: String,
    pub fragment: Option<String>,
    /// 1 for the outer list.
    pub depth: usize,
}

/// The element an EPUB 2's contents page made here has its list in, which tells the page from one
/// the book came with: that one is left as it is.
const PAGE_ID: &str = "ferry-toc";
const NCX: &str = "application/x-dtbncx+xml";

/// What `Book::add_chapters_to_toc` did.
#[derive(Debug, Clone, PartialEq)]
pub struct TocAdded {
    /// How many chapters the contents didn't have.
    pub chapters: usize,
    /// The contents page put among the chapters, made when the book had none.
    pub page: Option<String>,
}

/// Where a new entry goes, relative to the entry before it in reading order.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// One level up from it.
    Section,
    /// At its level.
    Chapter,
    /// One level in, under it.
    Subsection,
}

/// One entry of a list being rewritten: its own markup, kept as it was.
#[derive(Debug, Clone)]
struct Node {
    /// The nav's `<li …>` tag, or the NCX's `<navPoint …>` tag (its playOrder is renumbered).
    open: String,
    /// The nav's `<a>` (or `<span>`); the NCX's `<navLabel>…</navLabel>` and `<content/>`.
    body: String,
    label: String,
    path: String,
    fragment: Option<String>,
    depth: usize,
}

/// A table of contents' list, read from its file.
struct List {
    file: String,
    text: String,
    /// What's between the outer list's tags (the nav's `<ol>`, the NCX's `<navMap>`).
    inner: (usize, usize),
    /// The outer list's indent, to indent the new markup by.
    indent: String,
    nodes: Vec<Node>,
    ncx: bool,
}

fn indent_at(text: &str, pos: usize) -> String {
    let start = text[..pos].rfind('\n').map_or(0, |k| k + 1);
    text[start..pos]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// An id no element of `toks` has: `toc-1`, `toc-2`…
fn free_id(toks: &[Tok]) -> String {
    let taken: std::collections::HashSet<&str> = toks.iter().filter_map(|t| t.attr("id")).collect();
    (1..)
        .map(|n| format!("toc-{n}"))
        .find(|id| !taken.contains(id.as_str()))
        .unwrap_or_default()
}

fn target(base: &str, href: &str) -> (String, Option<String>) {
    let frag = href
        .split_once('#')
        .map(|(_, f)| {
            percent_encoding::percent_decode_str(f)
                .decode_utf8_lossy()
                .to_string()
        })
        .filter(|f| !f.is_empty());
    (resolve(base, href).unwrap_or_default(), frag)
}

impl List {
    /// The nav document's table of contents (its `<nav epub:type="toc">`, else its first nav).
    fn nav(file: &str, text: String) -> Option<List> {
        let toks = xml::tokenize(&text).ok()?;
        let navs: Vec<usize> = (0..toks.len())
            .filter(|&k| toks[k].kind == Kind::Open && toks[k].local() == "nav")
            .collect();
        let nav = navs
            .iter()
            .copied()
            .find(|&k| {
                toks[k]
                    .attr_local("type")
                    .is_some_and(|v| v.split_whitespace().any(|x| x == "toc"))
            })
            .or(navs.first().copied())?;
        Self::nav_in(file, text, &toks, nav)
    }

    /// The contents page made here for an EPUB 2 (`PAGE_ID`), which has no `<nav>`.
    fn page(file: &str, text: String) -> Option<List> {
        let toks = xml::tokenize(&text).ok()?;
        let at = toks
            .iter()
            .position(|t| t.kind == Kind::Open && t.attr("id") == Some(PAGE_ID))?;
        Self::nav_in(file, text, &toks, at)
    }

    /// The first `<ol>` in the element `toks[nav]`.
    fn nav_in(file: &str, text: String, toks: &[Tok], nav: usize) -> Option<List> {
        let end = xml::matching_close(toks, nav)?;
        let ol = (nav + 1..end).find(|&k| toks[k].kind == Kind::Open && toks[k].local() == "ol")?;
        let ol_end = xml::matching_close(toks, ol)?;
        let mut nodes = vec![];
        Self::nav_items(file, &text, toks, ol, ol_end, 1, &mut nodes);
        Some(List {
            indent: indent_at(&text, toks[ol].start),
            inner: (toks[ol].end, toks[ol_end].start),
            file: file.into(),
            text,
            nodes,
            ncx: false,
        })
    }

    /// The `<li>`s of the `<ol>` from `toks[ol]` to `toks[end]`, and theirs, at `depth`.
    fn nav_items(
        file: &str,
        text: &str,
        toks: &[Tok],
        ol: usize,
        end: usize,
        depth: usize,
        out: &mut Vec<Node>,
    ) {
        let mut k = ol + 1;
        while k < end {
            let t = &toks[k];
            if t.kind != Kind::Open || t.local() != "li" {
                k += 1;
                continue;
            }
            let li_end = xml::matching_close(toks, k).unwrap_or(end);
            let (mut body, mut label, mut to) =
                (String::new(), String::new(), (String::new(), None));
            let mut j = k + 1;
            let mut sub = None;
            while j < li_end {
                let c = &toks[j];
                if c.is_start() && matches!(c.local(), "a" | "span") && body.is_empty() {
                    let close = xml::matching_close(toks, j).unwrap_or(j);
                    body = text[c.start..toks[close].end].to_string();
                    label = squash(&xml::inner_text(text, &toks[j + 1..close.max(j + 1)]));
                    if let Some(h) = c.attr("href") {
                        to = target(file, h);
                    }
                    j = close + 1;
                } else if c.kind == Kind::Open && c.local() == "ol" {
                    sub = Some((j, xml::matching_close(toks, j).unwrap_or(li_end)));
                    break;
                } else {
                    j += 1;
                }
            }
            out.push(Node {
                open: text[t.start..t.end].to_string(),
                body,
                label,
                path: to.0,
                fragment: to.1,
                depth,
            });
            if let Some((s, e)) = sub {
                Self::nav_items(file, text, toks, s, e, depth + 1, out);
            }
            k = li_end + 1;
        }
    }

    /// The NCX's `<navMap>`.
    fn ncx(file: &str, text: String) -> Option<List> {
        let toks = xml::tokenize(&text).ok()?;
        let map = toks
            .iter()
            .position(|t| t.kind == Kind::Open && t.local() == "navMap")?;
        let end = xml::matching_close(&toks, map)?;
        let mut nodes = vec![];
        Self::nav_points(file, &text, &toks, map, end, 1, &mut nodes);
        Some(List {
            indent: indent_at(&text, toks[map].start),
            inner: (toks[map].end, toks[end].start),
            file: file.into(),
            text,
            nodes,
            ncx: true,
        })
    }

    fn nav_points(
        file: &str,
        text: &str,
        toks: &[Tok],
        from: usize,
        end: usize,
        depth: usize,
        out: &mut Vec<Node>,
    ) {
        let mut k = from + 1;
        while k < end {
            let t = &toks[k];
            if t.kind != Kind::Open || t.local() != "navPoint" {
                k += 1;
                continue;
            }
            let p_end = xml::matching_close(toks, k).unwrap_or(end);
            let (mut body, mut label, mut to) =
                (String::new(), String::new(), (String::new(), None));
            let mut j = k + 1;
            let mut first_child = None;
            while j < p_end {
                let c = &toks[j];
                if c.kind == Kind::Open && c.local() == "navLabel" {
                    let close = xml::matching_close(toks, j).unwrap_or(j);
                    body.push_str(&text[c.start..toks[close].end]);
                    label = squash(&xml::inner_text(text, &toks[j + 1..close.max(j + 1)]));
                    j = close + 1;
                } else if c.is_start() && c.local() == "content" {
                    let close = xml::matching_close(toks, j).unwrap_or(j);
                    body.push_str(&text[c.start..toks[close].end]);
                    if let Some(src) = c.attr("src") {
                        to = target(file, src);
                    }
                    j = close + 1;
                } else if c.kind == Kind::Open && c.local() == "navPoint" {
                    first_child = Some(j);
                    break;
                } else {
                    j += 1;
                }
            }
            out.push(Node {
                open: text[t.start..t.end].to_string(),
                body,
                label,
                path: to.0,
                fragment: to.1,
                depth,
            });
            if let Some(c) = first_child {
                Self::nav_points(file, text, toks, c - 1, p_end, depth + 1, out);
            }
            k = p_end + 1;
        }
    }

    /// A new entry for this list, named `label`, for the place at `path` (and `fragment` in it).
    fn entry(&self, label: &str, path: &str, fragment: Option<String>, depth: usize) -> Node {
        let rel = relative(&self.file, path);
        let mut href = percent_encoding::utf8_percent_encode(&rel, HREF).to_string();
        if let Some(f) = &fragment {
            href = format!("{href}#{f}");
        }
        let (open, body) = if self.ncx {
            let taken: std::collections::HashSet<String> = self
                .nodes
                .iter()
                .filter_map(|n| {
                    xml::tokenize(&format!("{}</navPoint>", n.open))
                        .ok()?
                        .first()?
                        .attr("id")
                        .map(String::from)
                })
                .collect();
            let id = (1..)
                .map(|n| format!("navPoint-toc-{n}"))
                .find(|id| !taken.contains(id))
                .unwrap_or_default();
            (
                format!("<navPoint id=\"{id}\" playOrder=\"0\">"),
                format!(
                    "<navLabel><text>{}</text></navLabel><content src=\"{}\"/>",
                    xml::escape_text(label),
                    xml::escape_attr(&href)
                ),
            )
        } else if path.is_empty() {
            // A heading over others, which opens nothing.
            (
                "<li>".to_string(),
                format!("<span>{}</span>", xml::escape_text(label)),
            )
        } else {
            (
                "<li>".to_string(),
                format!(
                    "<a href=\"{}\">{}</a>",
                    xml::escape_attr(&href),
                    xml::escape_text(label)
                ),
            )
        };
        Node {
            open,
            body,
            label: label.to_string(),
            path: path.to_string(),
            fragment,
            depth,
        }
    }

    /// The list's markup from its nodes, nested by their depths.
    fn render(&self) -> String {
        let (list, end_item) = if self.ncx {
            ("", "</navPoint>")
        } else {
            ("ol", "</li>")
        };
        let mut out = String::new();
        let mut order = 0;
        let mut k = 0;
        self.render_from(&mut k, 1, &mut out, &mut order, list, end_item);
        out.push('\n');
        out.push_str(&self.indent);
        out
    }

    fn render_from(
        &self,
        k: &mut usize,
        depth: usize,
        out: &mut String,
        order: &mut usize,
        list: &str,
        end_item: &str,
    ) {
        // Nested lists sit one step in; each entry under the list's own indent.
        let pad = |d: usize| {
            format!(
                "{}{}",
                self.indent,
                "  ".repeat(if list.is_empty() { d } else { 2 * d - 1 })
            )
        };
        while *k < self.nodes.len() && self.nodes[*k].depth == depth {
            let n = &self.nodes[*k];
            *order += 1;
            let open = if self.ncx {
                renumbered(&n.open, *order)
            } else {
                n.open.clone()
            };
            out.push_str(&format!("\n{}{open}{}", pad(depth), n.body));
            *k += 1;
            if *k < self.nodes.len() && self.nodes[*k].depth > depth {
                if !list.is_empty() {
                    out.push_str(&format!("\n{}  <{list}>", pad(depth)));
                }
                self.render_from(k, depth + 1, out, order, list, end_item);
                if !list.is_empty() {
                    out.push_str(&format!("\n{}  </{list}>", pad(depth)));
                }
                out.push_str(&format!("\n{}{end_item}", pad(depth)));
            } else {
                out.push_str(end_item);
            }
        }
    }

    /// The file with the list rewritten, checked; and for the NCX, its dtb:depth made right.
    fn written(&self) -> Result<String> {
        let mut text = xml::splice(
            &self.text,
            vec![(self.inner.0, self.inner.1, self.render())],
        );
        if self.ncx {
            let depth = self.nodes.iter().map(|n| n.depth).max().unwrap_or(1);
            if let Ok(toks) = xml::tokenize(&text)
                && let Some((_, at)) = toks
                    .iter()
                    .find(|t| {
                        t.is_start() && t.local() == "meta" && t.attr("name") == Some("dtb:depth")
                    })
                    .and_then(|t| t.attr_at("content"))
            {
                text = xml::splice(&text, vec![(at.0, at.1, depth.to_string())]);
            }
        }
        xml::check(&text).map_err(|e| {
            format!(
                "Changing the contents would break {}, so nothing was changed: {e}",
                file_name(&self.file)
            )
        })?;
        Ok(text)
    }
}

/// A `<navPoint …>` tag with its playOrder set to `n` (added when it has none).
fn renumbered(open: &str, n: usize) -> String {
    let Ok(toks) = xml::tokenize(&format!("{open}</navPoint>")) else {
        return open.to_string();
    };
    match toks.first().and_then(|t| t.attr_at("playOrder")) {
        Some((_, at)) => format!("{}{n}{}", &open[..at.0], &open[at.1..]),
        None => {
            let end = open.len() - 1;
            format!("{} playOrder=\"{n}\">", open[..end].trim_end())
        }
    }
}

/// `name`, or `name-1`, `name-2`… for the tries after the first.
fn numbered(name: &str, n: usize) -> String {
    if n == 0 {
        name.to_string()
    } else {
        format!("{name}-{n}")
    }
}

/// Depths that make a list: the first at 1, each at most one deeper than the one before.
fn normalize(nodes: &mut [Node]) {
    let mut last = 0;
    for n in nodes.iter_mut() {
        n.depth = n.depth.clamp(1, last + 1);
        last = n.depth;
    }
}

impl Book {
    fn toc_lists(&self) -> Result<Vec<List>> {
        let p = self.package()?;
        let mut lists = vec![];
        if let Some(nav) = p
            .items
            .iter()
            .find(|i| i.props.split_whitespace().any(|x| x == "nav"))
            && let Some(l) = self
                .text(&nav.path)
                .ok()
                .and_then(|t| List::nav(&nav.path, t))
        {
            lists.push(l);
        }
        let ncx = p
            .toc_id
            .as_deref()
            .and_then(|id| p.item_by_id(id))
            .or_else(|| {
                p.items
                    .iter()
                    .find(|i| i.media == "application/x-dtbncx+xml")
            });
        if let Some(ncx) = ncx
            && let Some(l) = self
                .text(&ncx.path)
                .ok()
                .and_then(|t| List::ncx(&ncx.path, t))
        {
            lists.push(l);
        }
        lists.extend(self.own_page(&p)?);
        Ok(lists)
    }

    /// The file the package's guide names as the table of contents.
    fn guide_toc(&self, p: &Package) -> Result<Option<String>> {
        Ok(xml::tokenize(&p.text)?
            .iter()
            .find(|t| t.is_start() && t.local() == "reference" && t.attr("type") == Some("toc"))
            .and_then(|t| resolve(&self.opf, t.attr("href")?)))
    }

    /// The contents page made here for an EPUB 2, kept in step with its NCX.
    fn own_page(&self, p: &Package) -> Result<Option<List>> {
        if p.version.starts_with('3') {
            return Ok(None);
        }
        Ok(self
            .guide_toc(p)?
            .and_then(|f| List::page(&f, self.text(&f).ok()?)))
    }

    /// The contents page made here with the first entry for the chapter `path` named `label`:
    /// the file, and its new text.
    pub(super) fn own_page_renamed(
        &self,
        p: &Package,
        path: &str,
        label: &str,
    ) -> Result<Option<(String, String)>> {
        let Some(mut l) = self.own_page(p)? else {
            return Ok(None);
        };
        let Some(n) = l.nodes.iter_mut().find(|n| n.path == path) else {
            return Ok(None);
        };
        n.body = n.relabeled(false, label)?;
        Ok(Some((l.file.clone(), l.written()?)))
    }

    /// The book's contents page (XHTML), if it has one: an EPUB 3's nav document; before that,
    /// the page the guide names, or one called toc. It needn't be in the reading order.
    pub fn toc_page(&self) -> Option<String> {
        let p = self.package().ok()?;
        let there = |f: &String| self.file(f).is_some();
        if p.version.starts_with('3') {
            return p
                .items
                .iter()
                .filter(|i| i.props.split_whitespace().any(|x| x == "nav"))
                .map(|i| i.path.clone())
                .find(there);
        }
        let named = |i: &Item| {
            i.media.contains("html")
                && file_name(&i.path)
                    .rsplit_once('.')
                    .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case("toc"))
        };
        let guide = self.guide_toc(&p).ok().flatten();
        guide.filter(there).or_else(|| {
            p.items
                .iter()
                .filter(|i| named(i))
                .map(|i| i.path.clone())
                .find(there)
        })
    }

    /// The NCX's entries, as labels and depths.
    #[cfg(test)]
    pub fn ncx_outline(&self) -> Vec<(String, usize)> {
        self.toc_lists()
            .unwrap()
            .into_iter()
            .find(|l| l.ncx)
            .map(|l| l.nodes.into_iter().map(|n| (n.label, n.depth)).collect())
            .unwrap_or_default()
    }

    /// The table of contents, in order: the nav's, else the NCX's.
    pub fn toc(&self) -> Result<Vec<TocEntry>> {
        Ok(self
            .toc_lists()?
            .into_iter()
            .next()
            .map(|l| {
                l.nodes
                    .into_iter()
                    .map(|n| TocEntry {
                        label: n.label,
                        path: n.path,
                        fragment: n.fragment,
                        depth: n.depth,
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Where a place is in reading order: its chapter's place in the spine, then where in the
    /// chapter its id is (0 for the chapter's start). Files out of the spine come last.
    fn reading_key(
        &self,
        spine: &[ChapterRef],
        ids: &mut HashMap<String, HashMap<String, usize>>,
        path: &str,
        fragment: Option<&str>,
    ) -> (usize, usize) {
        let Some(k) = spine.iter().position(|c| c.path == path) else {
            return (usize::MAX, 0);
        };
        let Some(f) = fragment else { return (k, 0) };
        let at = ids.entry(path.to_string()).or_insert_with(|| {
            let text = self.text(path).unwrap_or_default();
            xml::tokenize(&text)
                .map(|toks| {
                    toks.iter()
                        .filter(|t| t.is_start())
                        .filter_map(|t| t.attr("id").map(|id| (id.to_string(), t.start)))
                        .collect()
                })
                .unwrap_or_default()
        });
        (k, at.get(f).copied().unwrap_or(0))
    }

    /// Adds an entry to the contents for the place `cut` names in the chapter at `path`: its
    /// start when that's the chapter's first element, else that element, which gets an id if it
    /// has none. `label`, or else the element's text, names it; `level` places it (see `Level`).
    /// `names` are as for `move_part`.
    pub fn add_toc(
        &mut self,
        path: &str,
        cut: Cut,
        names: Option<&[String]>,
        label: &str,
        level: Level,
    ) -> Result<()> {
        self.add_entry(path, cut, names, label, level, false)
    }

    /// Adds a bookmark named `label`: an entry in the contents that opens the start of the
    /// chapter at `path`, though one does already (a book's name at its first chapter, a part's
    /// at the chapter it starts with). It goes above the entries that open that place, at their
    /// level.
    pub fn add_bookmark(&mut self, path: &str, label: &str) -> Result<()> {
        if squash(label).is_empty() {
            return Err("Type a name for the bookmark.".into());
        }
        self.add_entry(path, Cut::Block(0), None, label, Level::Chapter, true)
    }

    /// `add_toc`; `bookmark`: an entry that opens the same place as others may be added, above
    /// them.
    fn add_entry(
        &mut self,
        path: &str,
        cut: Cut,
        names: Option<&[String]>,
        label: &str,
        level: Level,
        bookmark: bool,
    ) -> Result<()> {
        let spine = self.chapters()?;
        if !spine.iter().any(|c| c.path == path) {
            return Err(format!(
                "{} isn't one of the book's chapters.",
                file_name(path)
            ));
        }
        let lists = self.toc_lists()?;
        if lists.is_empty() {
            return Err("This book has no table of contents to add to.".into());
        }
        let text = self.text(path)?;
        xml::check(&text).map_err(|e| {
            format!(
                "{} isn't valid XHTML, so nothing was added. Fix it in Source first: {e}",
                file_name(path)
            )
        })?;
        let toks = xml::tokenize(&text)?;
        let bl = blocks(&text, &toks, path)?;
        if let Some(names) = names
            && (names.len() != bl.len()
                || names
                    .iter()
                    .zip(&bl)
                    .any(|(n, b)| !n.eq_ignore_ascii_case(&b.2)))
        {
            return Err("The visual view doesn't match this chapter's XHTML here. Add the entry from the Source view.".into());
        }
        let k = cut_block(&text, &bl, cut).min(bl.len().saturating_sub(1));
        let start = bl.get(k).map(|b| b.0);
        let tok = start.and_then(|s| toks.iter().position(|t| t.start == s));
        let own = tok
            .map(|i| {
                squash(&xml::inner_text(
                    &text,
                    &toks[i + 1..xml::matching_close(&toks, i).unwrap_or(i).max(i + 1)],
                ))
            })
            .unwrap_or_default();
        let label = Some(squash(label))
            .filter(|l| !l.is_empty())
            .or_else(|| Some(own.chars().take(80).collect::<String>()).filter(|l| !l.is_empty()));
        let label = label
            .or_else(|| {
                spine
                    .iter()
                    .find(|c| c.path == path)
                    .map(|c| c.label.clone())
            })
            .unwrap_or_else(|| file_name(path).to_string());

        // The place: the chapter's start, or the element's id (given one if it has none).
        let fragment = match tok.filter(|_| k > 0) {
            None => None,
            Some(i) => Some(self.id_for(path, &text, &toks, i)?),
        };
        self.insert_entry(
            &spine,
            lists,
            (path, fragment),
            &label,
            Some(level),
            bookmark,
        )
    }

    /// Adds a bookmark named `label` at a paragraph (or heading…) in the chapter at `path`: the
    /// one that shows `words`, the `nth` (from 0) of the `of` the page shows with those words, as
    /// for `edit_words`. Its element gets an id if it has none. It goes under the chapter's own
    /// entry, beside the chapter's other bookmarks.
    pub fn add_bookmark_at(
        &mut self,
        path: &str,
        words: &str,
        nth: (usize, usize),
        label: &str,
    ) -> Result<()> {
        let label = squash(label);
        if label.is_empty() {
            return Err("Type a name for the bookmark.".into());
        }
        let text = self.text(path)?;
        xml::check(&text).map_err(|e| {
            format!(
                "{} isn't valid XHTML, so nothing was added. Fix it in Raw content first: {e}",
                file_name(path)
            )
        })?;
        let toks = xml::tokenize(&text)?;
        let (at, first) = Self::words_at(&text, &toks, words, nth).ok_or_else(|| {
            format!("This place couldn't be found in {path}. Pick another paragraph.")
        })?;
        if first {
            return self.add_bookmark(path, &label);
        }
        let spine = self.chapters()?;
        let lists = self.toc_lists()?;
        if lists.is_empty() {
            return Err("This book has no table of contents to add to.".into());
        }
        let i = super::search::block_around(&toks, at)
            .ok_or_else(|| format!("{path} has no <body>."))?;
        let id = if toks[i].local() == "body" {
            // Words straight in the body: an anchor before them.
            let id = free_id(&toks);
            let anchor = format!("<a id=\"{id}\"></a>");
            let new = xml::splice(&text, vec![(at, at, anchor)]);
            xml::check(&new)?;
            self.set_file(path, new.into_bytes());
            id
        } else {
            self.id_for(path, &text, &toks, i)?
        };
        self.insert_entry(&spine, lists, (path, Some(id)), &label, None, true)
    }

    /// Where the element with this id starts in the chapter at `path`'s XHTML.
    pub fn id_offset(&self, path: &str, id: &str) -> Option<usize> {
        let text = self.text(path).ok()?;
        let toks = xml::tokenize(&text).ok()?;
        toks.iter()
            .find(|t| t.is_start() && t.attr("id") == Some(id))
            .map(|t| t.start)
    }

    /// The id of the element that token `i` of the chapter at `path` starts, given one if it has
    /// none.
    fn id_for(&mut self, path: &str, text: &str, toks: &[Tok], i: usize) -> Result<String> {
        if let Some(id) = toks[i].attr("id") {
            return Ok(id.to_string());
        }
        let id = free_id(toks);
        let at = toks[i].start + 1 + toks[i].name.len();
        let new = xml::splice(text, vec![(at, at, format!(" id=\"{id}\""))]);
        xml::check(&new).map_err(|e| {
            format!(
                "Giving the place an id would break {}: {e}",
                file_name(path)
            )
        })?;
        self.set_file(path, new.into_bytes());
        Ok(id)
    }

    /// Puts an entry for the place `to` (a chapter, and an id in it) in each of the contents'
    /// `lists`, by reading order. `level` None: one level under the chapter's own entry.
    fn insert_entry(
        &mut self,
        spine: &[ChapterRef],
        mut lists: Vec<List>,
        (path, fragment): (&str, Option<String>),
        label: &str,
        level: Option<Level>,
        bookmark: bool,
    ) -> Result<()> {
        let mut ids = HashMap::new();
        let key = self.reading_key(spine, &mut ids, path, fragment.as_deref());
        let mut written = vec![];
        for l in &mut lists {
            if !bookmark
                && l.nodes
                    .iter()
                    .any(|n| n.path == path && n.fragment == fragment)
            {
                return Err(format!(
                    "“{label}” is in the contents already: an entry opens that place."
                ));
            }
            let keys: Vec<(usize, usize)> = l
                .nodes
                .iter()
                .map(|n| self.reading_key(spine, &mut ids, &n.path, n.fragment.as_deref()))
                .collect();
            let at = keys
                .iter()
                .position(|k| if bookmark { *k >= key } else { *k > key })
                .unwrap_or(l.nodes.len());
            let before = at.checked_sub(1).map(|i| l.nodes[i].depth);
            // A bookmark above an entry for the same place takes that entry's level.
            let same = (bookmark && keys.get(at) == Some(&key)).then(|| l.nodes[at].depth);
            let level = level.unwrap_or(match at.checked_sub(1).map(|i| &l.nodes[i]) {
                Some(n) if n.path == path && n.fragment.is_none() => Level::Subsection,
                _ => Level::Chapter,
            });
            let depth = match (level, before, same) {
                (_, _, Some(d)) => d,
                (_, None, _) => 1,
                (Level::Chapter, Some(d), _) => d,
                (Level::Section, Some(d), _) => d.saturating_sub(1).max(1),
                (Level::Subsection, Some(d), _) => d + 1,
            };
            let node = l.entry(label, path, fragment.clone(), depth);
            l.nodes.insert(at, node);
            normalize(&mut l.nodes);
            written.push((l.file.clone(), l.written()?));
        }
        for (f, t) in written {
            self.set_file(&f, t.into_bytes());
        }
        Ok(())
    }

    /// Adds an entry for every chapter the contents don't have, in reading order, and makes the
    /// contents the book lacks: its contents page, toc.xhtml (an EPUB 3's nav document; in an
    /// EPUB 2, a page its guide names), with the entries the NCX has, and an EPUB 2's NCX. The
    /// page goes among the chapters, where readers and the chapter list show it.
    /// Entries there already stay as they are. A new one goes at the level of the chapters
    /// beside it, named by `chapter_name`.
    pub fn add_chapters_to_toc(&mut self) -> Result<TocAdded> {
        let added = self.complete_toc()?;
        if added.chapters == 0 && added.page.is_none() {
            return Err("Every chapter is in the contents already.".into());
        }
        Ok(added)
    }

    /// `add_chapters_to_toc`, where contents with nothing to add aren't an error.
    pub fn complete_toc(&mut self) -> Result<TocAdded> {
        self.all_or_none(|b| {
            if b.chapters()?.is_empty() {
                return Err("This book has no chapters to list.".into());
            }
            if b.toc_lists()?.is_empty() && !b.package()?.version.starts_with('3') {
                b.make_ncx()?;
            }
            let page = match b.toc_page() {
                Some(page) => page,
                None => b.make_toc_page()?,
            };
            let chapters = b.list_chapters(None)?;
            let page = b.put_in_order(&page)?.then_some(page);
            Ok(TocAdded { chapters, page })
        })
    }

    /// Adds the chapters that aren't in each of the contents' lists, or of them only the chapter
    /// `only.0`, named `only.1`. Gives how many there were.
    fn list_chapters(&mut self, only: Option<(&str, &str)>) -> Result<usize> {
        let p = self.package()?;
        // The contents page doesn't list itself.
        let own = self.toc_page();
        let mut spine = self.chapters()?;
        spine.retain(|c| Some(&c.path) != own.as_ref());
        let mut lists = self.toc_lists()?;
        if lists.is_empty() {
            return Err(
                "The book's contents file has no list that can be read, so nothing was added."
                    .into(),
            );
        }
        let place: HashMap<&str, usize> = spine
            .iter()
            .enumerate()
            .rev()
            .map(|(k, c)| (c.path.as_str(), k))
            .collect();
        let named = self.toc_labels(&p);
        let title = self.meta().map(|m| squash(&m.title)).unwrap_or_default();
        let mut names: HashMap<&str, String> = HashMap::new();
        let mut written = vec![];
        for l in &mut lists {
            // The level of the last chapter passed: its first entry's.
            let mut beside = 1;
            for (k, c) in spine.iter().enumerate() {
                if let Some(n) = l.nodes.iter().find(|n| n.path == c.path) {
                    beside = n.depth;
                    continue;
                }
                if only.is_some_and(|o| o.0 != c.path) {
                    continue;
                }
                let at = l
                    .nodes
                    .iter()
                    .rposition(|n| place.get(n.path.as_str()).is_some_and(|&x| x < k))
                    .map_or(0, |i| i + 1);
                // Between a part and the first of its chapters listed, it's one of them.
                let next = l
                    .nodes
                    .get(at)
                    .filter(|n| place.contains_key(n.path.as_str()))
                    .map_or(1, |n| n.depth);
                let name = names.entry(&c.path).or_insert_with(|| {
                    if let Some((_, name)) = only {
                        return name.to_string();
                    }
                    named
                        .get(&c.path)
                        .cloned()
                        .unwrap_or_else(|| self.chapter_name(c, &title))
                });
                let node = l.entry(name, &c.path, None, beside.max(next));
                l.nodes.insert(at, node);
            }
            if l.nodes.iter().any(|n| names.contains_key(n.path.as_str())) {
                normalize(&mut l.nodes);
                written.push((l.file.clone(), l.written()?));
            }
        }
        let added = names.len();
        for (f, t) in written {
            self.set_file(&f, t.into_bytes());
        }
        Ok(added)
    }

    /// Adds an empty chapter called `title` after the chapter at `after`, in the reading order
    /// and, when the book has contents, in them at that chapter's level. It's in the same folder
    /// with the same style sheets, so it looks like the chapters beside it. Gives its path.
    pub fn add_chapter(&mut self, after: &str, title: &str) -> Result<String> {
        let title = squash(title);
        if title.is_empty() {
            return Err("Type a name for the chapter.".into());
        }
        self.all_or_none(|b| {
            let p = b.package()?;
            let beside = p
                .items
                .iter()
                .find(|i| i.path == after && p.spine.contains(&i.id))
                .ok_or_else(|| format!("{} isn't one of the book's chapters.", file_name(after)))?;
            let path = (1..)
                .map(|n| format!("{}chapter-{n}.xhtml", dir_of(after)))
                .find(|f| b.file(f).is_none() && p.items.iter().all(|i| i.path != *f))
                .unwrap_or_default();
            b.set_file(&path, b.empty_chapter(&p, after, &title).into_bytes());

            let (item, id) =
                b.listing(&p, &path, "chapter", "media-type=\"application/xhtml+xml\"");
            let toks = xml::tokenize(&p.text)?;
            let k = toks
                .iter()
                .position(|t| {
                    t.is_start() && t.local() == "itemref" && t.attr("idref") == Some(&beside.id)
                })
                .ok_or("The package file has no reading order (<spine>).")?;
            let end = match toks[k].kind {
                Kind::Open => toks[xml::matching_close(&toks, k).unwrap_or(k)].end,
                _ => toks[k].end,
            };
            let entry = format!("\n{}<itemref idref=\"{id}\"/>", p.indent_of(toks[k].start));
            b.change_package(&p, vec![item, (end, end, entry)])?;
            if !b.toc_lists()?.is_empty() {
                b.list_chapters(Some((&path, &title)))?;
            }
            Ok(path)
        })
    }

    /// A chapter's XHTML with only its heading, `title`, and the language and style sheets of the
    /// chapter at `like`.
    fn empty_chapter(&self, p: &Package, like: &str, title: &str) -> String {
        let text = self.text(like).unwrap_or_default();
        let toks = xml::tokenize(&text).unwrap_or_default();
        let lang = toks
            .iter()
            .find(|t| t.is_start() && t.local() == "html")
            .and_then(|t| t.attr("xml:lang").or_else(|| t.attr("lang")))
            .map(|l| format!(" xml:lang=\"{}\"", xml::escape_attr(l)))
            .unwrap_or_default();
        let styles: String = toks
            .iter()
            .filter(|t| {
                t.is_start()
                    && t.local() == "link"
                    && t.attr("rel")
                        .is_some_and(|r| r.eq_ignore_ascii_case("stylesheet"))
            })
            .filter_map(|t| t.attr("href"))
            .map(|h| {
                format!(
                    "\n  <link rel=\"stylesheet\" type=\"text/css\" href=\"{}\"/>",
                    xml::escape_attr(h)
                )
            })
            .collect();
        let doctype = if p.version.starts_with('3') {
            "<!DOCTYPE html>"
        } else {
            "<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.1//EN\" \"http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd\">"
        };
        let title = xml::escape_text(title);
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
{doctype}
<html xmlns="http://www.w3.org/1999/xhtml"{lang}>
<head>
  <title>{title}</title>{styles}
</head>
<body>
  <h1>{title}</h1>
  <p></p>
</body>
</html>
"#
        )
    }

    /// What to call a chapter the contents don't name: its first heading's words, else its
    /// `<title>` (unless that's the book's, as many books give every chapter), else its file's
    /// name.
    fn chapter_name(&self, c: &ChapterRef, book_title: &str) -> String {
        let own = || {
            let text = self.text(&c.path).ok()?;
            let toks = xml::tokenize(&text).ok()?;
            let words = |is: &dyn Fn(&str) -> bool| {
                (0..toks.len())
                    .filter(|&k| toks[k].kind == Kind::Open && is(toks[k].local()))
                    .filter_map(|k| {
                        let end = xml::matching_close(&toks, k)?;
                        let s = squash(&xml::inner_text(&text, &toks[k + 1..end]));
                        Some(s.chars().take(80).collect::<String>())
                    })
                    .find(|s| !s.is_empty())
            };
            words(&|n| matches!(n, "h1" | "h2" | "h3" | "h4" | "h5" | "h6"))
                .or_else(|| words(&|n| n == "title").filter(|t| t != book_title))
        };
        let file = file_name(&c.path);
        // "Table of contents", say: the chapter list names it better than its file does.
        if c.label != file {
            return c.label.clone();
        }
        own().unwrap_or_else(|| {
            file.rsplit_once('.')
                .map_or(file, |(stem, _)| stem)
                .to_string()
        })
    }

    /// A name in the package's folder that no file has: `toc.xhtml`, else `toc-1.xhtml`…
    fn free_name(&self, p: &Package, stem: &str, ext: &str) -> String {
        (0..)
            .map(|n| format!("{}{}.{ext}", dir_of(&self.opf), numbered(stem, n)))
            .find(|f| self.file(f).is_none() && p.items.iter().all(|i| i.path != *f))
            .unwrap_or_default()
    }

    /// The change to the package document that lists the file `path` in its manifest, and the
    /// id it's listed by.
    fn listing(
        &self,
        p: &Package,
        path: &str,
        id: &str,
        rest: &str,
    ) -> ((usize, usize, String), String) {
        let id = (0..)
            .map(|n| numbered(id, n))
            .find(|id| p.item_by_id(id).is_none() && !p.text.contains(&format!("\"{id}\"")))
            .unwrap_or_default();
        let href = xml::escape_attr(&relative(&self.opf, path));
        let item = format!("<item id=\"{id}\" href=\"{href}\" {rest}/>");
        let edit = match p.items.last() {
            Some(i) if i.tok.kind == Kind::Empty => (
                i.tok.end,
                i.tok.end,
                format!("\n{}{item}", p.indent_of(i.tok.start)),
            ),
            _ => (p.manifest_close, p.manifest_close, format!("{item}\n")),
        };
        (edit, id)
    }

    fn change_package(&mut self, p: &Package, edits: Vec<(usize, usize, String)>) -> Result<()> {
        let opf = xml::splice(&p.text, edits);
        xml::check(&opf)
            .map_err(|e| format!("Adding the contents would break the package file: {e}"))?;
        let path = self.opf.clone();
        self.set_file(&path, opf.into_bytes());
        Ok(())
    }

    /// Makes an empty NCX, listed in the package document (when it wasn't: only its file was
    /// missing).
    fn make_ncx(&mut self) -> Result<()> {
        let p = self.package()?;
        let listed = p.items.iter().find(|i| i.media == NCX);
        let path = match listed {
            Some(i) if self.file(&i.path).is_some() => {
                return Err(format!(
                    "The book's contents file, {}, has no list that can be read, \
                     so nothing was added.",
                    file_name(&i.path)
                ));
            }
            Some(i) if !i.path.is_empty() => i.path.clone(),
            _ => {
                let path = self.free_name(&p, "toc", "ncx");
                let (item, id) = self.listing(&p, &path, "ncx", &format!("media-type=\"{NCX}\""));
                let mut edits = vec![item];
                // An EPUB 2 reader finds the NCX by the spine's toc.
                let toks = xml::tokenize(&p.text)?;
                if let Some(t) = toks.iter().find(|t| t.is_start() && t.local() == "spine") {
                    edits.push(match t.attr_at("toc") {
                        Some((_, at)) => (at.0, at.1, id),
                        None => {
                            let at = t.start + 1 + t.name.len();
                            (at, at, format!(" toc=\"{id}\""))
                        }
                    });
                }
                self.change_package(&p, edits)?;
                path
            }
        };
        let meta = self.meta()?;
        let text = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <head>
    <meta name="dtb:uid" content="{}"/>
    <meta name="dtb:depth" content="1"/>
    <meta name="dtb:totalPageCount" content="0"/>
    <meta name="dtb:maxPageNumber" content="0"/>
  </head>
  <docTitle><text>{}</text></docTitle>
  <navMap></navMap>
</ncx>
"#,
            xml::escape_attr(&meta.identifier),
            xml::escape_text(&meta.title)
        );
        self.set_file(&path, text.into_bytes());
        Ok(())
    }

    /// Makes the contents page with the entries the NCX has (none, when there's no NCX), and
    /// lists it in the package document: as an EPUB 3's nav document, or in an EPUB 2's guide.
    /// Gives its path.
    fn make_toc_page(&mut self) -> Result<String> {
        const XHTML: &str = "media-type=\"application/xhtml+xml\"";
        let p = self.package()?;
        let nav = p.version.starts_with('3');
        let from = self.toc_lists()?.into_iter().next();
        let listed = p
            .items
            .iter()
            .find(|i| nav && !i.path.is_empty() && i.props.split_whitespace().any(|x| x == "nav"));
        let path = if let Some(i) = listed {
            i.path.clone()
        } else {
            let path = self.free_name(&p, "toc", "xhtml");
            let rest = if nav {
                format!("{XHTML} properties=\"nav\"")
            } else {
                XHTML.to_string()
            };
            let mut edits = vec![self.listing(&p, &path, "toc-page", &rest).0];
            if !nav {
                edits.extend(self.guide_edit(&p, &path)?);
            }
            self.change_package(&p, edits)?;
            path
        };
        let text = if nav {
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head>
  <title>Contents</title>
</head>
<body>
  <nav epub:type="toc">
    <h1>Contents</h1>
    <ol></ol>
  </nav>
</body>
</html>
"#
            .to_string()
        } else {
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd">
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
  <title>Contents</title>
</head>
<body>
  <div id="{PAGE_ID}">
    <h1>Contents</h1>
    <ol></ol>
  </div>
</body>
</html>
"#
            )
        };
        let list = if nav {
            List::nav(&path, text)
        } else {
            List::page(&path, text)
        };
        let mut list = list.ok_or("Can't make the table of contents.")?;
        for n in from.iter().flat_map(|l| &l.nodes) {
            let node = list.entry(&n.label, &n.path, n.fragment.clone(), n.depth);
            list.nodes.push(node);
        }
        normalize(&mut list.nodes);
        // A list with no entry yet gets the chapters next.
        let text = list.written()?;
        self.set_file(&path, text.into_bytes());
        Ok(path)
    }

    /// Puts the contents page `path` in the reading order, after the cover and title page the
    /// book opens with. False when it's there already.
    fn put_in_order(&mut self, path: &str) -> Result<bool> {
        let p = self.package()?;
        let mut edits = vec![];
        let id = match p.items.iter().find(|i| i.path == path) {
            Some(i) if p.spine.contains(&i.id) => return Ok(false),
            Some(i) => i.id.clone(),
            // A guide can name a page the manifest lacks.
            None => {
                let (edit, id) =
                    self.listing(&p, path, "toc-page", "media-type=\"application/xhtml+xml\"");
                edits.push(edit);
                id
            }
        };
        let opens = |t: &Tok| {
            let Some(i) = t.attr("idref").and_then(|id| p.item_by_id(id)) else {
                return false;
            };
            let name = file_name(&i.path);
            let stem: String = name
                .rsplit_once('.')
                .map_or(name, |(s, _)| s)
                .chars()
                .filter(|c| c.is_alphabetic())
                .collect();
            matches!(
                stem.to_lowercase().as_str(),
                "cover" | "coverpage" | "title" | "titlepage"
            )
        };
        let toks = xml::tokenize(&p.text)?;
        let first = toks
            .iter()
            .find(|t| t.is_start() && t.local() == "itemref" && !opens(t));
        let entry = format!("<itemref idref=\"{}\"/>", xml::escape_attr(&id));
        edits.push(match first {
            Some(t) => (
                t.start,
                t.start,
                format!("{entry}\n{}", p.indent_of(t.start)),
            ),
            None => {
                let close = toks
                    .iter()
                    .find(|t| t.kind == Kind::Close && t.local() == "spine")
                    .ok_or("The package file has no reading order (<spine>).")?;
                (close.start, close.start, format!("{entry}\n"))
            }
        });
        self.change_package(&p, edits)?;
        Ok(true)
    }

    /// The change that names `path` as the contents in the package's guide, made after the
    /// spine when there's none.
    fn guide_edit(&self, p: &Package, path: &str) -> Result<Vec<(usize, usize, String)>> {
        let toks = xml::tokenize(&p.text)?;
        let href = xml::escape_attr(&relative(&self.opf, path));
        let entry = format!("<reference type=\"toc\" title=\"Contents\" href=\"{href}\"/>");
        // One whose file is gone names this one now.
        if let Some((_, at)) = toks
            .iter()
            .find(|t| t.is_start() && t.local() == "reference" && t.attr("type") == Some("toc"))
            .and_then(|t| t.attr_at("href"))
        {
            return Ok(vec![(at.0, at.1, href)]);
        }
        let find = |kind: Kind, name: &str| {
            toks.iter()
                .find(|t| t.kind == kind && t.local() == name)
                .map(|t| (t.start, t.end))
        };
        if let Some((_, at)) = find(Kind::Open, "guide") {
            return Ok(vec![(at, at, format!("\n    {entry}"))]);
        }
        let guide = format!("<guide>\n    {entry}\n  </guide>");
        if let Some((a, b)) = find(Kind::Empty, "guide") {
            return Ok(vec![(a, b, guide)]);
        }
        // The guide comes last in the package, after the tours an old book may have.
        let after = find(Kind::Close, "tours")
            .or_else(|| find(Kind::Close, "spine"))
            .ok_or("The package file has no reading order (<spine>).")?
            .1;
        Ok(vec![(after, after, format!("\n  {guide}"))])
    }

    /// Takes the contents' entry `index` (as `toc` lists them) out, from the nav and the NCX:
    /// what opens the same place there. What was under it moves up to take its place.
    pub fn remove_toc(&mut self, index: usize) -> Result<()> {
        let (entry, nth) = self.toc_entry(index)?;
        let mut written = vec![];
        for (mut l, k) in self.lists_with(&entry, nth)? {
            let depth = l.nodes[k].depth;
            l.nodes.remove(k);
            // Its children come up a level, so they stay together where it was.
            for n in l.nodes[k..].iter_mut().take_while(|n| n.depth > depth) {
                n.depth -= 1;
            }
            normalize(&mut l.nodes);
            written.push((l.file.clone(), l.written()?));
        }
        for (f, t) in written {
            self.set_file(&f, t.into_bytes());
        }
        Ok(())
    }
}

impl Node {
    /// Its body with the label `label`: the nav's `<a>`/`<span>` keeps its start tag, and the
    /// NCX's `<text>` its own; only what's inside changes.
    fn relabeled(&self, ncx: bool, label: &str) -> Result<String> {
        let toks = xml::tokenize(&self.body)?;
        let open = toks
            .iter()
            .position(|t| t.kind == Kind::Open && (!ncx || t.local() == "text"))
            .ok_or("This entry has no label to change. Change it in Source.")?;
        let close =
            xml::matching_close(&toks, open).ok_or("This entry's label is never closed.")?;
        Ok(xml::splice(
            &self.body,
            vec![(toks[open].end, toks[close].start, xml::escape_text(label))],
        ))
    }
}

/// The entries from `k` on that sit under entry `k` (deeper than it, until one isn't), and it.
fn subtree(nodes: &[Node], k: usize) -> std::ops::Range<usize> {
    let d = nodes[k].depth;
    let n = nodes[k + 1..].iter().take_while(|n| n.depth > d).count();
    k..k + 1 + n
}

impl Book {
    /// The list entry that opens the place `entry` opens, in each list (nav, NCX), with the list.
    /// The lists with the entry, and where it is in each: the `nth` of the entries for the same
    /// place, as two bookmarks at one chapter are told apart.
    fn lists_with(&self, entry: &TocEntry, nth: usize) -> Result<Vec<(List, usize)>> {
        Ok(self
            .toc_lists()?
            .into_iter()
            .filter_map(|l| {
                let k = l
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| n.path == entry.path && n.fragment == entry.fragment)
                    .nth(nth)?
                    .0;
                Some((l, k))
            })
            .collect())
    }

    /// Entry `index` of the contents, and how many entries before it are for the same place.
    fn toc_entry(&self, index: usize) -> Result<(TocEntry, usize)> {
        let toc = self.toc()?;
        let entry = toc
            .get(index)
            .cloned()
            .ok_or("That entry is no longer in the contents.")?;
        let nth = toc[..index]
            .iter()
            .filter(|e| e.path == entry.path && e.fragment == entry.fragment)
            .count();
        Ok((entry, nth))
    }

    fn write_lists(&mut self, lists: Vec<List>) -> Result<()> {
        let mut written = vec![];
        for mut l in lists {
            normalize(&mut l.nodes);
            written.push((l.file.clone(), l.written()?));
        }
        for (f, t) in written {
            self.set_file(&f, t.into_bytes());
        }
        Ok(())
    }

    /// Moves the contents' entry `index`, with the entries under it, a level in (under the
    /// entry before it) or, with `inward` false, a level out. Moving out, the entries after it
    /// at its old level come under it, as in an outline.
    pub fn shift_toc(&mut self, index: usize, inward: bool) -> Result<()> {
        let (entry, nth) = self.toc_entry(index)?;
        let mut lists = vec![];
        for (mut l, k) in self.lists_with(&entry, nth)? {
            let d = l.nodes[k].depth;
            if inward {
                let Some(before) = k.checked_sub(1).map(|b| l.nodes[b].depth) else {
                    return Err(format!(
                        "“{}” is the first entry, so there's nothing to put it under.",
                        entry.label
                    ));
                };
                if before < d {
                    return Err(format!(
                        "“{}” is already under the entry before it.",
                        entry.label
                    ));
                }
                let under = subtree(&l.nodes, k);
                for n in &mut l.nodes[under] {
                    n.depth += 1;
                }
            } else {
                if d == 1 {
                    return Err(format!("“{}” is at the outer level already.", entry.label));
                }
                let under = subtree(&l.nodes, k);
                for n in &mut l.nodes[under] {
                    n.depth -= 1;
                }
            }
            lists.push(l);
        }
        self.write_lists(lists)
    }

    /// Gives the contents' entry `index` the label `label`, in the nav and the NCX.
    pub fn rename_toc(&mut self, index: usize, label: &str) -> Result<()> {
        let label = squash(label);
        if label.is_empty() {
            return Err("Type a name for the entry.".into());
        }
        let (entry, nth) = self.toc_entry(index)?;
        let mut lists = vec![];
        for (mut l, k) in self.lists_with(&entry, nth)? {
            let body = l.nodes[k].relabeled(l.ncx, &label)?;
            l.nodes[k].body = body;
            l.nodes[k].label = label.clone();
            lists.push(l);
        }
        self.write_lists(lists)
    }

    /// Moves chapter `path` one place earlier in reading order (`later`: one place later), past
    /// the chapter beside it, in the spine; its entries in the contents move with it.
    pub fn move_chapter(&mut self, path: &str, later: bool) -> Result<()> {
        let spine = self.chapters()?;
        let at = spine
            .iter()
            .position(|c| c.path == path)
            .ok_or_else(|| format!("{} isn't one of the book's chapters.", file_name(path)))?;
        let other = if later {
            at + 1
        } else {
            at.checked_sub(1)
                .ok_or("This is the first chapter already.")?
        };
        let Some(other) = spine.get(other) else {
            return Err("This is the last chapter already.".into());
        };

        // The spine: the two <itemref> tags change places, each keeping its own bytes.
        let p = self.package()?;
        let id_of = |path: &str| {
            p.items
                .iter()
                .find(|i| i.path == path)
                .map(|i| i.id.clone())
        };
        let (a, b) = (id_of(path), id_of(&other.path));
        let toks = xml::tokenize(&p.text)?;
        let mut in_spine = false;
        let mut refs: HashMap<String, (usize, usize)> = HashMap::new();
        for t in &toks {
            match (t.kind, t.local()) {
                (Kind::Open, "spine") => in_spine = true,
                (Kind::Close, "spine") => in_spine = false,
                (Kind::Open | Kind::Empty, "itemref") if in_spine => {
                    if let Some(id) = t.attr("idref") {
                        refs.entry(id.to_string()).or_insert((t.start, t.end));
                    }
                }
                _ => {}
            }
        }
        let (Some(ra), Some(rb)) = (
            a.and_then(|a| refs.get(&a).copied()),
            b.and_then(|b| refs.get(&b).copied()),
        ) else {
            return Err("The chapter isn't in the book's reading order (its spine).".into());
        };
        let tag = |r: (usize, usize)| p.text[r.0..r.1].to_string();
        let opf = xml::splice(&p.text, vec![(ra.0, ra.1, tag(rb)), (rb.0, rb.1, tag(ra))]);
        xml::check(&opf)
            .map_err(|e| format!("Moving the chapter would break the package file: {e}"))?;

        // The contents: the chapter's entries come out and go back after the last entry before
        // its new place in reading order, so they follow it. Entries for files outside the
        // reading order stay where they are.
        let mut order = spine.clone();
        order.swap(at, if later { at + 1 } else { at - 1 });
        let mut ids = HashMap::new();
        let mut lists = vec![];
        for mut l in self.toc_lists()? {
            if !l.nodes.iter().any(|n| n.path == path) {
                continue;
            }
            let (mine, mut nodes): (Vec<Node>, Vec<Node>) =
                l.nodes.into_iter().partition(|n| n.path == path);
            let first = self.reading_key(&order, &mut ids, path, None);
            let keys: Vec<(usize, usize)> = nodes
                .iter()
                .map(|n| self.reading_key(&order, &mut ids, &n.path, n.fragment.as_deref()))
                .collect();
            let at = keys
                .iter()
                .rposition(|k| k.0 != usize::MAX && *k < first)
                .map_or_else(
                    || keys.iter().position(|k| k.0 != usize::MAX).unwrap_or(0),
                    |k| k + 1,
                );
            let tail = nodes.split_off(at);
            nodes.extend(mine);
            nodes.extend(tail);
            l.nodes = nodes;
            normalize(&mut l.nodes);
            lists.push((l.file.clone(), l.written()?));
        }
        let opf_path = self.opf.clone();
        self.set_file(&opf_path, opf.into_bytes());
        for (f, t) in lists {
            self.set_file(&f, t.into_bytes());
        }
        Ok(())
    }
}

impl Book {
    /// Takes chapter `path` out of the book: its file, its place in the manifest and the spine,
    /// and its entries in the contents (entries under one of them that point elsewhere move up a
    /// level). Links to it from other chapters are left as they are, for Check to list.
    pub fn remove_chapter(&mut self, path: &str) -> Result<()> {
        let spine = self.chapters()?;
        if !spine.iter().any(|c| c.path == path) {
            return Err(format!(
                "{} isn't one of the book's chapters.",
                file_name(path)
            ));
        }
        if spine.len() < 2 {
            return Err("This is the book's only chapter, and a book needs one.".into());
        }
        let p = self.package()?;
        let item = p
            .items
            .iter()
            .find(|i| i.path == path)
            .ok_or_else(|| format!("{} isn't in the package file.", file_name(path)))?;
        if item.props.split_whitespace().any(|w| w == "nav") {
            return Err("This chapter is the book's table of contents, so it stays.".into());
        }
        let toks = xml::tokenize(&p.text)?;
        let mut cuts = vec![whole_line(&p.text, item.tok.start, item.tok.end)];
        let mut in_spine = false;
        for t in &toks {
            match (t.kind, t.local()) {
                (Kind::Open, "spine") => in_spine = true,
                (Kind::Close, "spine") => in_spine = false,
                (Kind::Empty, "itemref") if in_spine && t.attr("idref") == Some(&item.id) => {
                    cuts.push(whole_line(&p.text, t.start, t.end));
                }
                _ => {}
            }
        }
        let opf = xml::splice(
            &p.text,
            cuts.into_iter()
                .map(|(a, b)| (a, b, String::new()))
                .collect(),
        );
        xml::check(&opf)
            .map_err(|e| format!("Removing the chapter would break the package file: {e}"))?;

        let mut lists = vec![];
        for mut l in self.toc_lists()? {
            if !l.nodes.iter().any(|n| n.path == path) {
                continue;
            }
            let mut k = 0;
            while k < l.nodes.len() {
                if l.nodes[k].path != path {
                    k += 1;
                    continue;
                }
                let depth = l.nodes[k].depth;
                l.nodes.remove(k);
                for n in l.nodes[k..].iter_mut().take_while(|n| n.depth > depth) {
                    n.depth -= 1;
                }
            }
            normalize(&mut l.nodes);
            lists.push((l.file.clone(), l.written()?));
        }
        let opf_path = self.opf.clone();
        self.set_file(&opf_path, opf.into_bytes());
        for (f, t) in lists {
            self.set_file(&f, t.into_bytes());
        }
        self.files.retain(|(n, _)| n != path);
        Ok(())
    }
}

/// The tag from `start` to `end`, with the indent before it and the line break after it when
/// it's alone on its line, so taking it out leaves no empty line.
pub(super) fn whole_line(text: &str, start: usize, end: usize) -> (usize, usize) {
    let b = text.as_bytes();
    let mut a = start;
    while a > 0 && matches!(b[a - 1], b' ' | b'\t') {
        a -= 1;
    }
    let alone = a == 0 || b[a - 1] == b'\n';
    let mut e = end;
    while e < b.len() && matches!(b[e], b' ' | b'\t' | b'\r') {
        e += 1;
    }
    if alone && e < b.len() && b[e] == b'\n' {
        (a, e + 1)
    } else {
        (start, end)
    }
}

/// Characters written as %xx in an address made here.
const HREF: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

/// A row of a book's contents as an editor lists them: a chapter (with its own entry in the table
/// of contents, the one its name comes from, when it has one), or another entry of the contents.
#[derive(Clone, Debug, PartialEq)]
pub enum ContentsRow {
    Chapter { at: usize, entry: Option<usize> },
    Entry(usize),
}

/// The rows: the chapters in reading order, each followed by the other entries of the contents
/// that point into it, in the contents' order; then any entries that point to no chapter. A
/// chapter's own entry is its first.
pub fn contents_rows(chapters: &[ChapterRef], toc: &[TocEntry]) -> Vec<ContentsRow> {
    // Each chapter's entries, looked up: this is done at every draw of the contents.
    let mut of: HashMap<&str, Vec<usize>> = HashMap::new();
    for (k, e) in toc.iter().enumerate() {
        of.entry(&e.path).or_default().push(k);
    }
    let mut used = vec![false; toc.len()];
    let mut out = vec![];
    for (at, c) in chapters.iter().enumerate() {
        let entries = of.get(c.path.as_str()).map_or(&[][..], |v| v);
        let entry = entries.first().copied();
        if let Some(k) = entry {
            used[k] = true;
        }
        out.push(ContentsRow::Chapter { at, entry });
        for &k in entries {
            if !used[k] {
                used[k] = true;
                out.push(ContentsRow::Entry(k));
            }
        }
    }
    out.extend((0..toc.len()).filter(|&k| !used[k]).map(ContentsRow::Entry));
    out
}

#[cfg(test)]
mod rows_tests {
    use super::*;

    #[test]
    fn entries_follow_their_chapter() {
        let ch = |p: &str| ChapterRef {
            path: p.into(),
            label: String::new(),
            depth: 1,
        };
        let e = |p: &str| TocEntry {
            label: p.into(),
            path: p.into(),
            fragment: None,
            depth: 1,
        };
        let rows = contents_rows(&[ch("a"), ch("b")], &[e("b"), e("a"), e("b"), e("x")]);
        assert_eq!(
            rows,
            vec![
                ContentsRow::Chapter {
                    at: 0,
                    entry: Some(1)
                },
                ContentsRow::Chapter {
                    at: 1,
                    entry: Some(0)
                },
                ContentsRow::Entry(2),
                ContentsRow::Entry(3),
            ]
        );
    }
}
