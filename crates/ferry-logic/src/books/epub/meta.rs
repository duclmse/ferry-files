//! Book info, chapters, cover and stats.

use super::toc::whole_line;
use super::*;

impl Book {
    pub fn meta(&self) -> Result<Meta> {
        let p = self.package()?;
        let first = |l: &str| p.dc(l).first().map(|e| e.text.clone()).unwrap_or_default();
        let all = |l: &str| p.dc(l).iter().map(|e| e.text.clone()).collect();
        let ids = p.dc("identifier");
        let identifier = ids
            .iter()
            .find(|e| e.attr("id") == Some(&p.unique_id))
            .or(ids.first())
            .map(|e| e.text.clone());
        Ok(Meta {
            title: first("title"),
            creators: all("creator"),
            language: first("language"),
            publisher: first("publisher"),
            date: first("date"),
            identifier: identifier.unwrap_or_default(),
            subjects: all("subject"),
            description: first("description"),
        })
    }

    pub fn set_meta(&mut self, m: &Meta) -> Result<()> {
        let clean = |v: &[String]| {
            v.iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        };
        let one = |s: &str| clean(&[s.to_string()]);
        for (v, what) in [
            (&m.title, "a title"),
            (&m.language, "a language"),
            (&m.identifier, "an identifier"),
        ] {
            if v.trim().is_empty() {
                return Err(format!("The book needs {what}."));
            }
        }
        let p = self.package()?;
        let mut edits: Vec<(usize, usize, String)> = vec![];
        let mut inserts: BTreeMap<usize, String> = BTreeMap::new();
        let at = p.meta_insert_at();
        let indent = p.indent_of(p.elems.first().map_or(at, |e| e.start));

        let ids = p.dc("identifier");
        let uid = ids
            .iter()
            .find(|e| e.attr("id") == Some(&p.unique_id))
            .or(ids.first())
            .copied();
        let fields: Vec<(&str, Vec<&Elem>, Vec<String>)> = vec![
            (
                "title",
                p.dc("title").into_iter().take(1).collect(),
                one(&m.title),
            ),
            ("creator", p.dc("creator"), clean(&m.creators)),
            (
                "language",
                p.dc("language").into_iter().take(1).collect(),
                one(&m.language),
            ),
            (
                "publisher",
                p.dc("publisher").into_iter().take(1).collect(),
                one(&m.publisher),
            ),
            (
                "date",
                p.dc("date").into_iter().take(1).collect(),
                one(&m.date),
            ),
            ("subject", p.dc("subject"), clean(&m.subjects)),
            (
                "description",
                p.dc("description").into_iter().take(1).collect(),
                one(&m.description),
            ),
            ("identifier", uid.into_iter().collect(), one(&m.identifier)),
        ];

        for (local, old, new) in fields {
            for k in 0..old.len().max(new.len()) {
                match (old.get(k), new.get(k)) {
                    (Some(e), Some(v)) if &e.text == v => {}
                    (Some(e), Some(v)) if e.empty => {
                        let open = p.text[e.start..e.end].trim_end_matches("/>").trim_end();
                        edits.push((
                            e.start,
                            e.end,
                            format!("{open}>{}</{}>", xml::escape_text(v), e.name),
                        ));
                    }
                    (Some(e), Some(v)) => edits.push((e.inner.0, e.inner.1, xml::escape_text(v))),
                    (Some(e), None) => {
                        edits.push((line_start(&p.text, e.start), e.end, String::new()));
                        // EPUB 3 <meta refines="#id"> entries describe this element; drop them too.
                        if let Some(id) = e.attr("id") {
                            let target = format!("#{id}");
                            for r in p
                                .elems
                                .iter()
                                .filter(|r| r.attr("refines") == Some(target.as_str()))
                            {
                                edits.push((line_start(&p.text, r.start), r.end, String::new()));
                            }
                        }
                    }
                    (None, Some(v)) => {
                        let pos = old.last().map_or(at, |e| e.end);
                        let tag = format!("{}:{local}", p.dc_prefix);
                        inserts
                            .entry(pos)
                            .or_default()
                            .push_str(&format!("\n{indent}<{tag}>{}</{tag}>", xml::escape_text(v)));
                    }
                    (None, None) => {}
                }
            }
        }
        if edits.is_empty() && inserts.is_empty() {
            return Ok(());
        }
        edits.extend(inserts.into_iter().map(|(pos, s)| (pos, pos, s)));
        dedupe(&mut edits);
        let text = xml::splice(&p.text, edits);
        xml::check(&text)
            .map_err(|e| format!("Updating the book info broke the package document: {e}"))?;
        let opf = self.opf.clone();
        self.set_file(&opf, text.into_bytes());
        Ok(())
    }

