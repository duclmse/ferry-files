//! Code laid out (Format) and made small (Minify), for the languages done without a program of
//! their own: JSON, XML and CSS. Each reads the text as pieces and writes the same pieces with
//! other white space between them, so names, numbers and strings stay as they were typed. Text that
//! doesn't parse is an error naming the line, never a guess.

pub mod css;
pub mod json;
pub mod xml;

/// How a text is laid out.
pub struct Layout {
    /// One step in.
    pub step: String,
    /// What each line but the first starts with: the indent of the line a selection is on.
    pub base: String,
}

impl Layout {
    /// The text's own step (a tab, or its first indented line's spaces), else two spaces.
    /// `base`: the indent of the line the text starts on.
    pub fn of(text: &str, base: &str) -> Layout {
        let step = text
            .lines()
            .skip(1)
            .find_map(|l| {
                let indent = &l[..l.len() - l.trim_start_matches([' ', '\t']).len()];
                let own = indent.strip_prefix(base).unwrap_or(indent);
                match own.as_bytes().first()? {
                    _ if own.len() == l.len() => None,
                    b'\t' => Some("\t".to_string()),
                    _ => {
                        let n = own.bytes().take_while(|b| *b == b' ').count();
                        matches!(n, 2..=8).then(|| " ".repeat(n))
                    }
                }
            })
            .unwrap_or_else(|| "  ".into());
        Layout {
            step,
            base: base.into(),
        }
    }

    /// A new line, `depth` steps in.
    fn line(&self, out: &mut String, depth: usize) {
        out.push('\n');
        out.push_str(&self.base);
        for _ in 0..depth {
            out.push_str(&self.step);
        }
    }
}

/// The number of the line at byte `at`, from 1.
pub fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_step_is_the_texts_own() {
        assert_eq!(Layout::of("{\n\t\"a\": 1\n}", "").step, "\t");
        assert_eq!(Layout::of("{\n\n    \"a\": 1\n}", "").step, "    ");
        assert_eq!(Layout::of("{\n    \"a\": 1\n  }", "  ").step, "  ");
        assert_eq!(Layout::of("{\"a\": 1}", "").step, "  ");
    }
}
