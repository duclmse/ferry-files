//! Font files shown as samples: reading their data and family names, and loading them.

use super::*;

/// Font files the preview draws samples of, and the biggest it reads.
pub(super) const FONT_EXTS: &[&str] = &["ttf", "otf", "ttc", "woff", "woff2"];
pub(super) const FONT_MAX: u64 = 32 * 1024 * 1024;

/// A font file's data as GPUI loads it: a web font (WOFF, WOFF2) made plain OpenType again.
pub(super) fn font_data(name: &str, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let plain = match ext(name).as_str() {
        "woff" => wuff::decompress_woff1(&bytes),
        "woff2" => wuff::decompress_woff2(&bytes),
        _ => return Ok(bytes),
    };
    plain.map_err(|e| format!("Couldn't read the web font: {e}"))
}

/// A font file's family names, the typographic one first: the one the system lists it under is
/// one of these.
pub fn font_families(data: &[u8]) -> Vec<String> {
    let Ok(face) = ttf_parser::Face::parse(data, 0) else {
        return vec![];
    };
    let mut out = vec![];
    for id in [
        ttf_parser::name_id::TYPOGRAPHIC_FAMILY,
        ttf_parser::name_id::FAMILY,
    ] {
        for n in face.names().into_iter().filter(|n| n.name_id == id) {
            if let Some(s) = n.to_string().filter(|s| !s.is_empty() && !out.contains(s)) {
                out.push(s);
            }
        }
    }
    out
}

impl Preview {
    /// Loads a font file into the text system (once for each file), to draw its samples.
    pub(super) fn load_font(&mut self, e: Entry, bytes: Vec<u8>, cx: &mut Context<Self>) -> Shown {
        let id = (e.path.clone(), e.mtime);
        if let Some(family) = self.fonts.get(&id) {
            return Shown::Font(e.name, family.clone());
        }
        let names = font_families(&bytes);
        if names.is_empty() {
            return Shown::About(e);
        }
        if let Err(why) = cx
            .text_system()
            .add_fonts(vec![std::borrow::Cow::Owned(bytes)])
        {
            return Shown::Failed(format!("Couldn't load the font: {why}"));
        }
        // The name the system knows it by, of the ones the file gives.
        let all = cx.text_system().all_font_names();
        let family: SharedString = names
            .iter()
            .find(|n| all.contains(n))
            .unwrap_or(&names[0])
            .clone()
            .into();
        self.fonts.insert(id, family.clone());
        Shown::Font(e.name, family)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_isnt_a_font_has_no_family() {
        assert!(font_families(b"not a font").is_empty());
    }

    #[test]
    fn web_fonts_are_unpacked_and_others_kept() {
        assert_eq!(font_data("a.ttf", b"abc".to_vec()).unwrap(), b"abc");
        for name in ["a.woff", "a.WOFF2"] {
            let e = font_data(name, b"not a font".to_vec()).unwrap_err();
            assert!(e.starts_with("Couldn't read the web font"), "{e}");
        }
    }
}