    /// Sets <meta property="dcterms:modified"> to now, when the book has one (EPUB 3).
    pub fn touch_modified(&mut self) {
        let Ok(p) = self.package() else { return };
        let Some(e) = p
            .elems
            .iter()
            .find(|e| e.local == "meta" && e.attr("property") == Some("dcterms:modified"))
        else {
            return;
        };
        if e.empty {
            return;
        }
        let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let text = xml::splice(&p.text, vec![(e.inner.0, e.inner.1, now)]);
        let opf = self.opf.clone();
        self.set_file(&opf, text.into_bytes());
    }

    pub fn chapters(&self) -> Result<Vec<ChapterRef>> {
        let p = self.package()?;
        let labels = self.toc_labels(&p);
        // Each chapter's depth: its first entry's in the contents.
        let mut depths = HashMap::new();
        for e in self.toc().unwrap_or_default() {
            depths.entry(e.path).or_insert(e.depth.max(1));
        }
        let mut depth = 1;
        Ok(p.spine
            .iter()
            .filter_map(|id| p.item_by_id(id))
            .filter(|i| i.media.contains("html") && !i.path.is_empty())
            .map(|i| {
                depth = depths.get(&i.path).copied().unwrap_or(depth);
                ChapterRef {
                    path: i.path.clone(),
                    label: labels
                        .get(&i.path)
                        .cloned()
                        .unwrap_or_else(|| unlisted_label(&i.path, &i.props)),
                    depth,
                }
            })
            .collect())
    }

