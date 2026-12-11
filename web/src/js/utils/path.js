// Paths as the server names them: Windows paths ("C:\Users\me", from Everything, or fsd on
// Windows) or Unix ones ("/Users/me", fsd on a Mac or Linux). An item is a name in a folder
// (`item.path`, "" for a drive or a Unix root), so most of the page only needs to join them.

/** The separator a path uses: "/" for a Unix path, else "\". */
export function sepOf(path) {
  return path && path.startsWith("/") ? "/" : "\\";
}

/** `name` in folder `dir` ("" for none: `name` is a drive or a root). */
export function joinPath(dir, name) {
  if (!dir) return name;
  const sep = sepOf(dir);
  return dir.endsWith(sep) ? dir + name : dir + sep + name;
}

/** An item's whole path: its folder joined with its name. */
export function fullPath(item) {
  return joinPath(item?.path || "", item?.name || "");
}

/** The folder `path` is in ("" for a drive or the root), as an item's `path` is. */
export function parentOf(path) {
  if (!path) return "";
  const sep = sepOf(path);
  const trimmed = path.length > 1 ? path.replace(/[\\/]+$/, "") : path;
  const i = trimmed.lastIndexOf(sep);
  if (i < 0) return "";
  // "/a" is in "/", the root; "C:\a" is in "C:".
  if (i === 0) return trimmed.length > 1 ? "/" : "";
  return trimmed.slice(0, i);
}

/** The last part of `path`: a file's or folder's own name ("/" for the root). */
export function baseName(path) {
  if (!path) return "";
  if (path === "/") return "/";
  const trimmed = path.replace(/[\\/]+$/, "");
  const i = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return i < 0 ? trimmed : trimmed.slice(i + 1);
}

/**
 * The folders on the way to `path`, each with the path it opens: "/a/b" gives "/", "/a" and
 * "/a/b"; "C:\a" gives "C:" and "C:\a".
 */
export function crumbs(path) {
  if (!path) return [];
  const parts = path.split(/[\\/]/).filter(Boolean);
  if (sepOf(path) === "/") {
    let acc = "";
    return [{ name: "/", path: "/" }, ...parts.map((name) => ({ name, path: (acc += "/" + name) }))];
  }
  let acc = null;
  return parts.map((name) => ({ name, path: (acc = acc === null ? name : acc + "\\" + name) }));
}

const isWindows = (p) => /^[A-Za-z]:/.test(p) || p.startsWith("\\\\");

/** A path as the search box shows it: a Windows one with "/" (easier to type), a Unix one as it is. */
export function typedPath(path) {
  return isWindows(path) ? path.replace(/\\/g, "/") : path;
}

/** A path typed in the search box, as the server names it ("C:/a/" is "C:\a"; "/a/" is "/a"). */
export function serverPath(typed) {
  if (!typed) return typed;
  if (isWindows(typed)) return typed.replace(/\//g, "\\").replace(/\\+$/, "");
  return typed.length > 1 ? typed.replace(/\/+$/, "") : typed;
}
