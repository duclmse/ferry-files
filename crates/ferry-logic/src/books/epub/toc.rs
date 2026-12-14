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
        let end = xml::matching_close(&toks, nav)?;
        let ol = (nav + 1..end).find(|&k| toks[k].kind == Kind::Open && toks[k].local() == "ol")?;
        let ol_end = xml::matching_close(&toks, ol)?;
        let mut nodes = vec![];
        Self::nav_items(file, &text, &toks, ol, ol_end, 1, &mut nodes);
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
            if let Ok(toks) = xml::tokenize(&text) {
                if let Some((_, at)) = toks
                    .iter()
                    .find(|t| {
                        t.is_start() && t.local() == "meta" && t.attr("name") == Some("dtb:depth")
                    })
                    .and_then(|t| t.attr_at("content"))
                {
                    text = xml::splice(&text, vec![(at.0, at.1, depth.to_string())]);
                }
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
        {
            if let Some(l) = self
                .text(&nav.path)
                .ok()
                .and_then(|t| List::nav(&nav.path, t))
            {
                lists.push(l);
            }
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
        if let Some(ncx) = ncx {
            if let Some(l) = self
                .text(&ncx.path)
                .ok()
                .and_then(|t| List::ncx(&ncx.path, t))
            {
                lists.push(l);
            }
        }
        Ok(lists)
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
        let mut lists = self.toc_lists()?;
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
        if let Some(names) = names {
            if names.len() != bl.len()
                || names
                    .iter()
                    .zip(&bl)
                    .any(|(n, b)| !n.eq_ignore_ascii_case(&b.2))
            {
                return Err("The visual view doesn't match this chapter's XHTML here. Add the entry from the Source view.".into());
            }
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
        let mut chapter = None;
        let fragment = match tok.filter(|_| k > 0) {
            None => None,
            Some(i) => match toks[i].attr("id") {
                Some(id) => Some(id.to_string()),
                None => {
                    let taken: std::collections::HashSet<&str> =
                        toks.iter().filter_map(|t| t.attr("id")).collect();
                    let id = (1..)
                        .map(|n| format!("toc-{n}"))
                        .find(|id| !taken.contains(id.as_str()))
                        .unwrap_or_default();
                    let at = toks[i].start + 1 + toks[i].name.len();
                    let new = xml::splice(&text, vec![(at, at, format!(" id=\"{id}\""))]);
                    xml::check(&new).map_err(|e| {
                        format!(
                            "Giving the place an id would break {}: {e}",
                            file_name(path)
                        )
                    })?;
                    chapter = Some(new);
                    Some(id)
                }
            },
        };
        if let Some(new) = &chapter {
            // Its new id counts for the order below.
            self.set_file(path, new.clone().into_bytes());
        }

        let mut ids = HashMap::new();
        let key = self.reading_key(&spine, &mut ids, path, fragment.as_deref());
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
                .map(|n| self.reading_key(&spine, &mut ids, &n.path, n.fragment.as_deref()))
                .collect();
            let at = keys
                .iter()
                .position(|k| if bookmark { *k >= key } else { *k > key })
                .unwrap_or(l.nodes.len());
            let before = at.checked_sub(1).map(|i| l.nodes[i].depth);
            // A bookmark above an entry for the same place takes that entry's level.
            let same = (bookmark && keys.get(at) == Some(&key)).then(|| l.nodes[at].depth);
            let depth = match (level, before, same) {
                (_, _, Some(d)) => d,
                (_, None, _) => 1,
                (Level::Chapter, Some(d), _) => d,
                (Level::Section, Some(d), _) => d.saturating_sub(1).max(1),
                (Level::Subsection, Some(d), _) => d + 1,
            };
            let href = {
                let rel = relative(&l.file, path);
                let rel: String = percent_encoding::utf8_percent_encode(&rel, HREF).to_string();
                match &fragment {
                    Some(f) => format!("{rel}#{f}"),
                    None => rel,
                }
            };
            let node = if l.ncx {
                let taken: std::collections::HashSet<String> = l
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
                Node {
                    open: format!("<navPoint id=\"{id}\" playOrder=\"0\">"),
                    body: format!(
                        "<navLabel><text>{}</text></navLabel><content src=\"{}\"/>",
                        xml::escape_text(&label),
                        xml::escape_attr(&href)
                    ),
                    label: label.clone(),
                    path: path.to_string(),
                    fragment: fragment.clone(),
                    depth,
                }
            } else {
                Node {
                    open: "<li>".into(),
                    body: format!(
                        "<a href=\"{}\">{}</a>",
                        xml::escape_attr(&href),
                        xml::escape_text(&label)
                    ),
                    label: label.clone(),
                    path: path.to_string(),
                    fragment: fragment.clone(),
                    depth,
                }
            };
            l.nodes.insert(at, node);
            normalize(&mut l.nodes);
            written.push((l.file.clone(), l.written()?));
        }
        for (f, t) in written {
            self.set_file(&f, t.into_bytes());
        }
        Ok(())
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
fn whole_line(text: &str, start: usize, end: usize) -> (usize, usize) {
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
    let mut used = vec![false; toc.len()];
    let mut out = vec![];
    for (at, c) in chapters.iter().enumerate() {
        let entry = toc.iter().position(|e| e.path == c.path);
        if let Some(k) = entry {
            used[k] = true;
        }
        out.push(ContentsRow::Chapter { at, entry });
        for (k, e) in toc.iter().enumerate() {
            if e.path == c.path && !used[k] {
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
