//! Languages' own formatters (rustfmt, gofmt, oxfmt, prettier…): the text goes in on standard input and
//! comes back on standard output, so nothing on the disk changes.
//!
//! A folder opened may be anyone's, so nothing in it is run: a formatter is looked for only where
//! programs are installed (not `node_modules`), and runs in the scratch folder, where rustup
//! doesn't see the folder's `rust-toolchain.toml`. Settings that are only data are followed.

use super::{Code, nearest};
use crate::platform;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lang {
    Rust,
    Go,
    Python,
    /// Languages with braces clang-format knows.
    C,
    /// JavaScript and TypeScript: oxfmt, or prettier.
    Script,
    /// What prettier does besides: SCSS, HTML, Markdown, YAML…
    Web,
    Shell,
    Toml,
    Lua,
    Terraform,
}

pub fn lang(ext: &str) -> Option<Lang> {
    Some(match ext {
        "rs" => Lang::Rust,
        "go" => Lang::Go,
        "py" | "pyi" | "pyw" => Lang::Python,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" | "m" | "mm" | "java" | "cs"
        | "proto" => Lang::C,
        "ts" | "mts" | "cts" | "tsx" => Lang::Script,
        "scss" | "less" | "html" | "htm" | "vue" | "md" | "markdown" | "yaml" | "yml"
        | "graphql" | "gql" => Lang::Web,
        "sh" | "bash" => Lang::Shell,
        "toml" => Lang::Toml,
        "lua" => Lang::Lua,
        "tf" | "tfvars" => Lang::Terraform,
        _ => return None,
    })
}

/// The formatters of a language, the first one installed used, and how to get one.
fn programs(lang: Lang) -> (&'static [&'static str], &'static str) {
    match lang {
        Lang::Rust => (
            &["rustfmt"],
            "rustfmt (with Rust, rustup component add rustfmt)",
        ),
        Lang::Go => (&["gofmt"], "gofmt (it comes with Go)"),
        Lang::Python => (&["ruff", "black"], "ruff or black"),
        Lang::C => (&["clang-format"], "clang-format (it comes with LLVM)"),
        Lang::Script => (
            &["oxfmt", "prettier"],
            "oxfmt or prettier (npm install -g oxfmt)",
        ),
        Lang::Web => (&["prettier"], "prettier (npm install -g prettier)"),
        Lang::Shell => (&["shfmt"], "shfmt"),
        Lang::Toml => (&["taplo"], "taplo"),
        Lang::Lua => (&["stylua"], "StyLua"),
        Lang::Terraform => (&["terraform", "tofu"], "Terraform or OpenTofu"),
    }
}

/// A formatter that takes longer is stopped.
const WAIT: Duration = Duration::from_secs(30);

pub fn format(lang: Lang, code: &Code, ext: &str) -> Result<String, String> {
    let (names, get) = programs(lang);
    let mut names = names.to_vec();
    // A folder laid out by prettier stays so.
    if lang == Lang::Script && code.folder.as_deref().is_some_and(prettier_folder) {
        names.reverse();
    }
    let Some((name, exe)) = names.iter().find_map(|n| Some((*n, find(n)?))) else {
        return Err(format!(
            "Format needs a program that isn't installed: {get}. Install it, and format again."
        ));
    };
    let args = args(name, &file_of(code, ext), code.folder.as_deref())?;
    run_on(name, &exe, &args, code)
}

/// The path a formatter is told, not a file it reads: its name says the language, its folder
/// where settings are.
pub fn file_of(code: &Code, ext: &str) -> PathBuf {
    let file = match (&code.lang, code.name.is_empty()) {
        (None, false) => code.name.clone(),
        _ => format!("text.{ext}"),
    };
    let folder = code.folder.clone().unwrap_or_else(std::env::temp_dir);
    folder.join(file)
}

