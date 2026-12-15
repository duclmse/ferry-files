//! A reading place carried between views of a chapter that cut it up differently: the preview's
//! blocks, the reading page's, and the chapter's XHTML. A place is the run of words at the top of
//! the view, found again in the other view's words (the one nearest the same fraction of the
//! chapter when they're there more than once); the fraction alone when they aren't found.

/// How many words a place's run has: enough to be told apart, few enough to stay in a short
/// paragraph or two.
pub const RUN: usize = 6;

/// The words of `text`, letters and digits lowercased, each with the byte it starts at.
pub fn words(text: &str) -> Vec<(usize, String)> {
    let mut out = vec![];
    push_words(text, 0, &mut out);
    out
}

fn push_words(text: &str, base: usize, out: &mut Vec<(usize, String)>) {
    let mut cur: Option<(usize, String)> = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            let w = cur.get_or_insert_with(|| (base + i, String::new()));
            w.1.extend(c.to_lowercase());
        } else if let Some(w) = cur.take() {
            out.push(w);
        }
    }
    out.extend(cur);
}

/// The words of an XHTML chapter as a reader shows them, each with its byte in `src`: markup,
/// comments and entities left out, and what's in `head`, `style` and `script`.
pub fn xhtml_words(src: &str) -> Vec<(usize, String)> {
    let mut out = vec![];
    let mut i = 0;
    // Text outside markup is read from here to the next `<`.
    while i < src.len() {
        let rest = &src[i..];
        let Some(lt) = rest.find('<') else {
            push_text(rest, i, &mut out);
            break;
        };
        push_text(&rest[..lt], i, &mut out);
        i += lt;
        let rest = &src[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map_or(rest.len(), |e| e + 3);
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            i += rest.find("]]>").map_or(rest.len(), |e| e + 3);
            continue;
        }
        let end = rest.find('>').map_or(rest.len(), |e| e + 1);
        let name: String = rest[1..end.min(rest.len())]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == ':')
            .collect::<String>()
            .to_ascii_lowercase();
        let name = name.rsplit(':').next().unwrap_or("").to_string();
        i += end;
        // What isn't shown: skipped to its closing tag (unless it closed itself).
        if matches!(name.as_str(), "head" | "style" | "script") && !rest[..end].ends_with("/>") {
            let close = format!("</{name}");
            let after = &src[i..];
            let at = after.to_ascii_lowercase().find(&close);
            i += at.map_or(after.len(), |a| {
                a + after[a..].find('>').map_or(after.len() - a, |e| e + 1)
            });
        }
    }
    out
}

/// Text between tags: entities (`&amp;`, `&#233;`) are taken as breaks between words.
fn push_text(text: &str, base: usize, out: &mut Vec<(usize, String)>) {
    let mut from = 0;
    while let Some(a) = text[from..].find('&') {
        let a = from + a;
        push_words(&text[from..a], base + from, out);
        from = text[a..].find(';').map_or(text.len(), |e| a + e + 1);
    }
    push_words(&text[from..], base + from, out);
}

/// The run of words from the `from`th of `words` on, to be looked for in another view.
pub fn key<T>(words: &[(T, String)], from: usize) -> Vec<String> {
    words
        .iter()
        .skip(from)
        .take(RUN)
        .map(|(_, w)| w.clone())
        .collect()
}

/// Where `key` starts in `words` (an index in it): the place nearest the `near`th word when it's
/// there more than once. None when it isn't there, or there's no key.
pub fn find<T>(words: &[(T, String)], key: &[String], near: usize) -> Option<usize> {
    if key.is_empty() || key.len() > words.len() {
        return None;
    }
    (0..=words.len() - key.len())
        .filter(|&i| key.iter().zip(&words[i..]).all(|(k, (_, w))| k == w))
        .min_by_key(|&i| i.abs_diff(near))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(w: &[(usize, String)]) -> Vec<&str> {
        w.iter().map(|(_, s)| s.as_str()).collect()
    }

    #[test]
    fn words_are_lowercased_with_their_bytes() {
        let w = words("Hello, wörld 42!");
        assert_eq!(plain(&w), ["hello", "wörld", "42"]);
        assert_eq!(w[1].0, 7);
    }

    #[test]
    fn xhtml_words_leave_out_markup_and_what_isnt_shown() {
        let src = "<html><head><title>No</title><style>p{a:b}</style></head>\
                   <body><!-- not --><p class=\"x\">Tom&amp;Jerry <b>ran</b></p>\
                   <script>var x</script><p>away</p></body></html>";
        let w = xhtml_words(src);
        assert_eq!(plain(&w), ["tom", "jerry", "ran", "away"]);
        assert_eq!(&src[w[2].0..w[2].0 + 3], "ran");
    }

    #[test]
    fn a_run_is_found_nearest_where_it_was() {
        let w = words("a b c x a b c y a b c");
        let k = key(&w, 8);
        assert_eq!(k, ["a", "b", "c"]);
        assert_eq!(find(&w, &k, 8), Some(8));
        assert_eq!(find(&w, &k, 3), Some(4));
        assert_eq!(find(&w, &["q".to_string()], 0), None);
        assert_eq!(find(&w, &[], 0), None);
    }

    #[test]
    fn a_run_crosses_blocks() {
        // A reader's words tagged with their block: the run starts in the short block 1.
        let blocks = ["One two", "Three", "four five six seven"];
        let tagged: Vec<(usize, String)> = blocks
            .iter()
            .enumerate()
            .flat_map(|(b, t)| words(t).into_iter().map(move |(_, w)| (b, w)))
            .collect();
        let k = key(&xhtml_words("<p>Three</p><p>four five six seven</p>"), 0);
        let at = find(&tagged, &k, 0).map(|i| tagged[i].0);
        assert_eq!(at, Some(1));
    }
}
