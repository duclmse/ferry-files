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
}
