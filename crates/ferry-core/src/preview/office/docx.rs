//! A Word document's body as blocks: paragraphs (with headings, lists and styled runs), tables,
//! page breaks and the pictures they use. Headers, footers, notes, comments, text boxes and
//! tracked deletions are left out.

use super::scan::{attr, Ev, Scan};
use super::{rels, resolve, Budget, Zip, PART_MAX};
use crate::books::xml::unescape;
use std::collections::HashMap;

/// A picture's bytes and what they are (a file extension: png, jpg…).
#[derive(Debug)]
pub struct Picture {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
}

/// A picture in a run: which of the document's pictures, and the width Word gave it, in pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Pic {
    pub index: usize,
    pub width: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// In points, where the document gives it.
    pub size: Option<f32>,
    /// Where a link goes (any address: the app decides what it opens).
    pub link: Option<String>,
    pub pic: Option<Pic>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// A list item's marker ("•", "2.", "b)") and how deep it is, from 0.
#[derive(Debug, Clone, PartialEq)]
pub struct ListMark {
    pub level: usize,
    pub marker: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Para {
    pub runs: Vec<Run>,
    /// 1 to 6 for a title or heading, 0 for a paragraph.
    pub heading: u8,
    pub list: Option<ListMark>,
    pub align: Align,
    /// Left indent in points, apart from a list's.
    pub indent: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub blocks: Vec<Block>,
    /// Grid columns it covers.
    pub span: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    /// The grid's column widths, in points (any scale: only their shares matter).
    pub widths: Vec<f32>,
    pub rows: Vec<Vec<TableCell>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Para(Para),
    Table(Table),
    PageBreak,
}

#[derive(Debug, Default)]
pub struct Doc {
    pub blocks: Vec<Block>,
    pub pictures: Vec<Picture>,
    /// The size of body text, in points: sizes are shown relative to it.
    pub base: f32,
}

/// A picture over this isn't read, and all together are limited.
const PICTURE_MAX: u64 = 12 * 1024 * 1024;
const PICTURES_MAX: u64 = 64 * 1024 * 1024;
/// Elements nested deeper than this are dropped.
const DEPTH_MAX: usize = 60;

// ---- A small tree of the elements, built from the scanner. ----

#[derive(Debug, Default)]
struct El {
    name: String,
    attrs: String,
    kids: Vec<Kid>,
}

#[derive(Debug)]
enum Kid {
    El(El),
    Text(String),
}

impl El {
    fn attr(&self, key: &str) -> Option<String> {
        attr(&self.attrs, key)
    }

    fn els(&self) -> impl Iterator<Item = &El> {
        self.kids.iter().filter_map(|k| match k {
            Kid::El(e) => Some(e),
            _ => None,
        })
    }

    fn child(&self, name: &str) -> Option<&El> {
        self.els().find(|e| e.name == name)
    }

