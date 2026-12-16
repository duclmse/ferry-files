//! A chapter’s text: its body, and setting its source.

use super::*;

impl Book {
    pub fn body_range(toks: &[Tok], path: &str) -> Result<(usize, usize)> {
        let open = toks
            .iter()
            .position(|t| t.kind == Kind::Open && t.local() == "body")
            .ok_or_else(|| format!("{path} has no <body>."))?;
        let close = xml::matching_close(toks, open)
            .ok_or_else(|| format!("{path}: <body> is never closed."))?;
        Ok((toks[open].end, toks[close].start))
    }

    pub fn body_inner(&self, path: &str) -> Result<String> {
        let text = self.text(path)?;
        let toks = xml::tokenize(&text)?;
        let (s, e) = Self::body_range(&toks, path)?;
        Ok(text[s..e].to_string())
    }

    /// Replaces the chapter's whole source after checking it's well-formed.
    pub fn set_source(&mut self, path: &str, source: &str) -> Result<()> {
        self.text(path)?;
        xml::check(source)?;
        if self.text(path)? != source {
            self.set_file(path, source.as_bytes().to_vec());
        }
        Ok(())
    }

    /// Adds the XHTML `html` at the end of the chapter at `path`.
    pub fn add_to_body(&mut self, path: &str, html: &str) -> Result<()> {
        let text = self.text(path)?;
        let toks = xml::tokenize(&text)?;
        let (_, end) = Self::body_range(&toks, path)?;
        let new = xml::splice(&text, vec![(end, end, format!("{html}\n"))]);
        self.set_source(path, &new)
    }

    /// Replaces file `path`, which is in the book, with `data`. Markup is checked first, and a
    /// package document that doesn't read as one is refused.
    pub fn replace_file(&mut self, path: &str, data: Vec<u8>) -> Result<()> {
        let Some(was) = self.file(path) else {
            return Err(format!("{path} isn't in the book."));
        };
        if was == data {
            return Ok(());
        }
        if path == "mimetype" {
            return Err("The book's mimetype file is always the same, so it stays.".into());
        }
        let ext = path.rsplit('.').next().unwrap_or_default().to_lowercase();
        if ["xhtml", "html", "htm", "xml", "opf", "ncx", "svg"].contains(&ext.as_str())
            || path == self.opf
        {
            let text =
                std::str::from_utf8(&data).map_err(|_| format!("{path}: not UTF-8 text."))?;
            xml::check(text).map_err(|e| format!("{path}: {e}"))?;
        }
        self.all_or_none(|b| {
            b.set_file(path, data);
            if b.find_opf()? != b.opf {
                return Err("The book's package document can't be changed for another.".into());
            }
            b.package().map(drop)
        })
    }
}
