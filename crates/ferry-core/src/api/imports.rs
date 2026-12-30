//! What a request's script imports from the files beside it: Lua's `require` (`lua.rs`) and
//! JavaScript's `import` (`bun.rs`). Request files come from anywhere, so only scripts of the
//! same language in the request file's folder, or below it, are read.

use std::path::{Component, Path};

/// The most files a script may import, and the biggest.
pub const FILES: usize = 200;
const FILE_MAX: u64 = 4 << 20;

/// The folder of file `name`, as `read` names them; "" for a script in the request file itself.
pub fn folder(name: &str) -> &Path {
    Path::new(name).parent().unwrap_or(Path::new(""))
}

/// The script at `path`, looked for from `folder` of the request file's folder `dir`: its name from
/// `dir`, and its text. `endings` are the files taken, which `path` may leave out.
pub fn read(
    dir: Option<&Path>,
    folder: &Path,
    path: &str,
    endings: &[&str],
) -> Result<(String, String), String> {
    let cant = |e: &str| format!("A script can't import {path}: {e}");
    let dir = dir.ok_or_else(|| cant("that's only for .http files on this computer."))?;
    let root = std::fs::canonicalize(dir).map_err(|e| cant(&e.to_string()))?;
    let at = root.join(folder).join(path).into_os_string();
    // The same words for a file outside it, so as not to tell a script what's there.
    let none = || cant("there's no such file in the request file's folder.");
    let file = std::iter::once("")
        .chain(endings.iter().copied())
        .find_map(|ending| {
            let mut at = at.clone();
            at.push(ending);
            std::fs::canonicalize(at).ok().filter(|p| p.is_file())
        })
        .ok_or_else(none)?;
    let name = file.strip_prefix(&root).map_err(|_| none())?;
    let ending = file.extension().and_then(|e| e.to_str());
    if !endings.iter().any(|e| e.strip_prefix('.') == ending) {
        let kinds = endings[..endings.len().min(2)].join(" or ");
        return Err(cant(&format!("it isn't a {kinds} file.")));
    }
    if file.metadata().is_ok_and(|m| m.len() > FILE_MAX) {
        return Err(cant(&format!("it's over {} MB.", FILE_MAX >> 20)));
    }
    let text = std::fs::read_to_string(&file).map_err(|e| cant(&e.to_string()))?;
    let parts: Vec<_> = (name.components())
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy()),
            _ => None,
        })
        .collect();
    Ok((parts.join("/"), text))
}