    fn text(&self) -> String {
        self.kids
            .iter()
            .filter_map(|k| match k {
                Kid::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The first element called `name` anywhere below.
    fn find(&self, name: &str) -> Option<&El> {
        self.els().find_map(|e| {
            if e.name == name {
                Some(e)
            } else {
                e.find(name)
            }
        })
    }

    /// An on/off property (`<w:b/>`, `<w:b w:val="0"/>`) among these properties.
    fn flag(&self, name: &str) -> Option<bool> {
        let e = self.child(name)?;
        Some(!matches!(
            e.attr("val").as_deref(),
            Some("0" | "false" | "off" | "none")
        ))
    }
}

/// Text is kept only inside the elements the reader wants it from (`t`, `instrText`).
fn tree(xml: &str) -> El {
    let mut stack = vec![El::default()];
    // Elements dropped for being too deep, still open.
    let mut skipped = 0usize;
    for e in Scan::new(xml) {
        match e {
            Ev::Open { name, attrs, empty } => {
                if skipped > 0 || stack.len() > DEPTH_MAX {
                    if !empty {
                        skipped += 1;
                    }
                    continue;
                }
                let el = El {
                    name: name.to_string(),
                    attrs: attrs.to_string(),
                    kids: vec![],
                };
                if empty {
                    if let Some(top) = stack.last_mut() {
                        top.kids.push(Kid::El(el));
                    }
                } else {
                    stack.push(el);
                }
            }
            Ev::Close(_) => {
                if skipped > 0 {
                    skipped -= 1;
                } else if stack.len() > 1 {
                    if let Some(done) = stack.pop() {
                        if let Some(top) = stack.last_mut() {
                            top.kids.push(Kid::El(done));
                        }
                    }
                }
            }
            Ev::Text(t) | Ev::Raw(t) if skipped == 0 => {
                if let Some(top) = stack.last_mut() {
                    if matches!(top.name.as_str(), "t" | "instrText") {
                        let t = if matches!(e, Ev::Raw(_)) {
                            t.to_string()
                        } else {
                            unescape(t)
                        };
                        top.kids.push(Kid::Text(t));
                    }
                }
            }
            _ => {}
        }
    }
    // Unclosed elements (a cut-off file) are closed.
    while stack.len() > 1 {
        let done = stack.pop().unwrap_or_default();
        if let Some(top) = stack.last_mut() {
            top.kids.push(Kid::El(done));
        }
    }
    stack.pop().unwrap_or_default()
}

// ---- Styles and numbering. ----

#[derive(Debug, Clone, Default)]
struct Style {
    name: String,
    based_on: Option<String>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    size: Option<f32>,
    num: Option<(String, usize)>,
}

#[derive(Debug, Default)]
struct Styles {
    by_id: HashMap<String, Style>,
    /// The document's text size in points.
    base: f32,
}

/// Run properties in force: what a style chain and the run itself say, the last one winning.
#[derive(Debug, Clone, Default)]
struct Props {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    size: Option<f32>,
}

impl Props {
    fn apply_el(&mut self, rpr: &El) {
        if let Some(v) = rpr.flag("b") {
            self.bold = v;
        }
        if let Some(v) = rpr.flag("i") {
            self.italic = v;
        }
        if let Some(v) = rpr.flag("u") {
            self.underline = v;
        }
        if let Some(v) = rpr.flag("strike").or_else(|| rpr.flag("dstrike")) {
            self.strike = v;
        }
        if let Some(sz) = rpr
            .child("sz")
            .and_then(|e| e.attr("val")?.parse::<f32>().ok())
        {
            self.size = Some(sz / 2.0);
        }
    }

    fn apply_style(&mut self, s: &Style) {
        self.bold = s.bold.unwrap_or(self.bold);
        self.italic = s.italic.unwrap_or(self.italic);
        self.underline = s.underline.unwrap_or(self.underline);
        self.strike = s.strike.unwrap_or(self.strike);
        self.size = s.size.or(self.size);
    }
}

impl Styles {
    /// The styles from the base ones to `id`, in the order to apply them.
    fn chain(&self, id: &str) -> Vec<&Style> {
        let mut out = vec![];
        let mut at = Some(id.to_string());
        while let Some(i) = at {
            if out.len() >= 12 {
                break;
            }
            let Some(s) = self.by_id.get(&i) else { break };
            out.push(s);
            at = s.based_on.clone();
        }
        out.reverse();
        out
    }

    fn props(&self, id: &str, into: &mut Props) {
        for s in self.chain(id) {
            into.apply_style(s);
        }
    }

    /// 1 to 6 if the style (or one it is based on) is a title or heading.
    fn heading(&self, id: &str) -> u8 {
        for s in self.chain(id).iter().rev() {
            let n = s.name.to_lowercase();
            if n == "title" {
                return 1;
            }
            if let Some(d) = n.strip_prefix("heading ") {
                if let Ok(d) = d.trim().parse::<u8>() {
                    return d.clamp(1, 6);
                }
            }
        }
        0
    }

    fn num(&self, id: &str) -> Option<(String, usize)> {
        self.chain(id).iter().rev().find_map(|s| s.num.clone())
    }
}

fn styles(xml: Option<&str>) -> Styles {
    let mut out = Styles {
        base: 11.0,
        ..Default::default()
    };
    let Some(xml) = xml else { return out };
    let doc = tree(xml);
    let Some(root) = doc.child("styles") else {
        return out;
    };
    if let Some(sz) = root
        .child("docDefaults")
        .and_then(|d| d.find("rPr"))
        .and_then(|r| r.child("sz")?.attr("val")?.parse::<f32>().ok())
    {
        out.base = (sz / 2.0).max(1.0);
    }
    for s in root.els().filter(|e| e.name == "style") {
        let Some(id) = s.attr("styleId") else {
            continue;
        };
        let mut st = Style {
            name: s
                .child("name")
                .and_then(|n| n.attr("val"))
                .unwrap_or_default(),
            based_on: s.child("basedOn").and_then(|n| n.attr("val")),
            ..Default::default()
        };
        if let Some(r) = s.child("rPr") {
            st.bold = r.flag("b");
            st.italic = r.flag("i");
            st.underline = r.flag("u");
            st.strike = r.flag("strike");
            st.size = r
                .child("sz")
                .and_then(|e| e.attr("val")?.parse::<f32>().ok())
                .map(|v| v / 2.0);
        }
        if let Some(n) = s.child("pPr").and_then(|p| p.child("numPr")) {
            if let Some(num) = n.child("numId").and_then(|e| e.attr("val")) {
                let lvl = n
                    .child("ilvl")
                    .and_then(|e| e.attr("val")?.parse().ok())
                    .unwrap_or(0);
                st.num = Some((num, lvl));
            }
        }
        out.by_id.insert(id, st);
    }
    out
}

#[derive(Debug, Clone, Default)]
struct Level {
    fmt: String,
    text: String,
    start: i64,
}

#[derive(Debug, Default)]
struct Numbering {
    /// numId to its abstract numbering.
    nums: HashMap<String, String>,
    abstracts: HashMap<String, Vec<Level>>,
    /// Where each list (numId) has got to, per level.
    counters: HashMap<String, [i64; 9]>,
}

fn numbering(xml: Option<&str>) -> Numbering {
    let mut out = Numbering::default();
    let Some(xml) = xml else { return out };
    let doc = tree(xml);
    let Some(root) = doc.child("numbering") else {
        return out;
    };
    for a in root.els() {
        match a.name.as_str() {
            "abstractNum" => {
                let Some(id) = a.attr("abstractNumId") else {
                    continue;
                };
                let mut levels = vec![Level::default(); 9];
                for l in a.els().filter(|e| e.name == "lvl") {
                    let Some(i) = l.attr("ilvl").and_then(|v| v.parse::<usize>().ok()) else {
                        continue;
                    };
                    if i >= 9 {
                        continue;
                    }
                    levels[i] = Level {
                        fmt: l
                            .child("numFmt")
                            .and_then(|e| e.attr("val"))
                            .unwrap_or_default(),
                        text: l
                            .child("lvlText")
                            .and_then(|e| e.attr("val"))
                            .unwrap_or_default(),
                        start: l
                            .child("start")
                            .and_then(|e| e.attr("val")?.parse().ok())
                            .unwrap_or(1),
                    };
                }
                out.abstracts.insert(id, levels);
            }
            "num" => {
                if let (Some(id), Some(a)) = (
                    a.attr("numId"),
                    a.child("abstractNumId").and_then(|e| e.attr("val")),
                ) {
                    out.nums.insert(id, a);
                }
            }
            _ => {}
        }
    }
    out
}

impl Numbering {
    /// The marker for the next item of list `num` at `level`.
    fn next(&mut self, num: &str, level: usize) -> Option<ListMark> {
        let level = level.min(8);
        let levels = self.abstracts.get(self.nums.get(num)?)?.clone();
        let c = self.counters.entry(num.to_string()).or_insert([0; 9]);
        // A level that hasn't started yet begins at its start; the deeper ones begin again.
        c[level] = if c[level] == 0 {
            levels[level].start
        } else {
            c[level] + 1
        };
        for v in c.iter_mut().skip(level + 1) {
            *v = 0;
        }
        let lv = &levels[level];
        let marker = match lv.fmt.as_str() {
            "none" => String::new(),
            "bullet" | "" => ["•", "◦", "▪"][level % 3].to_string(),
            _ => {
                let mut out = String::new();
                let mut chars = lv.text.chars().peekable();
                while let Some(ch) = chars.next() {
                    match (ch, chars.peek().and_then(|d| d.to_digit(10))) {
                        ('%', Some(d)) if (1..=9).contains(&d) => {
                            chars.next();
                            let k = d as usize - 1;
                            let n = if c[k] == 0 { levels[k].start } else { c[k] };
                            out.push_str(&counted(n, &levels[k].fmt));
                        }
                        _ => out.push(ch),
                    }
                }
                if out.is_empty() {
                    format!("{}.", counted(c[level], &lv.fmt))
                } else {
                    out
                }
            }
        };
        Some(ListMark { level, marker })
    }
}

/// A count in a numbering format: decimal, letters or Roman numerals.
fn counted(n: i64, fmt: &str) -> String {
    let n = n.max(0);
    match fmt {
        "lowerLetter" | "upperLetter" if n > 0 => {
            let base = if fmt == "lowerLetter" { b'a' } else { b'A' };
            let mut s = String::new();
            let mut k = n;
            while k > 0 {
                k -= 1;
                s.insert(0, (base + (k % 26) as u8) as char);
                k /= 26;
            }
            s
        }
        "lowerRoman" | "upperRoman" if (1..4000).contains(&n) => {
            let table = [
                (1000, "m"),
                (900, "cm"),
                (500, "d"),
                (400, "cd"),
                (100, "c"),
                (90, "xc"),
                (50, "l"),
                (40, "xl"),
                (10, "x"),
                (9, "ix"),
                (5, "v"),
                (4, "iv"),
                (1, "i"),
            ];
            let mut k = n;
            let mut s = String::new();
            for (v, r) in table {
                while k >= v {
                    s.push_str(r);
                    k -= v;
                }
            }
            if fmt == "upperRoman" {
                s.to_uppercase()
            } else {
                s
            }
        }
        _ => n.to_string(),
    }
}

// ---- The body. ----

struct Cx<'a, 'z> {
    styles: Styles,
    numbering: Numbering,
    rels: Vec<(String, String, bool)>,
    zip: &'a mut Zip<'z>,
    budget: &'a mut Budget,
    pictures: Vec<Picture>,
    /// Pictures read, by their path in the ZIP, and what they take.
    by_path: HashMap<String, Option<usize>>,
    picture_bytes: u64,
}

pub fn read(mut zip: Zip<'_>, packed: u64) -> Result<Doc, String> {
    let mut b = Budget::new("document", packed);
    let body = b
        .text(&mut zip, "word/document.xml", PART_MAX)?
        .ok_or("This document can't be read; it has no text.")?;
    let rel_xml = b.text(&mut zip, "word/_rels/document.xml.rels", PART_MAX)?;
    let style_xml = b.text(&mut zip, "word/styles.xml", PART_MAX)?;
    let num_xml = b.text(&mut zip, "word/numbering.xml", PART_MAX)?;
    let styles = styles(style_xml.as_deref());
    let base = styles.base;
    let mut cx = Cx {
        styles,
        numbering: numbering(num_xml.as_deref()),
        rels: rel_xml.as_deref().map(rels).unwrap_or_default(),
        zip: &mut zip,
        budget: &mut b,
        pictures: vec![],
        by_path: HashMap::new(),
        picture_bytes: 0,
    };
    let root = tree(&body);
    let body_el = root
        .find("body")
        .ok_or("This document can't be read; it has no text.")?;
    let blocks = blocks(body_el, &mut cx)?;
    Ok(Doc {
        blocks,
        pictures: cx.pictures,
        base,
    })
}

/// The blocks inside `el` (the body or a table cell).
fn blocks(el: &El, cx: &mut Cx) -> Result<Vec<Block>, String> {
    let mut out = vec![];
    for k in el.els() {
        match k.name.as_str() {
            "p" => paragraph(k, cx, &mut out)?,
            "tbl" => out.push(Block::Table(table(k, cx)?)),
            // Content controls hold blocks too.
            "sdt" => {
                if let Some(c) = k.child("sdtContent") {
                    out.extend(blocks(c, cx)?);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn table(el: &El, cx: &mut Cx) -> Result<Table, String> {
    let widths = el
        .child("tblGrid")
        .map(|g| {
            g.els()
                .filter(|e| e.name == "gridCol")
                .map(|e| {
                    e.attr("w")
                        .and_then(|w| w.parse::<f32>().ok())
                        .unwrap_or(0.0)
                        / 20.0
                })
                .collect()
        })
        .unwrap_or_default();
    let mut rows = vec![];
    for tr in el.els().filter(|e| e.name == "tr") {
        let mut row = vec![];
        for tc in tr.els().filter(|e| e.name == "tc") {
            let pr = tc.child("tcPr");
            let span = pr
                .and_then(|p| p.child("gridSpan")?.attr("val")?.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 64);
            // The lower cells of a vertical merge show nothing.
            let continued = pr
                .and_then(|p| p.child("vMerge"))
                .is_some_and(|m| m.attr("val").as_deref() != Some("restart"));
            let blocks = if continued { vec![] } else { blocks(tc, cx)? };
            row.push(TableCell { blocks, span });
        }
        rows.push(row);
    }
    Ok(Table { widths, rows })
}

/// A paragraph becomes one block, or more where a page break splits it.
fn paragraph(p: &El, cx: &mut Cx, out: &mut Vec<Block>) -> Result<(), String> {
    let ppr = p.child("pPr");
    let style = ppr
        .and_then(|e| e.child("pStyle")?.attr("val"))
        .unwrap_or_default();
    let mut base = Props::default();
    cx.styles.props(&style, &mut base);
    let mut para = Para {
        heading: cx.styles.heading(&style),
        ..Default::default()
    };
    if let Some(ppr) = ppr {
        para.align = match ppr.child("jc").and_then(|e| e.attr("val")).as_deref() {
            Some("center") => Align::Center,
            Some("right" | "end") => Align::Right,
            _ => Align::Left,
        };
        para.indent = ppr
            .child("ind")
            .and_then(|e| {
                e.attr("left")
                    .or_else(|| e.attr("start"))?
                    .parse::<f32>()
                    .ok()
            })
            .map_or(0.0, |t| (t / 20.0).clamp(0.0, 240.0));
        if ppr.flag("pageBreakBefore") == Some(true) {
            out.push(Block::PageBreak);
        }
    }
    // A list item: its own numbering, or its style's.
    let num = ppr
        .and_then(|e| e.child("numPr"))
        .and_then(|n| {
            let id = n.child("numId")?.attr("val")?;
            let lvl = n
                .child("ilvl")
                .and_then(|e| e.attr("val")?.parse().ok())
                .unwrap_or(0);
            Some((id, lvl))
        })
        .or_else(|| cx.styles.num(&style));
    if let Some((id, lvl)) = num {
        if id != "0" {
            para.list = cx.numbering.next(&id, lvl);
        }
    }
    let mut run = RunCx {
        base,
        link: None,
        field_link: None,
        in_field: 0,
    };
    let mut broke = false;
    runs(p, cx, &mut run, &mut para, out, &mut broke)?;
    // A paragraph with a page break and nothing else is only the break.
    if !para.runs.is_empty() || !broke {
        out.push(Block::Para(para));
    }
    Ok(())
}

struct RunCx {
    base: Props,
    link: Option<String>,
    /// A link from a HYPERLINK field, until the field ends.
    field_link: Option<String>,
    in_field: usize,
}

/// The runs in `el`, looking into what holds runs (links, insertions, content controls).
fn runs(
    el: &El,
    cx: &mut Cx,
    rc: &mut RunCx,
    para: &mut Para,
    out: &mut Vec<Block>,
    broke: &mut bool,
) -> Result<(), String> {
    for k in el.els() {
        match k.name.as_str() {
            "r" => run(k, cx, rc, para, out, broke)?,
            "hyperlink" => {
                let target = k
                    .attr("id")
                    .and_then(|id| cx.rels.iter().find(|r| r.0 == id).map(|r| r.1.clone()));
                // A link to a place in the document (an anchor) has no address, so it's text.
                let was = std::mem::replace(&mut rc.link, target);
                runs(k, cx, rc, para, out, broke)?;
                rc.link = was;
            }
            "ins" | "smartTag" | "fldSimple" | "customXml" | "moveTo" => {
                runs(k, cx, rc, para, out, broke)?
            }
            "sdt" => {
                if let Some(c) = k.child("sdtContent") {
                    runs(c, cx, rc, para, out, broke)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn run(
    r: &El,
    cx: &mut Cx,
    rc: &mut RunCx,
    para: &mut Para,
    out: &mut Vec<Block>,
    broke: &mut bool,
) -> Result<(), String> {
    let mut props = rc.base.clone();
    if let Some(rpr) = r.child("rPr") {
        if let Some(s) = rpr.child("rStyle").and_then(|e| e.attr("val")) {
            cx.styles.props(&s, &mut props);
        }
        props.apply_el(rpr);
    }
    let link = rc.link.clone().or_else(|| {
        // Between a field's separator and its end, the field's address.
        (rc.in_field > 0).then(|| rc.field_link.clone()).flatten()
    });
    let mut text = String::new();
    let flush = |text: &mut String, para: &mut Para| {
        if text.is_empty() {
            return;
        }
        push(
            para,
            Run {
                text: std::mem::take(text),
                bold: props.bold,
                italic: props.italic,
                underline: props.underline || link.is_some(),
                strike: props.strike,
                size: props.size,
                link: link.clone(),
                pic: None,
            },
        );
    };
    for k in r.els() {
        match k.name.as_str() {
            "t" => text.push_str(&k.text()),
            "tab" => text.push('\t'),
            "br" | "cr" => match k.attr("type").as_deref() {
                Some("page") => {
                    flush(&mut text, para);
                    // What came before the break is one paragraph, the rest another.
                    let rest = Para {
                        runs: vec![],
                        list: None,
                        ..para.clone()
                    };
                    let before = std::mem::replace(para, rest);
                    if !before.runs.is_empty() {
                        out.push(Block::Para(before));
                    }
                    out.push(Block::PageBreak);
                    *broke = true;
                }
                _ => text.push('\n'),
            },
            "noBreakHyphen" => text.push('-'),
            "instrText" => {
                let t = k.text();
                if let Some(rest) = t.trim().strip_prefix("HYPERLINK") {
                    let addr = rest
                        .split('"')
                        .nth(1)
                        .map(str::to_string)
                        .filter(|a| !a.is_empty());
                    rc.field_link = addr;
                }
            }
            "fldChar" => match k.attr("fldCharType").as_deref() {
                Some("separate") => rc.in_field += 1,
                Some("end") => {
                    rc.in_field = rc.in_field.saturating_sub(1);
                    rc.field_link = None;
                }
                _ => {}
            },
            "drawing" | "pict" | "AlternateContent" | "object" => {
                flush(&mut text, para);
                if let Some(pic) = picture(k, cx)? {
                    push(
                        para,
                        Run {
                            text: String::new(),
                            pic: Some(pic),
                            ..Default::default()
                        },
                    );
                }
            }
            _ => {}
        }
    }
    flush(&mut text, para);
    Ok(())
}

/// Adds a run, joined to the last one when they look the same.
fn push(para: &mut Para, run: Run) {
    if let Some(last) = para.runs.last_mut() {
        if run.pic.is_none()
            && last.pic.is_none()
            && last.bold == run.bold
            && last.italic == run.italic
            && last.underline == run.underline
            && last.strike == run.strike
            && last.size == run.size
            && last.link == run.link
        {
            last.text.push_str(&run.text);
            return;
        }
    }
    para.runs.push(run);
}

/// The picture inside a drawing (or Word's older VML), if it's one that can be shown.
fn picture(el: &El, cx: &mut Cx) -> Result<Option<Pic>, String> {
    // A picture is in a `blip` (`r:embed`) or, in VML, an `imagedata` (`r:id`). Where Word has
    // written a picture twice (a choice and its fallback), the choice is the one read.
    let scope = if el.name == "AlternateContent" {
        match el.child("Choice") {
            Some(c) => c,
            None => return Ok(None),
        }
    } else {
        el
    };
    let (rid, width) = if let Some(b) = scope.find("blip") {
        let w = scope
            .find("extent")
            .and_then(|e| e.attr("cx")?.parse::<f32>().ok())
            .map(|emu| emu / 9525.0);
        (b.attr("embed"), w)
    } else if let Some(i) = scope.find("imagedata") {
        (i.attr("id"), None)
    } else {
        return Ok(None);
    };
    let Some(rid) = rid else { return Ok(None) };
    let Some(target) = cx
        .rels
        .iter()
        .find(|r| r.0 == rid && !r.2)
        .map(|r| resolve("word", &r.1))
    else {
        return Ok(None);
    };
    let ext = match target
        .rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .as_deref()
    {
        Some("png") => "png",
        Some("jpg" | "jpeg") => "jpg",
        Some("gif") => "gif",
        Some("webp") => "webp",
        Some("bmp") => "bmp",
        Some("tif" | "tiff") => "tiff",
        Some("svg") => "svg",
        // Word's own vector formats can't be drawn.
        _ => return Ok(None),
    };
    if let Some(known) = cx.by_path.get(&target) {
        return Ok(known.map(|index| Pic { index, width }));
    }
    let left = PICTURES_MAX
        .saturating_sub(cx.picture_bytes)
        .min(PICTURE_MAX);
    // One picture too big to read is left out, not the whole document.
    let bytes = cx.budget.bytes(cx.zip, &target, left).unwrap_or_default();
    let index = bytes.map(|b| {
        cx.picture_bytes += b.len() as u64;
        cx.pictures.push(Picture { bytes: b, ext });
        cx.pictures.len() - 1
    });
    cx.by_path.insert(target, index);
    Ok(index.map(|index| Pic { index, width }))
}
