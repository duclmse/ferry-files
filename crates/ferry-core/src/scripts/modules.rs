//! `require`: a script takes Lua code kept in other files of its scripts folder. `require("util")`
//! runs `util.lua` once and gives what it returned; `require("comics.pages")` is
//! `comics/pages.lua`. Modules are looked for in the script's folder, then each folder above it up
//! to the scripts folder it was found in, and in each of them in its `lib` folder too (which Run
//! script doesn't list). Only `.lua` files are read, never written: Lua's own `package` and its
//! search paths, which reach any file and C libraries, aren't given.

use super::*;
use std::path::{Path, PathBuf};

/// Biggest module read.
const MODULE_MAX: u64 = 4 * 1024 * 1024;

/// Where a script's modules are looked for.
#[derive(Clone, Debug)]
pub(super) struct Modules {
    /// The script's folder.
    pub(super) dir: PathBuf,
    /// The scripts folder (or place) it was found in: the last folder looked in.
    pub(super) root: PathBuf,
}

impl Modules {
    /// For the script at `script`, found in `root`; looking in its own folder only when it isn't
    /// in `root`.
    pub(super) fn of(script: &Path, root: Option<&Path>) -> Option<Modules> {
        let dir = script.parent()?.to_path_buf();
        let root = root
            .filter(|r| dir.starts_with(r))
            .map_or_else(|| dir.clone(), Path::to_path_buf);
        Some(Modules { dir, root })
    }

    /// The folders looked in, in turn: the script's, up to the root's, each with its `lib`.
    fn folders(&self) -> Vec<PathBuf> {
        let mut out = vec![];
        let mut at = Some(self.dir.as_path());
        while let Some(d) = at {
            out.push(d.to_path_buf());
            out.push(d.join("lib"));
            if d == self.root {
                break;
            }
            at = d.parent().filter(|p| p.starts_with(&self.root));
        }
        out
    }

    /// The file of module `name` ("util", "comics.pages"): `<folder>/util.lua`, or
    /// `<folder>/util/init.lua`.
    fn find(&self, parts: &[&str]) -> Option<PathBuf> {
        let rel: PathBuf = parts.iter().collect();
        self.folders().into_iter().find_map(|f| {
            let mut file = f.join(&rel);
            file.as_mut_os_string().push(".lua");
            [file, f.join(&rel).join("init.lua")]
                .into_iter()
                .find(|p| p.is_file())
        })
    }

    /// `path` as the module's name in errors: from the root, with `/`.
    fn shown(&self, path: &Path) -> String {
        let rel = path.strip_prefix(&self.root).unwrap_or(path);
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
    }
}

/// Lua's side of `require`: each module run once, its result kept; one required while it's
/// still loading is an error rather than an endless loop. It gives (true, module) or
/// (false, why), for `lifted`, so errors point at the line requiring, even `return require(…)`.
/// A module's own errors already name its line, and pass as they are.
const REQUIRE: &str = r#"
local find = ...
local loaded, loading = {}, {}
return function(name)
  if type(name) ~= "string" then
    return false, "require takes a module's name, as require(\"util\") for util.lua"
  end
  local got = loaded[name]
  if got ~= nil then return true, got end
  if loading[name] then
    return false, name .. " is required again while it loads: two modules require each other"
  end
  local ok, chunk, path = find(name)
  if not ok then return false, chunk end
  loading[name] = true
  local ran, r = pcall(chunk, name, path)
  loading[name] = nil
  if not ran then error(r, 0) end
  if r == nil then r = true end
  loaded[name] = r
  return true, r
end
"#;

/// Sets the global `require`, finding modules as `m` says (none: there are none to find).
pub(super) fn install(lua: &Lua, m: Option<Modules>) -> mlua::Result<()> {
    let find = func(lua, move |lua, name: String| {
        let parts: Vec<&str> = name.split('.').collect();
        if parts
            .iter()
            .any(|p| p.is_empty() || p.contains(['/', '\\', ':']) || p.trim() != *p)
        {
            return Err(fail(format!(
                "“{name}” isn't a module's name: give one like \"util\" (util.lua) or \"comics.pages\" (comics/pages.lua)."
            )));
        }
        let Some(m) = &m else {
            return Err(fail(format!(
                "There's no module {name}: only a script in a scripts folder can require one."
            )));
        };
        let Some(path) = m.find(&parts) else {
            return Err(fail(format!(
                "There's no module {name}: put {}.lua beside the script, in a folder above it in the scripts folder, or in a lib folder of one of them.",
                parts.join("/")
            )));
        };
        let shown = m.shown(&path);
        let size = std::fs::metadata(&path).map(|md| md.len()).unwrap_or(0);
        if size > MODULE_MAX {
            return Err(fail(format!(
                "The module {shown} is over {} MB.",
                MODULE_MAX / 1024 / 1024
            )));
        }
        let code = std::fs::read_to_string(&path)
            .map_err(|e| fail(format!("Can't read the module {shown}: {e}")))?;
        // "@": named as a file, so its errors say "lib/util.lua:3:".
        let chunk = lua
            .load(code)
            .set_name(format!("@{shown}"))
            .into_function()?;
        Ok((chunk, crate::platform::app_path(&path)))
    })?;
    let require: mlua::Function = lua.load(REQUIRE).set_name("=require").call(find)?;
    lua.globals().set("require", lifted(lua, require)?)
}
