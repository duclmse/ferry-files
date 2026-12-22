//! Environment variables in paths: %VAR% on Windows, $VAR and ~ elsewhere.

use super::*;

/// A path typed for the computer with its shorthand filled in, as an app path when it's then a
/// whole path: `~` (the home folder) on every system, and environment variables as the system
/// writes them, `%NAME%` on Windows and `$NAME` or `${NAME}` elsewhere. Variables that aren't
/// set stay as typed.
pub fn expand(text: &str) -> String {
    expand_with(text, cfg!(windows), dirs::home_dir().as_deref(), |name| {
        std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
    })
}

/// A path of the computer's written as the system writes it, as an app path, with nothing
/// expanded: `C:\\Users\\me\\a.jpg` is `/C:/Users/me/a.jpg` and `\\\\nas\\Photos` is `//nas/Photos` on
/// Windows; elsewhere a path is the app's already. `$`, `%` and `~` stay as they are, as they
/// can be in a name (`expand` fills them in). One starting with `/` is an app path already; on
/// Windows its `\\`s are `/`s, as no name there can have one. A relative one stays relative,
/// for `Device` to refuse, as does `\\Users` on Windows: its drive would be the app's own
/// working folder's. Scripts' `ferry.app_path`.
pub fn text_app_path(text: &str) -> String {
    text_app_path_with(text, cfg!(windows))
}

pub(super) fn text_app_path_with(text: &str, windows: bool) -> String {
    if text.starts_with('/') {
        return if windows {
            text.replace('\\', "/")
        } else {
            text.to_string()
        };
    }
    if windows && text.starts_with('\\') && !text.starts_with(r"\\") {
        return text.to_string();
    }
    expand_with(text, windows, None, |_| None)
}

pub(super) fn expand_with(
    text: &str,
    windows: bool,
    home: Option<&Path>,
    var: impl Fn(&str) -> Option<String>,
) -> String {
    let mut out = match (text.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            format!("{}{rest}", home.display())
        }
        _ => text.to_string(),
    };
    out = if windows {
        windows_vars(&out, &var)
    } else {
        unix_vars(&out, &var)
    };
    let whole = if windows {
        let b = out.as_bytes();
        (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || out.starts_with(r"\\")
    } else {
        out.starts_with('/')
    };
    if !whole {
        return if windows { out.replace('\\', "/") } else { out };
    }
    if windows {
        // As `app_path` has it on Windows, written out here so it's tested on every system.
        if let Some(unc) = out.strip_prefix(r"\\") {
            return format!("//{}", unc.replace('\\', "/").trim_end_matches('/'));
        }
        let p = out.replace('\\', "/");
        return format!("/{}", p.trim_end_matches('/'));
    }
    out
}

/// `%NAME%` replaced by the variable's value, when it's set.
pub(super) fn windows_vars(s: &str, var: &impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        match after.find('%').map(|end| (&after[..end], end)) {
            Some((name, end)) if !name.is_empty() => match var(name) {
                Some(v) => {
                    out.push_str(&v);
                    rest = &after[end + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `$NAME` and `${NAME}` replaced by the variable's value, when it's set.
pub(super) fn unix_vars(s: &str, var: &impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, len) = match after.strip_prefix('{') {
            Some(b) => match b.find('}') {
                Some(end) => (&b[..end], end + 2),
                None => ("", 0),
            },
            None => {
                let end = after
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(after.len());
                (&after[..end], end)
            }
        };
        match (!name.is_empty()).then(|| var(name)).flatten() {
            Some(v) => {
                out.push_str(&v);
                rest = &after[len..];
            }
            None => {
                out.push('$');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