    /// Chapter path → its first title in the table of contents (EPUB 3 nav, else the EPUB 2 NCX).
    pub(super) fn toc_labels(&self, p: &Package) -> HashMap<String, String> {
        let mut out = HashMap::new();
        if let Some(nav) = p
            .items
            .iter()
            .find(|i| i.props.split_whitespace().any(|x| x == "nav"))
        {
            if let Some((s, toks)) = self
                .text(&nav.path)
                .ok()
                .and_then(|s| xml::tokenize(&s).ok().map(|t| (s, t)))
            {
                let navs: Vec<usize> = (0..toks.len())
                    .filter(|&k| toks[k].kind == Kind::Open && toks[k].local() == "nav")
                    .collect();
                let toc = navs
                    .iter()
                    .copied()
                    .find(|&k| {
                        toks[k]
                            .attr_local("type")
                            .is_some_and(|v| v.split_whitespace().any(|x| x == "toc"))
                    })
                    .or(navs.first().copied());
                if let Some(start) = toc {
                    let end = xml::matching_close(&toks, start).unwrap_or(toks.len() - 1);
                    for k in start..end {
                        let t = &toks[k];
                        if t.kind == Kind::Open && t.local() == "a" {
                            if let (Some(href), Some(close)) =
                                (t.attr("href"), xml::matching_close(&toks, k))
                            {
                                let label = squash(&xml::inner_text(&s, &toks[k + 1..close]));
                                if let Some(path) = resolve(&nav.path, href) {
                                    if !label.is_empty() {
                                        out.entry(path).or_insert(label);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if !out.is_empty() {
            return out;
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
            if let Some((s, toks)) = self
                .text(&ncx.path)
                .ok()
                .and_then(|s| xml::tokenize(&s).ok().map(|t| (s, t)))
            {
                let mut label = String::new();
                for (k, t) in toks.iter().enumerate() {
                    if t.kind == Kind::Open && t.local() == "text" {
                        if let Some(close) = xml::matching_close(&toks, k) {
                            label = squash(&xml::inner_text(&s, &toks[k + 1..close]));
                        }
                    } else if t.is_start() && t.local() == "content" {
                        if let Some(path) = t.attr("src").and_then(|src| resolve(&ncx.path, src)) {
                            if !label.is_empty() {
                                out.entry(path).or_insert_with(|| label.clone());
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Gives the chapter at `path` a new name in the table of contents: in the EPUB 3 nav and the
    /// EPUB 2 NCX, whichever the book has, the first entry for it in each (the one its name is
    /// read from). The entry's text is replaced; its link and the rest of the file keep their bytes.
    pub fn rename_chapter(&mut self, path: &str, label: &str) -> Result<()> {
        let label = squash(label);
        if label.is_empty() {
            return Err("Type a name for the chapter.".into());
        }
        let p = self.package()?;
        let mut changed = vec![];
        if let Some(nav) = p
            .items
            .iter()
            .find(|i| i.props.split_whitespace().any(|x| x == "nav"))
        {
            if let Some((s, toks)) = self
                .text(&nav.path)
                .ok()
                .and_then(|s| xml::tokenize(&s).ok().map(|t| (s, t)))
            {
                let navs: Vec<usize> = (0..toks.len())
                    .filter(|&k| toks[k].kind == Kind::Open && toks[k].local() == "nav")
                    .collect();
                let toc = navs
                    .iter()
                    .copied()
                    .find(|&k| {
                        toks[k]
                            .attr_local("type")
                            .is_some_and(|v| v.split_whitespace().any(|x| x == "toc"))
                    })
                    .or(navs.first().copied());
                if let Some(start) = toc {
                    let end = xml::matching_close(&toks, start).unwrap_or(toks.len() - 1);
                    let hit = (start..end).find_map(|k| {
                        let t = &toks[k];
                        let to = t.attr("href").and_then(|h| resolve(&nav.path, h));
                        (t.kind == Kind::Open && t.local() == "a" && to.as_deref() == Some(path))
                            .then(|| {
                                xml::matching_close(&toks, k).map(|c| (t.end, toks[c].start))
                            })?
                    });
                    if let Some((a, b)) = hit {
                        changed.push((
                            nav.path.clone(),
                            xml::splice(&s, vec![(a, b, xml::escape_text(&label))]),
                        ));
                    }
                }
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
            if let Some((s, toks)) = self
                .text(&ncx.path)
                .ok()
                .and_then(|s| xml::tokenize(&s).ok().map(|t| (s, t)))
            {
                let mut text = None;
                for (k, t) in toks.iter().enumerate() {
                    if t.kind == Kind::Open && t.local() == "text" {
                        text = xml::matching_close(&toks, k).map(|c| (t.end, toks[c].start));
                    } else if t.is_start()
                        && t.local() == "content"
                        && t.attr("src")
                            .and_then(|src| resolve(&ncx.path, src))
                            .as_deref()
                            == Some(path)
                    {
                        if let Some((a, b)) = text {
                            changed.push((
                                ncx.path.clone(),
                                xml::splice(&s, vec![(a, b, xml::escape_text(&label))]),
                            ));
                        }
                        break;
                    }
                }
            }
        }
        changed.extend(self.own_page_renamed(&p, path, &label)?);
        if changed.is_empty() {
            return Err(format!(
                "{} isn't in the table of contents, so it has no name there to change.",
                file_name(path)
            ));
        }
        for (f, text) in &changed {
            xml::check(text).map_err(|e| {
                format!(
                    "Renaming the chapter would break {}, so nothing was changed: {e}",
                    file_name(f)
                )
            })?;
        }
        for (f, text) in changed {
            self.set_file(&f, text.into_bytes());
        }
        Ok(())
    }

    /// Gives the first heading (h1 to h6) in chapter `path` whose words are `old` the words
    /// `new`, as a chapter renamed in the contents keeps its heading the same. The heading's
    /// first piece of text gets the new words and its other text goes, so the tags inside it (a
    /// link's target, a span) keep their bytes; a tag left around no words goes too. Ok(false)
    /// when no heading there reads `old`.
    pub fn rename_heading(&mut self, path: &str, old: &str, new: &str) -> Result<bool> {
        let (old, new) = (squash(old), squash(new));
        if old.is_empty() || new.is_empty() || old == new {
            return Ok(false);
        }
        let Ok(s) = self.text(path) else {
            return Ok(false);
        };
        let toks = xml::tokenize(&s)?;
        let heading = (0..toks.len()).find_map(|k| {
            let t = &toks[k];
            let is_h = t.kind == Kind::Open
                && matches!(t.local(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
            let c = xml::matching_close(&toks, k).filter(|_| is_h)?;
            let inside = &toks[k + 1..c];
            (squash(&xml::inner_text(&s, inside)) == old
                && !inside.iter().any(|t| t.kind == Kind::CData))
            .then_some((k, c))
        });
        let Some((k, c)) = heading else {
            return Ok(false);
        };
        let words = |i: usize| {
            toks[i].kind == Kind::Text && !s[toks[i].start..toks[i].end].trim().is_empty()
        };
        let Some(first) = (k + 1..c).find(|&i| words(i)) else {
            return Ok(false);
        };
        // A tag around words that all go (the <b> of "Chapter <b>One</b>") goes with them, rather
        // than stay empty; one around no words (an anchor), or with a picture or a comment in
        // it, stays.
        let emptied = |a: usize, e: usize| {
            (a + 1..e).any(words)
                && (a + 1..e).all(|i| {
                    i != first && matches!(toks[i].kind, Kind::Open | Kind::Close | Kind::Text)
                })
        };
        let mut edits = vec![];
        let mut i = k + 1;
        while i < c {
            let t = &toks[i];
            if t.kind == Kind::Open {
                if let Some(e) = xml::matching_close(&toks, i).filter(|&e| e < c && emptied(i, e)) {
                    edits.push((t.start, toks[e].end, String::new()));
                    i = e + 1;
                    continue;
                }
            }
            if words(i) {
                let text = &s[t.start..t.end];
                let lead = text.len() - text.trim_start().len();
                let (a, b) = (t.start + lead, t.start + lead + text.trim().len());
                let put = if i == first {
                    xml::escape_text(&new)
                } else {
                    String::new()
                };
                edits.push((a, b, put));
            }
            i += 1;
        }
        let text = xml::splice(&s, edits);
        xml::check(&text).map_err(|e| {
            format!(
                "Changing the heading would break {}, so the heading kept its words: {e}",
                file_name(path)
            )
        })?;
        self.set_file(path, text.into_bytes());
        Ok(true)
    }

    /// The cover's path as the package document names it, whether or not its file is read
    /// (a book from `contents_only`).
    pub fn cover_named(&self) -> Option<String> {
        self.package().ok()?.cover().map(|i| i.path.clone())
    }

    pub fn cover_path(&self) -> Option<String> {
        let p = self.package().ok()?;
        p.cover()
            .map(|i| i.path.clone())
            .filter(|path| self.file(path).is_some())
    }

    /// Replaces the cover image, or adds one when the book has none.
    pub fn set_cover(&mut self, data: Vec<u8>, ext: &str) -> Result<()> {
        let media =
            media_for_ext(ext).ok_or("Use a JPEG, PNG, GIF, WebP or SVG image for the cover.")?;
        let p = self.package()?;
        let mut edits = vec![];
        let mut renamed = None;
        let path = if let Some(item) = p.cover() {
            if item.media == media {
                item.path.clone()
            } else {
                // A new type gets a name to match (cover.jpg becomes cover.png), and what names
                // the old one is changed to name the new.
                let ext = ext.to_ascii_lowercase();
                let (stem, _) = item
                    .path
                    .rsplit_once('.')
                    .filter(|(s, _)| !s.ends_with('/'))
                    .unwrap_or((&item.path, ""));
                let new = (0..)
                    .map(|n| {
                        if n == 0 {
                            format!("{stem}.{ext}")
                        } else {
                            format!("{stem}-{n}.{ext}")
                        }
                    })
                    .find(|p| self.file(p).is_none())
                    .unwrap_or_default();
                if let Some((_, at)) = item.tok.attr_at("media-type") {
                    edits.push((at.0, at.1, media.to_string()));
                }
                if let Some((_, at)) = item.tok.attr_at("href") {
                    edits.push((
                        at.0,
                        at.1,
                        renamed_href(&p.text[at.0..at.1], &new[stem.len()..]),
                    ));
                }
                renamed = Some((
                    item.path.clone(),
                    new.clone(),
                    new[stem.len()..].to_string(),
                ));
                new
            }
        } else {
            let ext = ext.to_ascii_lowercase();
            let base = dir_of(&self.opf).to_string();
            let mut n = 0;
            let path = loop {
                let name = if n == 0 {
                    format!("images/cover.{ext}")
                } else {
                    format!("images/cover-{n}.{ext}")
                };
                if self.file(&format!("{base}{name}")).is_none() {
                    break format!("{base}{name}");
                }
                n += 1;
            };
            let mut n = 0;
            let id = loop {
                let id = if n == 0 {
                    "cover-image".to_string()
                } else {
                    format!("cover-image-{n}")
                };
                if p.item_by_id(&id).is_none() {
                    break id;
                }
                n += 1;
            };
            let props = if p.version.starts_with('3') {
                r#" properties="cover-image""#
            } else {
                ""
            };
            let last = p.items.last().map_or(p.manifest_close, |i| i.tok.end);
            let indent = p.indent_of(p.items.last().map_or(p.manifest_close, |i| i.tok.start));
            let href = xml::escape_attr(&relative(&self.opf, &path));
            edits.push((
                last,
                last,
                format!(
                    r#"{}{indent}<item id="{id}" href="{href}" media-type="{media}"{props}/>"#,
                    "\n"
                ),
            ));
            if !p
                .elems
                .iter()
                .any(|e| e.local == "meta" && e.attr("name") == Some("cover"))
            {
                let at = p.meta_insert_at();
                let indent = p.indent_of(p.elems.first().map_or(at, |e| e.start));
                edits.push((
                    at,
                    at,
                    format!("\n{indent}<meta name=\"cover\" content=\"{id}\"/>"),
                ));
            }
            path
        };
        if !edits.is_empty() {
            let text = xml::splice(&p.text, edits);
            xml::check(&text)
                .map_err(|e| format!("Updating the cover broke the package document: {e}"))?;
            let opf = self.opf.clone();
            self.set_file(&opf, text.into_bytes());
        }
        if let Some((old, new, tail)) = renamed {
            self.relink(&old, &tail)?;
            if let Some(f) = self.files.iter_mut().find(|(n, _)| *n == old) {
                f.0 = new;
            }
        }
        self.set_file(&path, data);
        Ok(())
    }

    /// Takes the cover away: nothing is marked as the cover any more, and its picture goes from
    /// the book too, unless a page or style sheet still shows it (a cover page does). Gives the
    /// first file that does, when the picture stayed for it.
    pub fn remove_cover(&mut self) -> Result<Option<String>> {
        let p = self.package()?;
        let item = p.cover().ok_or("The book has no cover.")?;
        let shown_by = self.shown_by(&p, &item.path);
        // What a book marks may be a page, or stand in for another file: those stay.
        let stays = shown_by.is_some()
            || !item.media.starts_with("image/")
            || p.items
                .iter()
                .any(|i| i.tok.attr("fallback") == Some(item.id.as_str()))
            || p.spine.contains(&item.id);
        let path = item.path.clone();
        let mut edits = vec![];
        for i in &p.items {
            if i.tok.start == item.tok.start && !stays {
                let (a, b) = whole_line(&p.text, i.tok.start, i.tok.end);
                edits.push((a, b, String::new()));
                continue;
            }
            let left: Vec<&str> = i
                .props
                .split_whitespace()
                .filter(|w| *w != "cover-image")
                .collect();
            let Some((_, (s, e))) = i.tok.attr_at("properties") else {
                continue;
            };
            if left.len() == i.props.split_whitespace().count() {
                continue;
            }
            if left.is_empty() {
                // The attribute with the space before it, as an empty one isn't allowed.
                let tag = &p.text[i.tok.start..s];
                let at = tag.rfind("properties").unwrap_or(tag.len());
                let at = i.tok.start + tag[..at].trim_end().len();
                edits.push((at, e + 1, String::new()));
            } else {
                edits.push((s, e, left.join(" ")));
            }
        }
        for m in p
            .elems
            .iter()
            .filter(|e| e.local == "meta" && e.attr("name") == Some("cover"))
        {
            let (a, b) = whole_line(&p.text, m.start, m.end);
            edits.push((a, b, String::new()));
        }
        let text = xml::splice(&p.text, edits);
        xml::check(&text)
            .map_err(|e| format!("Removing the cover would break the package document: {e}"))?;
        let opf = self.opf.clone();
        self.set_file(&opf, text.into_bytes());
        if !stays {
            self.files.retain(|(n, _)| *n != path);
        }
        Ok(shown_by)
    }

    /// The first of the book's pages and style sheets that shows or links to the file `path`.
    /// One that can't be read as XHTML counts when it has the file's name in it.
    fn shown_by(&self, p: &Package, path: &str) -> Option<String> {
        p.items
            .iter()
            .filter(|i| i.path != path && names_files(i))
            .find(|i| {
                let Ok(text) = self.text(&i.path) else {
                    return false;
                };
                match refs_to(&i.path, &text, i.media == "text/css", path) {
                    Some(at) => !at.is_empty(),
                    None => text.contains(file_name(path)),
                }
            })
            .map(|i| i.path.clone())
    }

    /// Changes what names the file `old` in the book's pages and style sheets (links, pictures,
    /// `url()`) to name the file renamed from it: the same name up to its extension, and `tail`
    /// (".png", or "-1.png").
    fn relink(&mut self, old: &str, tail: &str) -> Result<()> {
        let p = self.package()?;
        let files: Vec<(String, bool)> = p
            .items
            .iter()
            .filter(|i| names_files(i))
            .map(|i| (i.path.clone(), i.media == "text/css"))
            .collect();
        for (f, css) in files {
            let Ok(text) = self.text(&f) else { continue };
            let edits: Vec<_> = refs_to(&f, &text, css, old)
                .unwrap_or_default()
                .into_iter()
                .map(|(s, e)| (s, e, renamed_href(&text[s..e], tail)))
                .collect();
            if !edits.is_empty() {
                let changed = xml::splice(&text, edits);
                if !css {
                    xml::check(&changed)
                        .map_err(|e| format!("Renaming the cover broke {}: {e}", file_name(&f)))?;
                }
                self.set_file(&f, changed.into_bytes());
            }
        }
        Ok(())
    }

    pub fn stats(&self) -> Result<Stats> {
        let p = self.package()?;
        let count = |f: &dyn Fn(&str) -> bool| p.items.iter().filter(|i| f(&i.media)).count();
        Ok(Stats {
            version: p.version.clone(),
            chapters: self.chapters()?.len(),
            files: self.files.len(),
            bytes: self.files.iter().map(|(_, d)| d.len() as u64).sum(),
            images: count(&|m| m.starts_with("image/")),
            styles: count(&|m| m == "text/css"),
            fonts: count(&|m| m.contains("font") || m.contains("opentype")),
        })
    }
}

/// The label of a chapter the table of contents doesn't name: the table of contents itself (the
/// EPUB 3 nav document, or a file named toc) says so; another, its file name.
pub fn unlisted_label(path: &str, props: &str) -> String {
    let name = file_name(path);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    if props.split_whitespace().any(|x| x == "nav") || stem.eq_ignore_ascii_case("toc") {
        "Table of contents".to_string()
    } else {
        name.to_string()
    }
}

/// Whether `i` is a file that can name others: a page, an SVG picture or a style sheet.
fn names_files(i: &Item) -> bool {
    i.media.contains("html") || i.media.contains("svg") || i.media == "text/css"
}

/// Where the file `f`, holding `text`, names the file `target`: links, pictures and `url()`s.
/// None when it isn't a style sheet and can't be read as XML.
fn refs_to(f: &str, text: &str, css: bool, target: &str) -> Option<Vec<(usize, usize)>> {
    let is = |href: &str| resolve(f, href).as_deref() == Some(target);
    let mut out = vec![];
    if css {
        out.extend(
            css_urls(text, 0)
                .into_iter()
                .filter(|&(s, e)| is(&text[s..e])),
        );
        return Some(out);
    }
    let toks = xml::tokenize(text).ok()?;
    for t in toks.iter().filter(|t| t.is_start()) {
        for (k, (a, v)) in t.attrs.iter().enumerate() {
            let (s, e) = t.vals[k];
            if matches!(xml::local(a), "href" | "src" | "poster" | "data") && is(v) {
                out.push((s, e));
            } else if a == "srcset" {
                // Addresses with their sizes ("a.jpg 1x, b.jpg 2x").
                let mut at = s;
                for part in text[s..e].split(',') {
                    let lead = part.len() - part.trim_start().len();
                    let href = part.split_whitespace().next().unwrap_or("");
                    if is(&xml::unescape(href)) {
                        out.push((at + lead, at + lead + href.len()));
                    }
                    at += part.len() + 1;
                }
            } else if a == "style" {
                out.extend(
                    css_urls(&text[s..e], s)
                        .into_iter()
                        .filter(|&(s, e)| is(&xml::unescape(&text[s..e]))),
                );
            }
        }
        if t.kind == Kind::Open && t.local() == "style" {
            // A <style> element's text: its url()s, up to </style>.
            let end = text[t.end..].find("</").map_or(text.len(), |k| t.end + k);
            out.extend(
                css_urls(&text[t.end..end], t.end)
                    .into_iter()
                    .filter(|&(s, e)| is(&text[s..e])),
            );
        }
    }
    Some(out)
}
