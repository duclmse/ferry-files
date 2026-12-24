//! XML, spliced from its own text as EPUB edits are: only white space between tags changes, and
//! only where an element holds no text of its own.

use super::Layout;
use crate::books::xml::{Kind, Tok, check, matching_close, tokenize};

/// Elements of HTML and SVG whose white space shows, so nothing in them is touched.
const TEXT: &[&str] = &[
    "a", "b", "button", "code", "em", "h1", "h2", "h3", "h4", "h5", "h6", "i", "label", "li", "p",
    "pre", "script", "span", "strong", "style", "td", "text", "textarea", "th", "tspan",
];

/// Lays `s` out, an element a line.
pub fn format(s: &str, layout: &Layout) -> Result<String, String> {
    let mut out = String::with_capacity(s.len() * 2);
    let mut depth = 0usize;
    // The kind before.
    let mut prev = None;
    for p in pieces(s)? {
        let kind = p.kind();
        if kind == Some(Kind::Close) {
            depth = depth.saturating_sub(1);
        }
        // An element with nothing in it stays on its line.
        let empty = kind == Some(Kind::Close) && prev == Some(Some(Kind::Open));
        if !out.is_empty() && !empty {
            if p.blank && prev != Some(Some(Kind::Open)) && kind != Some(Kind::Close) {
                out.push('\n');
            }
            layout.line(&mut out, depth);
        }
        out.push_str(p.text);
        if kind == Some(Kind::Open) {
            depth += 1;
        }
        prev = Some(kind);
    }
    if s.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

/// `s` without its comments and the white space between tags.
pub fn minify(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    for p in pieces(s)? {
        match p.kind() {
            Some(Kind::Comment) => {}
            Some(Kind::Open | Kind::Close | Kind::Empty) => out.push_str(&tag(p.text)),
            _ => out.push_str(p.text),
        }
    }
    Ok(out)
}

/// A part of the text: a token, or an element with everything in it, kept as it is.
struct Piece<'a> {
    text: &'a str,
    /// None: a whole element.
    tok: Option<Kind>,
    /// A blank line came before it.
    blank: bool,
}

impl Piece<'_> {
    fn kind(&self) -> Option<Kind> {
        self.tok
    }
}

fn pieces(s: &str) -> Result<Vec<Piece<'_>>, String> {
    check(s)?;
    let toks = tokenize(s)?;
    let whole = whole(s, &toks);
    let shown = toks
        .iter()
        .find(|t| t.is_start())
        .is_some_and(|t| matches!(t.local(), "html" | "svg"));
    let mut out = vec![];
    let mut blank = false;
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        if t.kind == Kind::Text {
            // White space alone: an element with more is kept whole.
            blank = s[t.start..t.end].matches('\n').count() > 1;
            i += 1;
            continue;
        }
        let keep = t.kind == Kind::Open
            && (whole[i]
                || t.attr("xml:space") == Some("preserve")
                || shown && TEXT.contains(&t.local()));
        let end = if keep {
            matching_close(&toks, i).unwrap_or(i)
        } else {
            i
        };
        out.push(Piece {
            text: &s[t.start..toks[end].end],
            tok: (!keep).then_some(t.kind),
            blank,
        });
        blank = false;
        i = end + 1;
    }
    Ok(out)
}

/// For each start tag, whether its element holds text itself, or white space alone.
fn whole(s: &str, toks: &[Tok]) -> Vec<bool> {
    let mut out = vec![false; toks.len()];
    let mut open: Vec<usize> = vec![];
    for (i, t) in toks.iter().enumerate() {
        match t.kind {
            Kind::Open => open.push(i),
            Kind::Close => {
                open.pop();
            }
            Kind::CData => {
                if let Some(&o) = open.last() {
                    out[o] = true;
                }
            }
            Kind::Text => {
                let alone = i > 0
                    && toks[i - 1].kind == Kind::Open
                    && toks.get(i + 1).is_some_and(|n| n.kind == Kind::Close);
                // XML's own white space: a no-break space is text.
                let text = s[t.start..t.end].contains(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'));
                if (alone || text)
                    && let Some(&o) = open.last()
                {
                    out[o] = true;
                }
            }
            _ => {}
        }
    }
    out
}

/// A tag with one space between its attributes, their values untouched.
fn tag(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut quote = None;
    let mut gap = false;
    for c in s.chars() {
        if quote.is_none() && c.is_ascii_whitespace() {
            gap = true;
            continue;
        }
        if gap && !matches!(c, '>' | '/' | '=') && !out.ends_with('=') {
            out.push(' ');
        }
        gap = false;
        match quote {
            Some(q) if q == c => quote = None,
            None if matches!(c, '"' | '\'') => quote = Some(c),
            _ => {}
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(s: &str) -> String {
        let out = format(s, &Layout::of(s, "")).unwrap();
        assert_eq!(format(&out, &Layout::of(&out, "")).unwrap(), out);
        out
    }

    #[test]
    fn elements_are_laid_out_and_text_is_kept() {
        let s = "<?xml version=\"1.0\"?><!-- c --><r  a = '1  2'\n b=\"&lt;\" ><a><b>x  y</b><c/>\n\n\n<d></d><e> </e></a>\
                 <m>one <i>two</i><i>three</i></m><k xml:space=\"preserve\"> <l/> </k><n><![CDATA[ <x> ]]></n></r>\n";
        assert_eq!(
            fmt(s),
            "<?xml version=\"1.0\"?>\n<!-- c -->\n<r  a = '1  2'\n b=\"&lt;\" >\n  <a>\n    <b>x  \
             y</b>\n    <c/>\n\n    <d></d>\n    <e> </e>\n  </a>\n  <m>one \
             <i>two</i><i>three</i></m>\n  <k xml:space=\"preserve\"> <l/> </k>\n  <n><![CDATA[ \
             <x> ]]></n>\n</r>\n"
        );
        assert_eq!(
            minify(&fmt(s)).unwrap(),
            "<?xml version=\"1.0\"?><r a='1  2' b=\"&lt;\"><a><b>x  y</b><c/><d></d><e> \
             </e></a><m>one <i>two</i><i>three</i></m><k xml:space=\"preserve\"> <l/> \
             </k><n><![CDATA[ <x> ]]></n></r>"
        );
    }

    #[test]
    fn a_pages_text_isnt_spread_out() {
        assert_eq!(
            fmt("<html><body><p><b>a</b><i>b</i></p></body></html>"),
            "<html>\n  <body>\n    <p><b>a</b><i>b</i></p>\n  </body>\n</html>"
        );
        // The same names in other XML are only names.
        assert_eq!(fmt("<r><p><q/></p></r>").lines().count(), 5);
    }

    #[test]
    fn what_isnt_xml_names_its_line() {
        assert!(minify("<a>\n</b>").unwrap_err().starts_with("Line 2:"));
    }
}