/// What a formatter makes of `code`.
pub fn run_on(name: &str, exe: &Path, args: &[OsString], code: &Code) -> Result<String, String> {
    let out = run(name, exe, args, &code.text, &std::env::temp_dir(), WAIT).map_err(|e| {
        if code.above > 0 {
            format!("{e} (Lines are counted from the start of the selection.)")
        } else {
            e
        }
    })?;
    // One that changes files in place, or was told to only check, prints nothing.
    if out.trim().is_empty() && !code.text.trim().is_empty() {
        return Err(format!(
            "{name} gave nothing back, so the text is as it was. It has to print what it lays out."
        ));
    }
    // On Windows some (rustfmt) end lines with CRLF when the text has no line break to go by.
    Ok(match code.text.contains('\r') {
        true => out,
        false => out.replace("\r\n", "\n"),
    })
}

fn args(name: &str, path: &Path, folder: Option<&Path>) -> Result<Vec<OsString>, String> {
    let with = |flag: &str| {
        let mut a = OsString::from(flag);
        a.push(path);
        a
    };
    let settings = |names: &[&str]| folder.and_then(|f| nearest(f, names));
    Ok(match name {
        "rustfmt" => {
            let mut a = vec!["--edition".into(), edition(folder).into()];
            if let Some(c) = settings(&[".rustfmt.toml", "rustfmt.toml"]) {
                a.extend(["--config-path".into(), c.into()]);
            }
            a
        }
        "ruff" => vec![
            "format".into(),
            "--stdin-filename".into(),
            path.into(),
            "-".into(),
        ],
        "black" => vec![
            "-q".into(),
            "--stdin-filename".into(),
            path.into(),
            "-".into(),
        ],
        "clang-format" => vec![with("--assume-filename=")],
        "prettier" => {
            let mut a = vec!["--stdin-filepath".into(), path.into()];
            match folder.map(prettier_settings).transpose()?.flatten() {
                Some(c) => a.extend(["--config".into(), c.into()]),
                None => a.push("--no-config".into()),
            }
            a
        }
        "oxfmt" => {
            let mut a = vec![with("--stdin-filepath=")];
            if let Some(c) = folder.map(oxfmt_settings).transpose()?.flatten() {
                let mut flag = OsString::from("--config=");
                flag.push(c);
                a.push(flag);
            }
            a
        }
        "shfmt" => vec!["-filename".into(), path.into()],
        "taplo" => {
            let mut a: Vec<OsString> = vec!["format".into()];
            if let Some(c) = settings(&[".taplo.toml", "taplo.toml"]) {
                a.extend(["--config".into(), c.into()]);
            }
            a.push("-".into());
            a
        }
        "stylua" => {
            let mut a: Vec<OsString> = vec![];
            if let Some(c) = settings(&["stylua.toml", ".stylua.toml"]) {
                a.extend(["--config-path".into(), c.into()]);
            }
            a.push("-".into());
            a
        }
        "terraform" | "tofu" => vec!["fmt".into(), "-".into()],
        _ => vec![],
    })
}

/// The Rust edition of the nearest `Cargo.toml` that says one, else the newest.
fn edition(folder: Option<&Path>) -> String {
    folder
        .into_iter()
        .flat_map(Path::ancestors)
        .filter_map(|d| std::fs::read_to_string(d.join("Cargo.toml")).ok())
        .find_map(|t| {
            t.lines().find_map(|l| {
                let v = l.trim().strip_prefix("edition")?.trim_start();
                let v = v.strip_prefix('=')?.trim_start().strip_prefix('"')?;
                let v = v.split('"').next()?;
                matches!(v, "2015" | "2018" | "2021" | "2024").then(|| v.to_string())
            })
        })
        .unwrap_or_else(|| "2024".into())
}

/// prettier's settings, data and code.
const PRETTIER_DATA: &[&str] = &[
    ".prettierrc",
    ".prettierrc.json",
    ".prettierrc.yaml",
    ".prettierrc.yml",
    ".prettierrc.json5",
    ".prettierrc.toml",
];
const PRETTIER_CODE: &[&str] = &[
    ".prettierrc.js",
    ".prettierrc.mjs",
    ".prettierrc.cjs",
    ".prettierrc.ts",
    ".prettierrc.mts",
    ".prettierrc.cts",
    "prettier.config.js",
    "prettier.config.mjs",
    "prettier.config.cjs",
    "prettier.config.ts",
    "prettier.config.mts",
    "prettier.config.cts",
];

