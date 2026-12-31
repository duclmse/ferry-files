//! Code laid out (Format) and made small (Minify), for the editor. JSON, XML, CSS and SQL are laid
//! out here; other languages by their own formatter, when the computer has it (`tools`).

use crate::db::script;
use ferry_logic::code::{Layout, css, json, xml};
use std::path::Path;

mod js;
mod own;
pub(crate) mod tools;

pub use own::Formatter;
pub(crate) use tools::find;

/// A text to lay out or make small.
#[derive(Clone, Default)]
pub struct Code {
    pub text: String,
    /// The file's name, which says its language unless `lang` does.
    pub name: String,
    /// The language picked: an extension in `highlight::LANGUAGES`.
    pub lang: Option<&'static str>,
    /// The database an SQL script is for, by its driver's name.
    pub driver: Option<String>,
    /// The computer's folder it's in, whose formatter settings are followed.
    pub folder: Option<std::path::PathBuf>,
    /// The user's own formatters, which go before the ones here.
    pub own: Vec<Formatter>,
    /// The indent of the line it starts on, for a selection.
    pub base: String,
    /// The lines above it, for a selection: an error's line is counted from the file's start.
    pub above: usize,
}

/// The languages told apart here; the rest are `tools`'.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Lang {
    Json,
    JsonLines,
    Xml,
    Css,
    Sql,
    Js,
    Tool(tools::Lang),
}

/// The extension that says the language of a file called `name`, or picked.
fn ext(name: &str, lang: Option<&str>) -> String {
    if let Some(l) = lang {
        return l.to_ascii_lowercase();
    }
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        ".babelrc" | ".eslintrc" | ".jshintrc" | ".swcrc" | "composer.lock" | "flake.lock"
        | "pipfile.lock" | "deno.lock" => "json".into(),
        "cargo.lock" | "poetry.lock" | "uv.lock" | "pipfile" => "toml".into(),
        _ => name
            .rsplit_once('.')
            .map(|(_, e)| e.to_string())
            .unwrap_or_default(),
    }
}

fn lang(name: &str, picked: Option<&str>) -> Option<Lang> {
    let ext = ext(name, picked);
    Some(match ext.as_str() {
        "jsonl" | "ndjson" => Lang::JsonLines,
        "json" | "jsonc" | "geojson" | "ipynb" | "webmanifest" | "map" | "har" | "tfstate"
        | "code-workspace" => Lang::Json,
        "xml" | "svg" | "xsd" | "xsl" | "xslt" | "xhtml" | "plist" | "rss" | "atom" | "opf"
        | "ncx" | "wsdl" | "gpx" | "kml" | "csproj" | "vcxproj" | "props" | "targets" | "resx"
        | "xaml" | "storyboard" | "xib" => Lang::Xml,
        "css" => Lang::Css,
        "sql" => Lang::Sql,
        "js" | "mjs" | "cjs" | "jsx" => Lang::Js,
        e => Lang::Tool(tools::lang(e)?),
    })
}

/// JSON or XML in text of another kind (a request's body selected, a note), by how it starts.
fn guess(text: &str) -> Option<Lang> {
    match text.trim_start().as_bytes().first()? {
        b'{' | b'[' => Some(Lang::Json),
        b'<' => Some(Lang::Xml),
        _ => None,
    }
}

/// Whether Format is offered for a file called `name`, or the language picked.
pub fn formats(name: &str, picked: Option<&str>, own: &[Formatter]) -> bool {
    lang(name, picked).is_some() || own::of(own, name, picked).is_some()
}

/// Whether Minify is.
pub fn minifies(name: &str, picked: Option<&str>) -> bool {
    lang(name, picked).is_some_and(|l| !matches!(l, Lang::Tool(_)))
}

/// `code` laid out. May wait for a formatter: not on the UI thread. The error says what's wrong
/// and where, or which program to install.
pub fn format(code: &Code) -> Result<String, String> {
    laid_out(code).map_err(|e| in_file(e, code.above))
}

