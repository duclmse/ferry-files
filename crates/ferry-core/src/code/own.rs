//! Formatters the user set in Settings: a command for the files it's for, before any of Ferry's
//! own choice. It's run without a shell; the text goes in and comes back as with the others
//! (`tools`).

use super::{Code, ext, tools};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Formatter {
    /// Extensions and file names: "ex, exs, Dockerfile".
    #[serde(default)]
    pub files: String,
    /// "mix format --stdin-filename {file} -"
    #[serde(default)]
    pub command: String,
}

impl Formatter {
    /// The extensions and names it's for, in lower case and without their dot.
    pub fn kinds(&self) -> Vec<String> {
        self.files
            .split([',', ';', ' '])
            .map(|f| f.trim().trim_start_matches('*').trim_start_matches('.'))
            .filter(|f| !f.is_empty())
            .map(str::to_lowercase)
            .collect()
    }

    /// What's still wrong with it. Looks for the program on the disk.
    pub fn check(&self) -> Result<(), String> {
        let words = split(&self.command)?;
        program(words.first().ok_or("Type the command to run.")?)?;
        safe(&words)?;
        if self.kinds().is_empty() {
            return Err("Type the extensions it's for: ex, exs".into());
        }
        Ok(())
    }
}

/// The first of `all` for a file called `name`, or the language picked.
pub fn of<'a>(all: &'a [Formatter], name: &str, picked: Option<&str>) -> Option<&'a Formatter> {
    let ext = ext(name, picked);
    let name = name.to_lowercase();
    let is = |kind: &String| {
        *kind == ext
            || picked.is_none()
                && name
                    .strip_suffix(kind.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    };
    all.iter()
        .find(|f| !f.command.trim().is_empty() && f.kinds().iter().any(is))
}

pub fn format(own: &Formatter, code: &Code) -> Result<String, String> {
    let words = split(&own.command)?;
    let (first, rest) = words
        .split_first()
        .ok_or("This formatter has no command.")?;
    safe(&words)?;
    let exe = program(first)?;
    let file = tools::file_of(code, &ext(&code.name, code.lang));
    let folder = file.parent().unwrap_or(&file).to_path_buf();
    let args: Vec<OsString> = rest
        .iter()
        .map(|a| filled(a, &[("{file}", &file), ("{folder}", &folder)]))
        .collect();
    let name = exe
        .file_stem()
        .map_or_else(|| first.clone(), |n| n.to_string_lossy().into_owned());
    tools::run_on(&name, &exe, &args, code)
}

/// `arg` with the paths in place of their names.
fn filled(arg: &str, paths: &[(&str, &PathBuf)]) -> OsString {
    let mut out = OsString::new();
    let mut rest = arg;
    while let Some((at, name, path)) = paths
        .iter()
        .filter_map(|(n, p)| Some((rest.find(n)?, *n, *p)))
        .min_by_key(|(at, ..)| *at)
    {
        out.push(&rest[..at]);
        out.push(path);
        rest = &rest[at + name.len()..];
    }
    out.push(rest);
    out
}

/// The command's words; quotes hold one together. A \ is itself, as Windows' paths have it.
fn split(command: &str) -> Result<Vec<String>, String> {
    let mut words = vec![];
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in command.chars() {
        match quote {
            Some(q) if q == c => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    if let Some(q) = quote {
        return Err(format!("The command has a {q} that isn't closed."));
    }
    words.extend(word);
    Ok(words)
}

/// A command that writes the file itself would go past Ferry's version check and backup.
fn safe(words: &[String]) -> Result<(), String> {
    let writes = |w: &&String| {
        let flag = w.split('=').next().unwrap_or_default();
        matches!(flag, "-w" | "--write" | "--in-place" | "--overwrite")
    };
    match words.iter().find(writes) {
        Some(w) if words.iter().any(|w| w.contains("{file}")) => Err(format!(
            "Take {w} out: the formatter would write over the file. It gets the text on its \
             standard input, and Ferry puts in what it prints."
        )),
        _ => Ok(()),
    }
}

/// Where the program is: a whole path (~ is the home folder), or a name looked for where
/// programs are installed.
fn program(word: &str) -> Result<PathBuf, String> {
    let path = match word.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(word),
    };
    if path.is_absolute() {
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!("There's no program at {word}."))
        };
    }
    if word.contains(['/', '\\']) {
        return Err(format!("Write {word}'s whole path, from the disk's root."));
    }
    tools::find(word).ok_or_else(|| format!("{word} isn't installed. Try its whole path."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(files: &str, command: &str) -> Formatter {
        Formatter {
            files: files.into(),
            command: command.into(),
        }
    }

    #[test]
    fn a_formatter_is_for_its_files() {
        let all = [own("ex", ""), own(".ex *.EXS, Dockerfile html.erb", "a")];
        for name in ["a.ex", "A.exs", "dockerfile", "x.html.erb"] {
            assert_eq!(of(&all, name, None), Some(&all[1]), "{name}");
        }
        for name in ["a.erb", "aex", "a.txt", ""] {
            assert_eq!(of(&all, name, None), None, "{name}");
        }
        assert!(of(&all, "a.txt", Some("ex")).is_some());
        assert!(of(&all, "a.ex", Some("txt")).is_none());
    }

    #[test]
    fn a_command_is_words() {
        assert_eq!(
            split(r#" "C:\a b\x.exe"  --p='{file} x' "" "#).unwrap(),
            [r"C:\a b\x.exe", "--p={file} x", ""]
        );
        assert!(split("a 'b").is_err());
        let (f, d) = (PathBuf::from("/a b/c"), PathBuf::from("/a b"));
        let paths = [("{file}", &f), ("{folder}", &d)];
        assert_eq!(
            filled("-x={folder}:{file}{", &paths),
            OsString::from("-x=/a b:/a b/c{")
        );
    }

    #[test]
    fn what_is_wrong_is_said() {
        let missing = if cfg!(windows) {
            "C:/none/x"
        } else {
            "/none/x"
        };
        for (files, command, says) in [
            ("ex", "", "Type the command"),
            ("ex", "bin/x", "whole path"),
            ("ex", missing, "no program"),
            ("ex", "no-such-formatter", "isn't installed"),
        ] {
            let e = own(files, command).check().unwrap_err();
            assert!(e.contains(says), "{e}");
        }
        assert!(safe(&split("x -w {file}").unwrap()).is_err());
        assert!(safe(&split("shfmt -i 4 -filename {file}").unwrap()).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn it_goes_before_ferrys_own() {
        let mut code = Code {
            text: "b\na".into(),
            name: "a.json".into(),
            own: vec![own("json", "/usr/bin/sort")],
            ..Code::default()
        };
        assert_eq!(super::super::format(&code).unwrap(), "a\nb");
        // It's told where the file is.
        code.folder = Some("/x y".into());
        code.own[0].command = "/bin/echo {file}".into();
        assert_eq!(super::super::format(&code).unwrap(), "/x y/a.json");
        // One that prints nothing isn't one that empties the text.
        code.own[0].command = "/usr/bin/true".into();
        assert!(super::super::format(&code).is_err());
        assert!(own("json", "/bin/echo").check().is_ok());
        assert!(own(" ,", "/bin/echo").check().is_err());
    }
}