/// The prettier settings nearest to `folder`. Some are code, or name plugins, which are code too:
/// those aren't followed, and laying the file out in another style would be wrong, so it's an
/// error.
fn prettier_settings(folder: &Path) -> Result<Option<PathBuf>, String> {
    let code = |p: &Path| {
        Err(format!(
            "Not formatted: this folder's prettier settings run code ({}), and Ferry doesn't run a \
             folder's code. Run prettier in a terminal.",
            p.display()
        ))
    };
    for dir in folder.ancestors() {
        // package.json comes first, as prettier looks.
        let package = dir.join("package.json");
        if let Some(own) = std::fs::read(&package)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v.get("prettier").cloned())
        {
            // Named inside package.json, prettier reads them from it with `--config`.
            return if own.is_object() && is_data(&own.to_string()) {
                Ok(Some(package))
            } else {
                code(&package)
            };
        }
        if let Some(p) = PRETTIER_DATA
            .iter()
            .map(|n| dir.join(n))
            .find(|p| p.is_file())
        {
            return match std::fs::read_to_string(&p) {
                Ok(t) if is_data(&t) => Ok(Some(p)),
                _ => code(&p),
            };
        }
        if let Some(p) = PRETTIER_CODE
            .iter()
            .map(|n| dir.join(n))
            .find(|p| p.is_file())
        {
            return code(&p);
        }
    }
    Ok(None)
}

/// oxfmt's settings, data and code.
const OXFMT_DATA: &[&str] = &[".oxfmtrc.json", ".oxfmtrc.jsonc"];
const OXFMT_CODE: &[&str] = &[
    "oxfmt.config.ts",
    "oxfmt.config.mts",
    "oxfmt.config.cts",
    "oxfmt.config.js",
    "oxfmt.config.mjs",
    "oxfmt.config.cjs",
];

/// The oxfmt settings nearest to `folder`; as with prettier's, ones that are code are an error.
fn oxfmt_settings(folder: &Path) -> Result<Option<PathBuf>, String> {
    for dir in folder.ancestors() {
        if let Some(p) = OXFMT_DATA.iter().map(|n| dir.join(n)).find(|p| p.is_file()) {
            return match std::fs::read_to_string(&p) {
                Ok(t) if is_data(&t) => Ok(Some(p)),
                _ => Err(format!(
                    "Not formatted: this folder's oxfmt settings name plugins ({}), and Ferry \
                     doesn't run a folder's code. Run oxfmt in a terminal.",
                    p.display()
                )),
            };
        }
        if let Some(p) = OXFMT_CODE.iter().map(|n| dir.join(n)).find(|p| p.is_file()) {
            return Err(format!(
                "Not formatted: this folder's oxfmt settings run code ({}), and Ferry doesn't \
                 run a folder's code. Run oxfmt in a terminal.",
                p.display()
            ));
        }
    }
    Ok(None)
}

/// Whether the folder has prettier's settings nearer than oxfmt's, or only those.
fn prettier_folder(folder: &Path) -> bool {
    let has = |dir: &Path, names: &[&str]| names.iter().any(|n| dir.join(n).is_file());
    folder
        .ancestors()
        .find_map(|dir| {
            if has(dir, OXFMT_DATA) || has(dir, OXFMT_CODE) {
                return Some(false);
            }
            let package = std::fs::read(dir.join("package.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                .is_some_and(|v| v.get("prettier").is_some());
            (package || has(dir, PRETTIER_DATA) || has(dir, PRETTIER_CODE)).then_some(true)
        })
        .unwrap_or(false)
}

/// Whether prettier settings are options alone: not the name of a package of them, no plugins and
/// no parser of their own. An escape could hide those words.
fn is_data(text: &str) -> bool {
    text.trim().is_empty()
        || text.contains([':', '='])
            && !["plugin", "parser", "\\", "$ref", "!!", "&", "<<"]
                .iter()
                .any(|w| text.contains(w))
}

/// The program, where programs are installed: an app started from the Dock has a short PATH.
pub fn find(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                // "." and "node_modules/.bin" would be whatever folder it runs in.
                .filter(|d| {
                    d.is_absolute() && !d.components().any(|c| c.as_os_str() == "node_modules")
                })
                .collect()
        })
        .unwrap_or_default();
    let home = dirs::home_dir().unwrap_or_default();
    dirs.push(home.join(".cargo").join("bin"));
    dirs.push(home.join("go").join("bin"));
    dirs.push(home.join(".bun").join("bin"));
    if cfg!(windows) {
        dirs.extend(dirs::config_dir().map(|d| d.join("npm")));
        dirs.push(home.join("scoop").join("shims"));
        dirs.push(r"C:\Program Files\LLVM\bin".into());
        dirs.push(r"C:\Program Files\Go\bin".into());
        dirs.push(r"C:\Program Files\Git\cmd".into());
    } else {
        dirs.push(home.join(".local").join("bin"));
        dirs.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/opt/homebrew/opt/llvm/bin",
                "/usr/local/opt/llvm/bin",
                "/usr/local/go/bin",
                "/usr/bin",
            ]
            .map(PathBuf::from),
        );
    }
    // npm's programs are .cmd files on Windows.
    let files: Vec<String> = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd")]
    } else {
        vec![name.into()]
    };
    dirs.iter()
        .flat_map(|d| files.iter().map(move |f| d.join(f)))
        .find(|p| p.is_file())
}

