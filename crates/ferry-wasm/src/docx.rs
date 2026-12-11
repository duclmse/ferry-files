//! A Word document as HTML for the page's preview, from what `ferry_logic::office` reads: the
//! same paragraphs, runs, lists, tables and pictures as Ferry's preview draws. Everything from
//! the document is escaped, links go only to web and mail addresses, and pictures are data URLs,
//! so the HTML can go into the page as it is.

use crate::{data_url, esc};
use ferry_logic::office::{Align, Block, Doc, Line, Para, Run, Table};
use std::fmt::Write;

/// The document's body as HTML, on a page of its own size of text (`base`, in points).
pub fn html(doc: &Doc) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        r#"<div class="fcp-docx-page" style="font-size:{}pt">"#,
        num(doc.base)
    );
    blocks(&mut out, &doc.blocks, doc);
    out.push_str("</div>");
    out
}

fn blocks(out: &mut String, bs: &[Block], doc: &Doc) {
    for b in bs {
        match b {
            Block::Para(p) => para(out, p, doc),
            Block::Table(t) => table(out, t, doc),
            Block::PageBreak => out.push_str(r#"<hr class="fcp-docx-break">"#),
        }
    }
}

fn para(out: &mut String, p: &Para, doc: &Doc) {
    let tag = match p.heading {
        1..=6 => format!("h{}", p.heading),
        _ => "p".to_string(),
    };
    let mut style = String::new();
    match p.align {
        Align::Left => {}
        Align::Center => style.push_str("text-align:center;"),
        Align::Right => style.push_str("text-align:right;"),
        Align::Justify => style.push_str("text-align:justify;"),
    }
    // A list's own indent: a step for each level, as Word's default lists have.
    let list = p.list.as_ref().map_or(0.0, |l| 18.0 * (l.level + 1) as f32);
    let indent = p.indent + list;
    if indent != 0.0 {
        let _ = write!(style, "margin-left:{}pt;", num(indent));
    }
    if p.first_line != 0.0 {
        let _ = write!(style, "text-indent:{}pt;", num(p.first_line));
    }
    let _ = write!(
        style,
        "margin-top:{}pt;margin-bottom:{}pt;",
        num(p.space_before),
        num(p.space_after)
    );
    match p.line {
        // Word's single spacing is about 1.15 of the font's size.
        Line::Multiple(m) => {
            let _ = write!(style, "line-height:{};", num(m * 1.15));
        }
        Line::Exact(pt) => {
            let _ = write!(style, "line-height:{}pt;", num(pt));
        }
        Line::AtLeast(pt) => {
            let _ = write!(style, "min-height:{}pt;", num(pt));
        }
    }
    let _ = write!(out, r#"<{tag} style="{style}">"#);
    if let Some(l) = &p.list {
        let _ = write!(
            out,
            r#"<span class="fcp-docx-mark">{}</span> "#,
            esc(&l.marker)
        );
    }
    for r in &p.runs {
        run(out, r, doc);
    }
    if p.runs.iter().all(|r| r.text.is_empty() && r.pic.is_none()) {
        out.push_str("<br>");
    }
    let _ = write!(out, "</{tag}>");
}

fn run(out: &mut String, r: &Run, doc: &Doc) {
    let link = r.link.as_deref().filter(|l| {
        ["http://", "https://", "mailto:"]
            .iter()
            .any(|s| l.starts_with(s))
    });
    if let Some(l) = link {
        let _ = write!(
            out,
            r#"<a href="{}" target="_blank" rel="noopener noreferrer">"#,
            esc(l)
        );
    }
    if let Some(pic) = &r.pic {
        if let Some(p) = doc.pictures.get(pic.index) {
            let mut style = String::new();
            if let Some(w) = pic.width {
                let _ = write!(style, "width:{}px;", num(w));
            } else if let Some((w, _)) = p.size {
                let _ = write!(style, "width:{w}px;");
            }
            let _ = write!(
                out,
                r#"<img alt="" style="{style}" src="{}">"#,
                data_url(media(p.ext), &p.bytes)
            );
        }
    }
    if !r.text.is_empty() {
        let mut style = String::new();
        if r.bold {
            style.push_str("font-weight:bold;");
        }
        if r.italic {
            style.push_str("font-style:italic;");
        }
        let lines: Vec<&str> = [
            r.underline.then_some("underline"),
            r.strike.then_some("line-through"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !lines.is_empty() {
            let _ = write!(style, "text-decoration:{};", lines.join(" "));
        }
        if let Some(s) = r.size {
            if doc.base > 0.0 {
                let _ = write!(style, "font-size:{}em;", num(s / doc.base));
            }
        }
        if let Some(f) = &r.font {
            // A font's name inside quotes: anything that could end them is left out.
            let f: String = f
                .chars()
                .filter(|c| !matches!(c, '"' | '\'' | ';' | '\\' | '<' | '>' | '&'))
                .collect();
            let _ = write!(style, "font-family:'{f}',serif;");
        }
        if let Some(c) = r.color {
            let _ = write!(style, "color:#{c:06x};");
        }
        let text = esc(&r.text).replace('\n', "<br>").replace('\t', "&emsp;");
        if style.is_empty() {
            out.push_str(&text);
        } else {
            let _ = write!(out, r#"<span style="{style}">{text}</span>"#);
        }
    }
    if link.is_some() {
        out.push_str("</a>");
    }
}

fn table(out: &mut String, t: &Table, doc: &Doc) {
    out.push_str("<table>");
    let total: f32 = t.widths.iter().sum();
    if total > 0.0 {
        out.push_str("<colgroup>");
        for w in &t.widths {
            let _ = write!(out, r#"<col style="width:{}%">"#, num(w / total * 100.0));
        }
        out.push_str("</colgroup>");
    }
    for row in &t.rows {
        out.push_str("<tr>");
        for c in row {
            if c.span > 1 {
                let _ = write!(out, r#"<td colspan="{}">"#, c.span);
            } else {
                out.push_str("<td>");
            }
            blocks(out, &c.blocks, doc);
            out.push_str("</td>");
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
}

fn media(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// A number for CSS: two places at most, no trailing zeros.
fn num(v: f32) -> String {
    let s = format!("{:.2}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferry_logic::office::{ListMark, Pic, Picture};

    #[test]
    fn escapes_text_and_keeps_only_web_links() {
        let doc = Doc {
            base: 11.0,
            blocks: vec![Block::Para(Para {
                heading: 2,
                list: Some(ListMark {
                    level: 0,
                    marker: "•".into(),
                }),
                runs: vec![
                    Run {
                        text: "<b>&".into(),
                        bold: true,
                        link: Some("javascript:alert(1)".into()),
                        ..Run::default()
                    },
                    Run {
                        text: "web".into(),
                        link: Some("https://example.com/?a=1&b=\"2\"".into()),
                        ..Run::default()
                    },
                    Run {
                        pic: Some(Pic {
                            index: 0,
                            width: Some(20.0),
                            height: None,
                        }),
                        ..Run::default()
                    },
                ],
                ..Para::default()
            })],
            pictures: vec![Picture {
                bytes: vec![1, 2, 3],
                ext: "png",
                size: None,
            }],
            ..Doc::default()
        };
        let h = html(&doc);
        assert!(h.contains("<h2 "), "{h}");
        assert!(h.contains("&lt;b&gt;&amp;"), "{h}");
        assert!(!h.contains("javascript:"), "{h}");
        assert!(
            h.contains(r#"href="https://example.com/?a=1&amp;b=&quot;2&quot;""#),
            "{h}"
        );
        assert!(h.contains(r#"src="data:image/png;base64,AQID""#), "{h}");
        assert!(h.contains("font-size:11pt"), "{h}");
    }
}