fn laid_out(code: &Code) -> Result<String, String> {
    let text = &code.text;
    if let Some(own) = own::of(&code.own, &code.name, code.lang) {
        return own::format(own, code).map(|s| with_end(s, text));
    }
    let layout = Layout::of(text, &code.base);
    let Some(lang) = lang(&code.name, code.lang).or_else(|| guess(text)) else {
        return Err(
            "Format doesn't know this language. Add a formatter for it in Settings > Formatters, \
             or pick another language at the right of the status bar."
                .into(),
        );
    };
    match lang {
        Lang::Json => json::format(text, &layout, false),
        Lang::JsonLines => json::format(text, &layout, true).map(|s| with_end(s, text)),
        Lang::Xml => xml::format(text, &layout),
        Lang::Css => css::format(text, &layout),
        Lang::Sql => script::laid_out(text, code.driver.as_deref().unwrap_or("")),
        Lang::Js => tools::format(tools::Lang::Script, code, "js").map(|s| with_end(s, text)),
        Lang::Tool(l) => {
            tools::format(l, code, &ext(&code.name, code.lang)).map(|s| with_end(s, text))
        }
    }
}

/// `code` without the white space and comments it doesn't need.
pub fn minify(code: &Code) -> Result<String, String> {
    made_small(code).map_err(|e| in_file(e, code.above))
}

fn made_small(code: &Code) -> Result<String, String> {
    let text = &code.text;
    match lang(&code.name, code.lang)
        .filter(|l| !matches!(l, Lang::Tool(_)))
        .or_else(|| guess(text))
    {
        Some(Lang::Json) => json::minify(text),
        Some(Lang::JsonLines) => json::minify(text).map(|s| with_end(s, text)),
        Some(Lang::Xml) => xml::minify(text),
        Some(Lang::Css) => css::minify(text),
        Some(Lang::Sql) => script::minify(text, code.driver.as_deref()),
        Some(Lang::Js) => js::minify(text),
        _ => Err("Minify works on JSON, XML, CSS, JavaScript and SQL.".into()),
    }
}

/// An error's "Line 3" of a selection as the file's own line, `above` more.
fn in_file(e: String, above: usize) -> String {
    let Some(rest) = e.strip_prefix("Line ") else {
        return e;
    };
    let n = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    match rest[..n].parse::<usize>() {
        Ok(line) => format!("Line {}{}", line + above, &rest[n..]),
        Err(_) => e,
    }
}

/// Ends with a line break only if `text` did: a selection's line goes on after it.
fn with_end(mut out: String, text: &str) -> String {
    out.truncate(out.trim_end_matches(['\n', '\r']).len());
    if text.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    out
}

/// The nearest of `names` in `folder` or a folder above it.
fn nearest(folder: &Path, names: &[&str]) -> Option<std::path::PathBuf> {
    folder
        .ancestors()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(name: &str, text: &str) -> Code {
        Code {
            text: text.into(),
            name: name.into(),
            ..Code::default()
        }
    }

    #[test]
    fn a_language_is_known_by_name_or_picked() {
        assert!(formats("a.RS", None, &[]) && !minifies("a.rs", None));
        assert!(formats("composer.lock", None, &[]) && minifies("a.svg", None));
        assert!(!formats("a.txt", None, &[]) && formats("a.txt", Some("json"), &[]));
        assert!(!formats("a.json", Some("txt"), &[]));
        assert!(!formats("", None, &[]));
        // Each language picked is one of the list's.
        for (_, e) in crate::preview::highlight::LANGUAGES {
            let _ = formats("a", Some(e), &[]);
        }
    }

    #[test]
    fn each_kind_is_laid_out_and_made_small() {
        for (name, small, big) in [
            ("a.json", "{\"a\":1}", "{\n  \"a\": 1\n}"),
            ("a.xml", "<a><b/></a>", "<a>\n  <b/>\n</a>"),
            ("a.css", "a{b:c}", "a {\n  b: c;\n}"),
            ("a.sql", "SELECT a,b", "SELECT\n    a,\n    b"),
            // JSON in a request file, selected.
            ("a.http", "[{}]", "[\n  {}\n]"),
        ] {
            assert_eq!(format(&code(name, small)).unwrap(), big);
            assert_eq!(minify(&code(name, big)).unwrap(), small);
        }
        assert_eq!(
            minify(&code("a.jsonl", "[1 ]\n[ 2]\n")).unwrap(),
            "[1]\n[2]\n"
        );
        assert_eq!(minify(&code("a.js", "a  = 1")).unwrap(), "a=1");
        assert!(format(&code("a.txt", "a b")).is_err());
        let part = Code {
            above: 10,
            ..code("a.json", "{\n1}")
        };
        for e in [format(&part), minify(&part)] {
            assert!(e.as_ref().unwrap_err().starts_with("Line 12:"), "{e:?}");
        }
        assert!(minify(&code("a.py", "a = 1")).is_err());
    }
}