/// Runs a formatter on `text` in `dir`, stopped after `wait`.
fn run(
    name: &str,
    exe: &Path,
    args: &[OsString],
    text: &str,
    dir: &Path,
    wait: Duration,
) -> Result<String, String> {
    let mut cmd = platform::command(exe);
    // prettier is a script node runs, which is installed beside it.
    if let Some(beside) = exe.parent() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let all = std::iter::once(beside.to_path_buf()).chain(std::env::split_paths(&path));
        if let Ok(p) = std::env::join_paths(all) {
            cmd.env("PATH", p);
        }
    }
    let mut child = cmd
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Can't start {name}: {e}"))?;
    let (Some(mut to), Some(mut from), Some(mut errs)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(format!("Can't start {name}."));
    };
    let text = text.as_bytes().to_vec();
    // Written and read at once, or both sides could wait on a full pipe. One that stops reading
    // early says why in its answer, so a write that fails isn't an error itself.
    let write = std::thread::spawn(move || drop(to.write_all(&text)));
    let out = std::thread::spawn(move || {
        let mut b = vec![];
        from.read_to_end(&mut b).map(|_| b)
    });
    let err = std::thread::spawn(move || {
        let mut b = vec![];
        let _ = errs.read_to_end(&mut b);
        b
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() < wait => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{name} didn't finish in {} seconds and was stopped.",
                    wait.as_secs()
                ));
            }
            Err(e) => return Err(format!("{name}: {e}")),
        }
    };
    let _ = write.join();
    let err = err.join().unwrap_or_default();
    if !status.success() {
        return Err(format!("{name}: {}", said(&String::from_utf8_lossy(&err))));
    }
    let out = out
        .join()
        .ok()
        .and_then(Result::ok)
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or_else(|| format!("Can't read what {name} gave back."))?;
    Ok(out)
}

/// The start of what a program said went wrong, without its colours.
fn said(err: &str) -> String {
    let mut plain = String::new();
    let mut chars = err.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    let lines: Vec<&str> = plain
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != "|")
        .take(3)
        .collect();
    if lines.is_empty() {
        return "it failed without saying why.".into();
    }
    lines.join(" ").chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folders_settings_are_followed_when_they_are_data() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("a/b");
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, text: &str| std::fs::write(tmp.path().join(name), text).unwrap();
        assert_eq!(edition(Some(&dir)), "2024");
        std::fs::write(tmp.path().join("a/Cargo.toml"), "edition.workspace = true").unwrap();
        put("Cargo.toml", "[package]\nedition = \"2018\"\n");
        assert_eq!(edition(Some(&dir)), "2018");
        put("rustfmt.toml", "");
        let a = args("rustfmt", &dir.join("a.rs"), Some(&dir)).unwrap();
        assert_eq!(a[3], tmp.path().join("rustfmt.toml").as_os_str());

        put(".prettierrc", "{\"singleQuote\": true}");
        assert_eq!(
            prettier_settings(&dir).unwrap(),
            Some(tmp.path().join(".prettierrc"))
        );
        for bad in [
            "\"@a/config\"",
            "plugins:\n - ./x.js",
            "{\"plu\\u0067ins\": []}",
        ] {
            put(".prettierrc", bad);
            assert!(prettier_settings(&dir).is_err(), "{bad}");
        }
        std::fs::remove_file(tmp.path().join(".prettierrc")).unwrap();
        put("prettier.config.mjs", "");
        assert!(prettier_settings(&dir).is_err());
        put("package.json", "{\"prettier\": {\"semi\": false}}");
        assert_eq!(
            prettier_settings(&dir).unwrap(),
            Some(tmp.path().join("package.json"))
        );
        put("package.json", "{\"prettier\": \"./x.js\"}");
        assert!(prettier_settings(&dir).is_err());

        // JavaScript is prettier's where its settings are nearer than oxfmt's.
        assert!(prettier_folder(&dir));
        assert_eq!(oxfmt_settings(&dir).unwrap(), None);
        std::fs::write(tmp.path().join("a/.oxfmtrc.json"), "{\"semi\": false}").unwrap();
        assert!(!prettier_folder(&dir));
        let a = args("oxfmt", &dir.join("a.ts"), Some(&dir)).unwrap();
        let mut said = OsString::from("--config=");
        said.push(tmp.path().join("a").join(".oxfmtrc.json"));
        assert_eq!(a[1], said);
        std::fs::write(tmp.path().join("a/.oxfmtrc.json"), "{\"plugins\": [\"x\"]}").unwrap();
        assert!(oxfmt_settings(&dir).is_err());
        std::fs::remove_file(tmp.path().join("a/.oxfmtrc.json")).unwrap();
        std::fs::write(dir.join("oxfmt.config.ts"), "").unwrap();
        assert!(oxfmt_settings(&dir).is_err());
        assert!(!prettier_folder(&dir));
    }

    #[test]
    fn what_a_program_says_is_kept_short() {
        assert_eq!(
            said("\u{1b}[31merror\u{1b}[0m: a\n\n  |\n b\nc\nd"),
            "error: a b c"
        );
        assert!(said("").contains("without saying why"));
    }

    #[cfg(unix)]
    #[test]
    fn a_program_is_given_the_text_and_stopped_when_slow() {
        let sh = |script: &str, text: &str, ms| {
            run(
                "sh",
                Path::new("/bin/sh"),
                &["-c".into(), script.into()],
                text,
                &std::env::temp_dir(),
                Duration::from_millis(ms),
            )
        };
        // More than a pipe holds, both ways.
        let big = "é\n".repeat(200_000);
        assert_eq!(sh("cat", &big, 20_000).unwrap(), big);
        assert_eq!(
            sh("echo no >&2; exit 1", &big, 20_000).unwrap_err(),
            "sh: no"
        );
        assert!(sh("exec sleep 5", "", 100).unwrap_err().contains("stopped"));
    }

    /// With the formatters this computer has; one it lacks is passed over.
    #[test]
    fn installed_formatters_lay_code_out() {
        for (l, prog, name, text, want) in [
            (Lang::Rust, "rustfmt", "a.rs", "fn  a( ){}", "fn a() {}\n"),
            (
                Lang::Go,
                "gofmt",
                "a.go",
                "package a\nvar  x=1",
                "package a\n\nvar x = 1\n",
            ),
            (Lang::C, "clang-format", "a.c", "int  a ;\n", "int a;\n"),
            (
                Lang::Script,
                "oxfmt",
                "a.ts",
                "const  a:number=1",
                "const a: number = 1;\n",
            ),
        ] {
            // A rustup proxy without its component is found but can't run.
            let Some(exe) = find(prog) else { continue };
            if !platform::command(&exe)
                .arg("--help")
                .output()
                .is_ok_and(|o| o.status.success() || prog == "gofmt")
            {
                continue;
            }
            let code = |text: &str| Code {
                text: text.into(),
                name: name.into(),
                ..Code::default()
            };
            assert_eq!(format(l, &code(text), "").unwrap(), want, "{prog}");
        }
    }
}
